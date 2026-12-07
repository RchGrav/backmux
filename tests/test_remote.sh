# tests/test_remote.sh - processes on remote machines (backmux remote, --host).
# The machine here is this one, reached with sh -c in place of ssh. The relay
# copies the shim into ~/.cache/backmux/remote/<hash>/; the shim runs the
# process and keeps its spool log in ~/.cache/backmux/remote/spool/<ID>/; the
# output, recording and exit status come back to the record here. Sourced by
# test_backmux.sh, which registers these with run_test; THST_TEXT, wait_ms
# and recording_of come from test_record.sh. Why a file of its own: the
# 500-line rule (AGENTS.md).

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

# The process's folder on the machine.
remote_folder() { echo "$HOME/.cache/backmux/remote/spool/$(record_field "$1" id)"; }

# The relay's connection to the machine: the transport it started; none
# while it waits to connect again.
transport_of() { { ps -o pid= --ppid "$(record_field "$1" pid)" || true; } | head -1 | tr -d ' '; }

# Waits until ps -a shows $2 for process $1.
wait_status() {
  local i
  for i in $(seq 1 100); do
    out_has "$2" "$BACKMUX_TEST_BIN" ps -a --filter "name=$1" && return 0
    sleep 0.1
  done
  echo "$1 never showed $2:" >&2
  "$BACKMUX_TEST_BIN" ps -a >&2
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
  local folder sp out
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  # a variable the launch sets reaches the process there
  "$BACKMUX_TEST_BIN" -dt --host here --name far -e 'FOO=set here' -- sh -c 'echo "FAR-$((6*7)) $FOO"; exec cat' >/dev/null || return 1
  wait_screen far 'FAR-42 set here' || return 1
  [ "$(record_field far host)" = here ] || { echo "the record names no host" >&2; return 1; }
  # the record keeps the command as given, not the relay that runs it here
  out=$("$BACKMUX_TEST_BIN" ps -a --filter name=far)
  grep -qF '"sh -c' <<<"$out" && ! grep -q 'remote relay' <<<"$out" || { echo "ps: $out" >&2; return 1; }
  ls "$HOME"/.cache/backmux/remote/*/backmux-shim >/dev/null 2>&1 || { echo "no shim was copied" >&2; return 1; }
  folder=$(remote_folder far)
  [ -d "$folder" ] || { echo "no folder for the process on the machine" >&2; return 1; }
  # the connection is lost: input sent as it goes still arrives once it is back
  sp=$(transport_of far)
  [ -n "$sp" ] || { echo "the relay has no transport" >&2; return 1; }
  kill -9 "$sp"
  "$BACKMUX_TEST_BIN" send far -- 'AFTER-LOSS' || return 1
  "$BACKMUX_TEST_BIN" send far --key Enter || return 1
  wait_screen far AFTER-LOSS || return 1
  [ "$("$BACKMUX_TEST_BIN" peek far | grep -c AFTER-LOSS)" = 2 ] || { echo "the input arrived more than once" >&2; "$BACKMUX_TEST_BIN" peek far >&2; return 1; }
  # ended: SIGHUP reaches the process there, its status comes back, and its folder goes
  "$BACKMUX_TEST_BIN" end far >/dev/null || return 1
  wait_status far 'Exited (129)' || return 1
  for _ in $(seq 1 50); do [ -e "$folder" ] || break; sleep 0.1; done
  [ ! -e "$folder" ] || { echo "the folder on the machine was kept" >&2; ls -la "$folder" >&2; return 1; }
}

# Here and there, $HOME is reached through a symlink, as /tmp is on macOS:
# the shim still makes its folder, and the machine's check is kept. (The
# test's backmux sets HOME from BACKMUX_ACTOR_HOME.)
test_remote_exit_status() {
  ln -s "$HOME" "$TEST_ROOT/home-link" || return 1
  BACKMUX_ACTOR_HOME="$TEST_ROOT/home-link" "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  BACKMUX_ACTOR_HOME="$TEST_ROOT/home-link" "$BACKMUX_TEST_BIN" -dt --host here --name seven -- sh -c 'sleep 0.5; exit 7' >/dev/null || return 1
  wait_status seven 'Exited (7)' || return 1
  "$BACKMUX_TEST_BIN" remote ls | grep -q '^here  *Linux' || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
}

# Output that runs through lost connections arrives whole, once, in order.
test_remote_output_through_outages() {
  local sp
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --name flood -- sh -c 'seq 1 100000; echo END-OF-SEQ; exec cat' >/dev/null || return 1
  for _ in 1 2; do
    sleep 0.3
    sp=$(transport_of flood)
    [ -z "$sp" ] || kill -9 "$sp" 2>/dev/null || true
  done
  for _ in $(seq 1 150); do
    "$BACKMUX_TEST_BIN" logs flood 2>/dev/null | grep -q END-OF-SEQ && break
    sleep 0.2
  done
  { seq 1 100000; echo END-OF-SEQ; } >"$TEST_ROOT/want"
  "$BACKMUX_TEST_BIN" logs flood | tr -d '\r' >"$TEST_ROOT/got" || return 1
  cmp -s "$TEST_ROOT/want" "$TEST_ROOT/got" || { echo "the output differs:" >&2; diff "$TEST_ROOT/want" "$TEST_ROOT/got" | head >&2; return 1; }
  "$BACKMUX_TEST_BIN" end flood >/dev/null 2>&1 || true
}

# The recording is made there, at the process's own moments, and kept here:
# lines in the archive, a drawn screen in the screens file. A relaunch goes
# on in both.
test_remote_recording() {
  [ -x "$THST_TEXT" ] || { echo "thst_text is not built (make test builds it)" >&2; return 1; }
  local f a b c size
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --size 60 10 --name rrec -- /bin/sh >/dev/null || return 1
  wait_screen rrec '$' || return 1
  "$BACKMUX_TEST_BIN" send rrec 'echo first-line' -k Enter || return 1
  wait_screen rrec first-line || return 1
  wait_ms rrec 2300
  "$BACKMUX_TEST_BIN" send rrec 'echo second-line' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rrec --regex '^second-line$' --timeout 5000 >/dev/null || return 1
  wait_ms rrec 3500 # a second is written two seconds after it ends
  f=$(recording_of rrec)
  a=$("$THST_TEXT" "$f" --size 60x10 --when first-line) || { echo "first-line is never on the recorded screen" >&2; return 1; }
  b=$("$THST_TEXT" "$f" --size 60x10 --when second-line) || { echo "second-line is never on the recorded screen" >&2; return 1; }
  awk -v a="$a" -v b="$b" 'BEGIN { exit !(b - a >= 2.0) }' || { echo "second-line at $b s is not 2 s after first-line at $a s" >&2; return 1; }
  # a full-screen program: its screens come here as chunks
  "$BACKMUX_TEST_BIN" send rrec "printf '\\033[?1049h\\033[2J'; for i in 1 2 3 4 5; do printf '\\033[5;10HTICK-%s' \$i; sleep 0.2; done; printf '\\033[?1049l'" -k Enter || return 1
  wait_screen rrec TICK-5 || return 1
  "$BACKMUX_TEST_BIN" end rrec >/dev/null || return 1
  wait_status rrec 'Exited' || return 1
  size=$(wc -c <"${f%.thst}.th5")
  [ "$size" -gt 40 ] || { echo "no screen came into ${f%.thst}.th5 ($size bytes)" >&2; return 1; }
  # started again: the same files go on
  "$BACKMUX_TEST_BIN" start rrec >/dev/null || return 1
  wait_status rrec 'Up' || return 1
  "$BACKMUX_TEST_BIN" send rrec 'echo third-line' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rrec --regex '^third-line$' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" end rrec >/dev/null || return 1
  wait_status rrec 'Exited' || return 1
  c=$("$THST_TEXT" "$f" --size 60x10 --when third-line) || { echo "the relaunch is not in the archive" >&2; return 1; }
  awk -v b="$b" -v c="$c" 'BEGIN { exit !(c > b) }' || { echo "third-line at $c s is not after second-line at $b s" >&2; return 1; }
  [ "$(wc -c <"${f%.thst}.th5")" -ge "$size" ] || { echo "the relaunch lost the screens" >&2; return 1; }
}

# A relay killed here leaves its process running there; a relaunch ends it
# and starts the command again.
test_remote_relaunch_after_lost_relay() {
  local folder
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --name lost -- sh -c 'echo "RUN $$"; exec cat' >/dev/null || return 1
  wait_screen lost RUN || return 1
  local first
  first=$("$BACKMUX_TEST_BIN" peek lost | grep -o 'RUN [0-9]*')
  folder=$(remote_folder lost)
  kill -9 "$(record_field lost pid)"
  wait_status lost 'Exited (137)' || return 1
  [ -d "$folder" ] || { echo "the process there ended with its relay" >&2; return 1; }
  "$BACKMUX_TEST_BIN" start lost >/dev/null || return 1
  # the new run's line, with a PID other than the first run's
  for _ in $(seq 1 100); do
    "$BACKMUX_TEST_BIN" peek lost 2>/dev/null | grep -o 'RUN [0-9]*' | grep -qvxF "$first" && break
    sleep 0.1
  done
  "$BACKMUX_TEST_BIN" peek lost | grep -o 'RUN [0-9]*' | grep -qvxF "$first" ||
    { echo "the relaunch did not start a new process" >&2; "$BACKMUX_TEST_BIN" peek lost >&2; return 1; }
  [ "$(pgrep -fc "$HOME/.cache/backmux/remote/[0-9a-f]*/backmux-shim")" -le 2 ] || { echo "the old holder is still there" >&2; pgrep -af backmux-shim >&2; return 1; }
  "$BACKMUX_TEST_BIN" end lost >/dev/null 2>&1 || true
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
  # the record keeps the command as given, and a relaunch reaches the machine again
  out=$("$BACKMUX_TEST_BIN" ps -a --filter name=plain)
  grep -qF '"sh -c' <<<"$out" || { echo "ps: $out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end plain >/dev/null 2>&1 || true
  wait_status plain 'Exited' || return 1
  "$BACKMUX_TEST_BIN" start plain >/dev/null || return 1
  wait_status plain 'Up' || return 1
  wait_screen plain 'PLAIN a b' || return 1
  # a command that fails without the check's script running (exit 1, not
  # ssh's 255): a plain ssh session this time, and no answer is kept
  "$BACKMUX_TEST_BIN" remote add flaky -- /bin/sh -c 'echo "not logged in" >&2; exit 1' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host flaky --name fl -- true >/dev/null 2>&1 || true
  out=$("$BACKMUX_TEST_BIN" remote ls | grep '^flaky ')
  grep -q 'not checked' <<<"$out" || { echo "a failed check was kept: $out" >&2; return 1; }
  # a machine that cannot be reached is said to be so, and nothing starts
  "$BACKMUX_TEST_BIN" remote add gone -- /bin/sh -c 'echo "no route to gone" >&2; exit 255' >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" -dt --host gone -- true 2>"$TEST_ROOT/err"; then echo "a launch on gone started" >&2; return 1; fi
  grep -q 'cannot reach gone: no route to gone' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end plain >/dev/null 2>&1 || true
}
