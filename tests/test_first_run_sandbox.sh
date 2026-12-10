#!/usr/bin/env bash
# Integration tests for fail-closed probe sandboxing, SIGKILL cleanup of
# sandboxed brokers and probes (no leaked agents or sandbox folders),
# default-agent setup completion, and event-driven name-bar hint lifecycle.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_first_run_sandbox: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
if [ ! -x "$BM" ]; then
  echo "test_first_run_sandbox: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-first-run-sb.XXXXXX")"
WORK="$TEST_ROOT/work"
mkdir -p "$WORK"
cp "$ROOT/tests/fake_acp_agent.py" "$WORK/.fake_acp_agent.py"
FAKE="$WORK/.fake_acp_agent.py"
REG_EMPTY="$TEST_ROOT/reg-empty.json"
printf '{"version":"1.0.0","agents":[]}\n' >"$REG_EMPTY"
unset BACKMUX_ID BACKMUX_NAME

stop_home_brokers() {
  local bm_home="$1" id
  for id in $(HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" \
      XDG_CONFIG_HOME="$bm_home/.config" "$BM" list 2>/dev/null \
      | awk '$3 == "Service" { print $1 }'); do
    HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" \
      XDG_CONFIG_HOME="$bm_home/.config" "$BM" end "$id" >/dev/null 2>&1 || true
  done
}

cleanup() {
  local sub
  for sub in "$TEST_ROOT"/case-*; do
    [ -d "$sub" ] || continue
    chmod -R u+rwx "$sub" >/dev/null 2>&1 || true
    stop_home_brokers "$sub"
    HOME="$sub" XDG_STATE_HOME="$sub/.local/state" XDG_CONFIG_HOME="$sub/.config" \
      "$BM" purge all >/dev/null 2>&1 || true
  done
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  echo "test_first_run_sandbox: FAIL: $*" >&2
  exit 1
}

expect() {
  local bm_home="$1" name="$2" pat="$3"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" wait "$name" --match "$pat" --timeout 8000 >/dev/null \
    || fail "$name never showed '$pat': $(HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" "$BM" peek "$name")"
}

peek_case() {
  HOME="$1" XDG_STATE_HOME="$1/.local/state" XDG_CONFIG_HOME="$1/.config" "$BM" peek "$2"
}

send_case() {
  local bm_home="$1" name="$2"
  shift 2
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" send "$name" "$@" || fail "send $name $* failed"
}

end_case() {
  local bm_home="$1" name="$2"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" end "$name" >/dev/null 2>&1 || true
  stop_home_brokers "$bm_home"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" purge all >/dev/null 2>&1 || true
}

wait_absent_pattern() {
  local pat="$1" deadline=$((SECONDS + 5))
  while [ "$SECONDS" -lt "$deadline" ]; do
    if ! ps -eo pid=,args= | grep -F "$pat" | grep -v grep >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

wait_no_sb_dirs() {
  local sb_dir="$1" deadline=$((SECONDS + 5))
  while [ "$SECONDS" -lt "$deadline" ]; do
    if [ -z "$(find "$sb_dir" -maxdepth 1 \( -name 'home.*' -o -name 'root.*' \) 2>/dev/null)" ]; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

# 1. Fail-closed probe when sandbox is unavailable (BACKMUX_TEST_NO_USERNS=1):
#    probe MUST NOT run unsandboxed, and setup row shows `sandbox unavailable` + `sandbox setup`.
h1="$TEST_ROOT/case-unavail"
mkdir -p "$h1/bin"
RAN_MARKER="$WORK/.unavail-probe-ran"
rm -f "$RAN_MARKER"
cat >"$h1/bin/agy" <<EOF
#!/bin/sh
touch "$RAN_MARKER"
exec python3 "$FAKE" "\$@"
EOF
chmod +x "$h1/bin/agy"
(cd "$WORK" && HOME="$h1" XDG_STATE_HOME="$h1/.local/state" XDG_CONFIG_HOME="$h1/.config" \
  "$BM" detach --name sb-unavail --size 120 30 \
  -e "PATH=$h1/bin:/usr/bin:/bin" -e USER=sbunavail \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" -e BACKMUX_TEST_NO_USERNS=1 \
  -- "$BM" interface >/dev/null) || fail "detach sb-unavail failed"
expect "$h1" sb-unavail 'sandbox unavailable'
expect "$h1" sb-unavail 'sandbox setup'
[ ! -e "$RAN_MARKER" ] || fail "probe executed unsandboxed when sandbox was unavailable!"
end_case "$h1" sb-unavail

# 2. `default-agent` set (even with `wizard` unset) means setup is done:
#    no name-bar hint in bare `backmux`, and `backmux interface` skips setup and starts the agent.
h2="$TEST_ROOT/case-default-done"
mkdir -p "$h2/bin"
cat >"$h2/bin/agy" <<EOF
#!/bin/sh
[ "\$1" = "acp" ] || exit 2
shift
exec python3 "$FAKE" "\$@"
EOF
chmod +x "$h2/bin/agy"
HOME="$h2" XDG_STATE_HOME="$h2/.local/state" XDG_CONFIG_HOME="$h2/.config" \
  "$BM" config set default-agent antigravity-acp >/dev/null
(cd "$WORK" && HOME="$h2" XDG_STATE_HOME="$h2/.local/state" XDG_CONFIG_HOME="$h2/.config" \
  "$BM" detach --name sb-def-sh --size 120 30 \
  -e "PATH=$h2/bin:/usr/bin:/bin" -e USER=defuser -e SHELL=/bin/sh -e "PS1=DEF_SH> " \
  -- env -u BACKMUX_ID -u BACKMUX_NAME "$BM" >/dev/null) || fail "detach sb-def-sh failed"
expect "$h2" sb-def-sh 'DEF_SH>'
if peek_case "$h2" sb-def-sh | grep -q 'agents and setup'; then
  fail "default-agent set still showed first-run hint: $(peek_case "$h2" sb-def-sh)"
fi
end_case "$h2" sb-def-sh
(cd "$WORK" && HOME="$h2" XDG_STATE_HOME="$h2/.local/state" XDG_CONFIG_HOME="$h2/.config" \
  "$BM" detach --name sb-def-ui --size 100 30 \
  -e "PATH=$h2/bin:/usr/bin:/bin" -e USER=defuser \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach sb-def-ui failed"
expect "$h2" sb-def-ui '· ready'
if peek_case "$h2" sb-def-ui | grep -q 'Start with '; then
  fail "default-agent set still ran first-run setup: $(peek_case "$h2" sb-def-ui)"
fi
end_case "$h2" sb-def-ui

# 3. Hint stays visible after `Ctrl-Space /` until setup finishes, and clears immediately
#    via event-driven config watch when `default-agent` is set externally (no keys sent!).
h3="$TEST_ROOT/case-hint-watch"
mkdir -p "$h3"
(cd "$WORK" && HOME="$h3" XDG_STATE_HOME="$h3/.local/state" XDG_CONFIG_HOME="$h3/.config" \
  "$BM" detach --name sb-hint --size 140 30 \
  -e "PATH=/usr/bin:/bin" -e USER=hintuser -e SHELL=/bin/sh -e "PS1=HINT_SH> " \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- env -u BACKMUX_ID -u BACKMUX_NAME "$BM" >/dev/null) || fail "detach sb-hint failed"
expect "$h3" sb-hint 'HINT_SH>'
expect "$h3" sb-hint 'Ctrl-Space /: agents and setup'
send_case "$h3" sb-hint -k C-Space -k '/'
expect "$h3" sb-hint 'No agent harnesses found'
# Close the interface pane without answering setup (Ctrl-D): hint MUST still be
# shown on the shell's name bar because setup is still pending!
send_case "$h3" sb-hint -k C-d
expect "$h3" sb-hint 'Ctrl-Space /: agents and setup'
# Setting `default-agent` clears the hint via event-driven watch without sending any key!
HOME="$h3" XDG_STATE_HOME="$h3/.local/state" XDG_CONFIG_HOME="$h3/.config" \
  "$BM" config set default-agent antigravity-acp >/dev/null
for _ in $(seq 1 40); do
  peek_case "$h3" sb-hint | grep -q 'agents and setup' || break
  sleep 0.1
done
if peek_case "$h3" sb-hint | grep -q 'agents and setup'; then
  fail "hint did not clear after config set default-agent: $(peek_case "$h3" sb-hint)"
fi
end_case "$h3" sb-hint

# 4. `kill -9` on a sandboxed ACP broker AND a sandboxed probe leaves ZERO agent
#    processes and ZERO `home.*`/`root.*` sandbox directories behind.
h4="$TEST_ROOT/case-kill9"
mkdir -p "$h4/bin"
if (cd "$WORK" && HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" run --sandbox --network none -- /bin/true >/dev/null 2>&1); then
  AGENT_TAG="SB_KILL9_MARKER_$$"
  BROKER_READY="$WORK/.broker-kill9-ready"
  PROBE_READY="$WORK/.probe-kill9-ready"
  rm -f "$BROKER_READY" "$PROBE_READY"
  cat >"$h4/bin/agy" <<EOF
#!/bin/sh
touch "$BROKER_READY"
exec python3 -c "import time; time.sleep(30)" "$AGENT_TAG"
EOF
  chmod +x "$h4/bin/agy"

  # 4a. Start a sandboxed broker directly (with --policy default) and `kill -9` it!
  broker_id="$(cd "$WORK" && HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    PATH="$h4/bin:/usr/bin:/bin" "$BM" acp --serve --agent agy --policy default)" \
    || fail "acp --serve failed"
  for _ in $(seq 1 50); do [ -e "$BROKER_READY" ] && break; sleep 0.1; done
  [ -e "$BROKER_READY" ] || fail "sandboxed broker agent never started"
  broker_pid="$(HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" inspect "$broker_id" | python3 -c 'import json,sys; d=json.load(sys.stdin); print((d[0] if isinstance(d,list) else d)["pid"])')"
  [ -n "$broker_pid" ] && kill -9 "$broker_pid"
  wait_absent_pattern "$AGENT_TAG" \
    || fail "sandboxed broker agent survived kill -9 of broker!"
  wait_no_sb_dirs "$h4/.local/state/backmux/sandbox" \
    || fail "sandboxed broker leaked sandbox dirs after kill -9: $(ls -la "$h4/.local/state/backmux/sandbox")"

  # 4b. Start `backmux interface` with a hung sandboxed probe and `kill -9` the interface!
  PROBE_TAG="SB_PROBE_KILL9_$$"
  cat >"$h4/bin/agy" <<EOF
#!/bin/sh
touch "$PROBE_READY"
exec python3 -c "import time; time.sleep(30)" "$PROBE_TAG"
EOF
  chmod +x "$h4/bin/agy"
  (cd "$WORK" && HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" detach --name sb-probe-k9 --size 100 30 \
    -e "PATH=$h4/bin:/usr/bin:/bin" -e USER=k9user \
    -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" -e BACKMUX_ACP_PROBE_TIMEOUT_MS=20000 \
    -- "$BM" interface >/dev/null) || fail "detach sb-probe-k9 failed"
  for _ in $(seq 1 50); do [ -e "$PROBE_READY" ] && break; sleep 0.1; done
  [ -e "$PROBE_READY" ] || fail "sandboxed probe agent never started"
  iface_pid="$(HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" inspect sb-probe-k9 | python3 -c 'import json,sys; d=json.load(sys.stdin); print((d[0] if isinstance(d,list) else d)["pid"])')"
  [ -n "$iface_pid" ] && kill -9 "$iface_pid"
  wait_absent_pattern "$PROBE_TAG" \
    || fail "sandboxed probe agent survived kill -9 of interface!"
  wait_no_sb_dirs "$h4/.local/state/backmux/sandbox" \
    || fail "sandboxed probe leaked sandbox dirs after kill -9: $(ls -la "$h4/.local/state/backmux/sandbox")"
  end_case "$h4" sb-probe-k9
fi

leaked="$(ps -eo pid=,args= | grep -F "$TEST_ROOT" | grep -v grep || true)"
[ -z "$leaked" ] || fail "leaked processes after test cases: $leaked"

echo "test_first_run_sandbox: PASS"
