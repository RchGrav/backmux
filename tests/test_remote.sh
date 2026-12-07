# tests/test_remote.sh - processes on remote machines (backmux remote, --host).
# The machine here is this one, reached with sh -c in place of ssh: the relay
# copies the build into ~/.cache/backmux/remote/, starts backmux remote serve
# there, and the process runs in that store while its files are copied into
# this one. Sourced by test_backmux.sh, which registers these with run_test.
# Why a file of its own: the 500-line rule (AGENTS.md).

# The remote side's store: the one folder under ~/.cache/backmux/remote.
remote_state() {
  local d
  for d in "$HOME"/.cache/backmux/remote/*/state; do [ -d "$d" ] && { echo "$d"; return 0; }; done
  return 1
}

# A field of the process record, as backmux inspect shows it.
record_field() {
  "$BACKMUX_TEST_BIN" inspect "$1" 2>/dev/null | python3 -c 'import sys, json; print(json.load(sys.stdin)[0].get(sys.argv[1]))' "$2"
}

wait_screen() {
  local i
  for i in $(seq 1 100); do
    "$BACKMUX_TEST_BIN" peek "$1" 2>/dev/null | grep -qF -- "$2" && return 0
    sleep 0.1
  done
  echo "the screen of $1 never showed $2:" >&2
  "$BACKMUX_TEST_BIN" peek "$1" >&2 2>&1 || true
  return 1
}

test_remote_machines() {
  local out
  out=$("$BACKMUX_TEST_BIN" remote ls) || return 1
  grep -q 'No remote machines' <<<"$out" || { echo "ls with none: $out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" remote add box -- ssh -p 2222 'user@box' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" remote add other -- sh -c >/dev/null || return 1
  out=$("$BACKMUX_TEST_BIN" remote ls) || return 1
  grep -q '^box  *not checked  *ssh -p 2222 user@box$' <<<"$out" || { echo "ls: $out" >&2; return 1; }
  grep -q '^other  *not checked  *sh -c$' <<<"$out" || { echo "ls: $out" >&2; return 1; }
  # add again replaces the command, in place
  "$BACKMUX_TEST_BIN" remote add box -- ssh box2 >/dev/null || return 1
  out=$("$BACKMUX_TEST_BIN" remote ls | sed -n 2p)
  [[ "$out" =~ ^box\ +not\ checked\ +ssh\ box2$ ]] || { echo "replaced: $out" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" remote add 'a.b' -- ssh x 2>/dev/null; then echo "a.b was taken as a name" >&2; return 1; fi
  if "$BACKMUX_TEST_BIN" -dt --host nowhere -- true 2>"$TEST_ROOT/err"; then echo "--host nowhere started" >&2; return 1; fi
  grep -q 'no remote machine is named nowhere' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" remote rm box >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" remote rm box 2>/dev/null; then echo "rm of a removed machine succeeded" >&2; return 1; fi
  out=$("$BACKMUX_TEST_BIN" remote ls)
  if grep -q '^box ' <<<"$out"; then echo "box is still listed" >&2; return 1; fi
}

test_remote_terminal() {
  local rp sp state rid here f i out
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --name far -- sh -c 'echo FAR-$((6*7)); exec cat' >/dev/null || return 1
  wait_screen far FAR-42 || return 1
  [ "$(record_field far host)" = here ] || { echo "the record names no host" >&2; return 1; }
  here=$(record_field far log_path)
  here=${here%.log}
  state=$(remote_state) || { echo "no remote store" >&2; return 1; }
  rid=$(cd "$state" && ls ./*.json | head -1 | sed 's|^\./||; s|\.json$||')
  [ -n "$rid" ] || { echo "no record in the remote store" >&2; return 1; }
  # the connection is lost: what is sent waits, and arrives after it is back
  rp=$(record_field far pid)
  sp=$(ps -o pid= --ppid "$rp" | head -1 | tr -d ' ')
  [ -n "$sp" ] || { echo "the relay has no transport" >&2; return 1; }
  kill -9 "$sp"
  "$BACKMUX_TEST_BIN" send far -- 'AFTER-LOSS' || return 1
  "$BACKMUX_TEST_BIN" send far --key Enter || return 1
  wait_screen far AFTER-LOSS || return 1
  # the files here are the remote side's, byte for byte
  for i in $(seq 1 50); do
    out=""
    for f in log output thst; do
      cmp -s "$state/$rid.$f" "$here.$f" || out="$out $f"
    done
    [ -z "$out" ] && break
    sleep 0.1
  done
  [ -z "$out" ] || { echo "these files differ:$out" >&2; return 1; }
  # ended: the status comes back, and the remote copy goes
  "$BACKMUX_TEST_BIN" end far >/dev/null || return 1
  for i in $(seq 1 100); do
    out_has 'Exited' "$BACKMUX_TEST_BIN" ps -a --filter name=far && [ ! -e "$state/$rid.json" ] && break
    sleep 0.1
  done
  out_has 'Exited' "$BACKMUX_TEST_BIN" ps -a --filter name=far || { echo "far did not end" >&2; "$BACKMUX_TEST_BIN" ps -a >&2; return 1; }
  [ ! -e "$state/$rid.json" ] || { echo "the remote copy was kept" >&2; ls "$state" >&2; return 1; }
  [ -s "$here.th5" ] || { echo "no recording here" >&2; return 1; }
}


test_remote_exit_status() {
  local i
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --name seven -- sh -c 'sleep 0.5; exit 7' >/dev/null || return 1
  for i in $(seq 1 100); do
    out_has 'Exited (7)' "$BACKMUX_TEST_BIN" ps -a --filter name=seven && return 0
    sleep 0.1
  done
  echo "the exit status did not come back:" >&2
  "$BACKMUX_TEST_BIN" ps -a >&2
  return 1
}

# A machine whose system is not one backmux has a shim for: the process is a
# plain ssh session, a terminal here running the machine's command.
test_remote_plain_ssh() {
  local out
  mkdir -p "$TEST_ROOT/plan9" || return 1
  printf '#!/bin/sh\necho Plan9\n' >"$TEST_ROOT/plan9/uname" && chmod +x "$TEST_ROOT/plan9/uname" || return 1
  "$BACKMUX_TEST_BIN" remote add odd -- env "PATH=$TEST_ROOT/plan9:/usr/bin:/bin" /bin/sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host odd --name plain -- sh -c 'echo "PLAIN $1"; exec cat' sh 'a b' >/dev/null || return 1
  wait_screen plain 'PLAIN a b' || return 1
  [ "$(record_field plain host)" = odd ] || { echo "the record names no host" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" remote ls | grep '^odd ')
  grep -q 'plain ssh' <<<"$out" || { echo "ls: $out" >&2; return 1; }
  [ ! -d "$HOME/.cache/backmux/remote" ] || { echo "a shim was copied for a plain ssh machine" >&2; return 1; }
  # a machine that cannot be reached is said to be so, and nothing starts
  "$BACKMUX_TEST_BIN" remote add gone -- /bin/sh -c 'echo "no route to gone" >&2; exit 255' >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" -dt --host gone -- true 2>"$TEST_ROOT/err"; then echo "a launch on gone started" >&2; return 1; fi
  grep -q 'cannot reach gone: no route to gone' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end plain >/dev/null 2>&1 || true
}

