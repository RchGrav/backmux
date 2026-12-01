#!/usr/bin/env bash
set -Eeuo pipefail

BACKMUX_TEST_REAL_BIN="${BACKMUX_TEST_BIN:-./backmux-test}"
case "$BACKMUX_TEST_REAL_BIN" in
  /*) ;;
  *) BACKMUX_TEST_REAL_BIN="$PWD/$BACKMUX_TEST_REAL_BIN" ;;
esac

TEST_ROOT="$(mktemp -d /tmp/backmux-040.XXXXXX)"
cleanup() {
  HOME="$TEST_ROOT/home" BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/system" "$BACKMUX_TEST_REAL_BIN" end web --all >/dev/null 2>&1 || true
  HOME="$TEST_ROOT/home" BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/system" "$BACKMUX_TEST_REAL_BIN" end port-smoke >/dev/null 2>&1 || true
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

export HOME="$TEST_ROOT/home"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/system"
export BACKMUX_TEST_INVOKING_HOME="$TEST_ROOT/home"
# Help is for its reader; these checks read the person's pages whoever runs
# them (an agent running CI would otherwise get the agent's pages).
export BACKMUX_TEST_HELP_READER=person
mkdir -p "$HOME"

# Where processes land: root uses the system store (runs/ and logs/ under its
# base), everyone else the user store (records and logs side by side).
if [ "$(id -u)" -eq 0 ]; then
  REC_DIR="$BACKMUX_TEST_SYSTEM_STATE_DIR/runs"
  LOG_DIR="$BACKMUX_TEST_SYSTEM_STATE_DIR/logs"
else
  REC_DIR="$HOME/.local/state/backmux"
  LOG_DIR="$HOME/.local/state/backmux"
fi

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

backmux() {
  "$BACKMUX_TEST_REAL_BIN" "$@"
}

extract_full64() {
  sed -n '/^[0-9a-f]\{64\}$/p' | head -n1
}

# Bare foreground: stream the process output, print no id and no startup note.
# (It runs on a PTY, so lines end in \r\n and stderr is merged.)
out=$(backmux -- /bin/sh -c 'echo smoke-out; echo smoke-err >&2' 2>&1 | tr -d '\r')
printf '%s\n' "$out" | grep -qx 'smoke-out' || fail "foreground stdout missing"
printf '%s\n' "$out" | grep -qx 'smoke-err' || fail "foreground stderr missing"
if printf '%s\n' "$out" | grep -q 'backmux  started'; then
  fail "foreground process printed a startup note"
fi
if printf '%s\n' "$out" | grep -Eq '^[0-9a-f]{12}$|^[0-9a-f]{64}$'; then
  fail "foreground process printed an id line"
fi
full=$(basename "$(ls "$LOG_DIR/"*.log | head -n1)" .log)
[ "${#full}" -eq 64 ] || fail "full 64-hex process ID missing from store"
display=${full:0:12}
log="$LOG_DIR/$full.log"
test -s "$log" || fail "captured output log missing"
test ! -e "$log.idx" || fail "a log index sidecar was written"
backmux logs --plain "$display" | tr -d '\r' | grep -qx 'smoke-out' || fail "logs --plain did not print raw log"
backmux logs -p "$display" | tr -d '\r' | grep -qx 'smoke-out' || fail "logs -p did not print raw log"

# Named detached process, then redial by name reuses the same process ID and log.
named=$(backmux -d --name named-smoke -- /bin/sh -c 'echo named; sleep 0.1' 2>&1 | extract_full64 | cut -c1-12)
[ "${#named}" -eq 12 ] || fail "named process ID missing"
sleep 0.3
redial_id=$(backmux -d named-smoke 2>&1 | extract_full64 | cut -c1-12) || fail "redial by process name failed"
[ "$redial_id" = "$named" ] || fail "redial did not reuse existing process ID"
sleep 0.3
[ "$(backmux logs --plain named-smoke | grep -c '^named$')" -eq 2 ] ||
  fail "redial did not append to existing raw log"

# rename gives a process a meaningful name.
backmux rename named-smoke renamed-smoke >/dev/null 2>&1 || fail "rename failed"
backmux ps -a | grep -q 'renamed-smoke' || fail "rename did not update the process name"

if backmux -p 8080:80 -- /bin/true >"$TEST_ROOT"/pub.out 2>"$TEST_ROOT"/pub.err; then
  fail "publish unexpectedly succeeded"
fi
grep -q 'does not publish or forward ports' "$TEST_ROOT"/pub.err ||
  fail "publish rejection message missing"
if backmux -v "$TEST_ROOT:/work" -- /bin/true >"$TEST_ROOT"/vol.out 2>"$TEST_ROOT"/vol.err; then
  fail "volume unexpectedly succeeded"
fi
grep -q 'does not mount or remap volumes' "$TEST_ROOT"/vol.err ||
  fail "volume rejection message missing"

server=$(backmux -d --name port-smoke -- python3 -c 'import socket,time; s=socket.socket(); s.bind(("127.0.0.1",0)); s.listen(); time.sleep(5)' 2>&1 | extract_full64 | cut -c1-12)
[ "${#server}" -eq 12 ] || fail "server id missing"
for _ in $(seq 1 30); do
  psout=$(backmux ps 2>/dev/null || true)
  if printf '%s\n' "$psout" | grep -Eq '127\.0\.0\.1:[0-9]+/tcp'; then
    break
  fi
  sleep 0.1
done
printf '%s\n' "$psout" | grep -q '^BACKMUX ID[[:space:]]\+TYPE[[:space:]]\+COMMAND[[:space:]]\+CREATED[[:space:]]\+STATUS[[:space:]]\+PORTS[[:space:]]\+NAMES' ||
  fail "ps header is not Docker-shaped"
# Port observation reads /proc: Linux-only (macOS shows an honest empty PORTS).
if [ "$(uname -s)" = Linux ]; then
  printf '%s\n' "$psout" | grep -Eq '127\.0\.0\.1:[0-9]+/tcp' ||
    fail "observed listening port missing from ps"
fi
backmux end port-smoke >/dev/null 2>&1 || true

backmux attach -h 2>&1 | grep -q 'usage: backmux attach <target>' || fail "attach help missing"

rmout=$(backmux -d --rm -- /bin/sh -c 'echo rm; sleep 0.1' 2>&1)
rmfull=$(printf '%s\n' "$rmout" | extract_full64)
[ "${#rmfull}" -eq 64 ] || fail "--rm full id missing"
for _ in $(seq 1 50); do
  [ ! -e "$REC_DIR/$rmfull.json" ] && [ ! -e "$LOG_DIR/$rmfull.log" ] && break
  sleep 0.1
done
[ ! -e "$REC_DIR/$rmfull.json" ] || fail "--rm record remained"
[ ! -e "$LOG_DIR/$rmfull.log" ] || fail "--rm log remained"

echo "PASS: backmux surface smoke"
