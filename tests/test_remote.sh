# tests/test_remote.sh - processes on remote machines (backmux remote, --host).
# The machine here is this one, reached with sh -c in place of ssh. The relay
# copies the shim into ~/.cache/backmux/remote/<hash>/; the shim runs the
# process and keeps its spool log in ~/.cache/backmux/remote/spool/<ID>/; the
# output, recording and exit status come back to the record here. Sourced by
# test_backmux.sh, which calls register_remote_tests; TH6_TEXT, wait_ms and
# recording_of come from test_record.sh. Why a file of its own: the 500-line
# rule (AGENTS.md).

# A field of the process record, as backmux inspect shows it.
record_field() {
  "$BACKMUX_TEST_BIN" inspect "$1" 2>/dev/null | python3 -c 'import sys, json; print(json.load(sys.stdin)[0].get(sys.argv[1]))' "$2"
}

wait_screen() {
  "$BACKMUX_TEST_BIN" wait "$1" --match "$2" --timeout 10000 >/dev/null && return 0
  echo "the screen of $1 never showed $2:" >&2
  "$BACKMUX_TEST_BIN" screenshot "$1" >&2 2>&1 || true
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
  local message
  for message in 'bad control' 'no program' 'command length'; do
    local arg want
    case "$message" in
      'bad control') arg=$'two\nlines'; want='remove control characters' ;;
      'no program') arg=''; want='specify a program' ;;
      'command length') arg=$(printf '%05000d' 0); want='quoted remote command exceeds' ;;
    esac
    if "$BACKMUX_TEST_BIN" remote add box -- "$arg" 2>"$TEST_ROOT/err"; then
      echo "Saved an invalid command ($message)" >&2
      return 1
    fi
    grep -qF "$want" "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" remote ls | grep -q '^box  *not checked  *ssh -p 2222 user@box$' || return 1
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
  [ "$("$BACKMUX_TEST_BIN" screenshot far | grep -c AFTER-LOSS)" = 2 ] || { echo "the input arrived more than once" >&2; "$BACKMUX_TEST_BIN" screenshot far >&2; return 1; }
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
    out_has END-OF-SEQ "$BACKMUX_TEST_BIN" logs flood && break
    sleep 0.2
  done
  { seq 1 100000; echo END-OF-SEQ; } >"$TEST_ROOT/want"
  "$BACKMUX_TEST_BIN" logs flood | tr -d '\r' >"$TEST_ROOT/got" || return 1
  cmp -s "$TEST_ROOT/want" "$TEST_ROOT/got" || { echo "the output differs:" >&2; diff "$TEST_ROOT/want" "$TEST_ROOT/got" | head >&2; return 1; }
  "$BACKMUX_TEST_BIN" end flood >/dev/null 2>&1 || true
}

# The remote holder timestamps the terminal changes. Relaunch appends
# another run without changing the previous screen history.
test_remote_recording() {
  [ -x "$TH6_TEXT" ] || { echo "th6_text is not built (make test builds it)" >&2; return 1; }
  local f a b c size
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --size 60 10 --name rrec -- /bin/sh >/dev/null || return 1
  wait_screen rrec '$' || return 1
  "$BACKMUX_TEST_BIN" send rrec 'echo first-line' -k Enter || return 1
  wait_screen rrec first-line || return 1
  wait_ms rrec 2300
  "$BACKMUX_TEST_BIN" send rrec 'echo second-line' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rrec --regex '^second-line$' --timeout 5000 >/dev/null || return 1
  wait_ms rrec 3500 # include a pause before checking playback
  f=$(recording_of rrec)
  a=$("$TH6_TEXT" "$f" --size 60x10 --when first-line) || { echo "first-line is never on the recorded screen" >&2; return 1; }
  b=$("$TH6_TEXT" "$f" --size 60x10 --when second-line) || { echo "second-line is never on the recorded screen" >&2; return 1; }
  awk -v a="$a" -v b="$b" 'BEGIN { exit !(b - a >= 2.0) }' || { echo "second-line at $b s is not 2 s after first-line at $a s" >&2; return 1; }
  # a full-screen program: its screens come here as chunks
  # It keeps the last screen until the test has seen it, then returns to the shell.
  "$BACKMUX_TEST_BIN" send rrec "printf '\\033[?1049h\\033[2J'; for i in 1 2 3 4 5; do printf '\\033[5;10HTICK-%s' \$i; sleep 0.2; done; read x; printf '\\033[?1049l'" -k Enter || return 1
  wait_screen rrec TICK-5 || return 1
  "$BACKMUX_TEST_BIN" send rrec -k Enter || return 1
  "$BACKMUX_TEST_BIN" end rrec >/dev/null || return 1
  wait_status rrec 'Exited' || return 1
  [ ! -e "${f%.runs}.th6" ] || { echo "parallel Format 6 recording" >&2; return 1; }
  size=$(find "${f%.runs}.pinot" -type f -exec cat {} + | wc -c)
  [ "$size" -gt 40 ] || { echo "no screen came into ${f%.runs}.pinot ($size bytes)" >&2; return 1; }
  # started again: the same files go on
  "$BACKMUX_TEST_BIN" start rrec >/dev/null || return 1
  wait_status rrec 'Up' || return 1
  "$BACKMUX_TEST_BIN" send rrec 'echo third-line' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rrec --regex '^third-line$' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" end rrec >/dev/null || return 1
  wait_status rrec 'Exited' || return 1
  c=$("$TH6_TEXT" "$f" --size 60x10 --when third-line) || { echo "the relaunch is not in the archive" >&2; return 1; }
  awk -v b="$b" -v c="$c" 'BEGIN { exit !(c > b) }' || { echo "third-line at $c s is not after second-line at $b s" >&2; return 1; }
  [ "$(find "${f%.runs}.pinot" -type f -exec cat {} + | wc -c)" -ge "$size" ] || { echo "the relaunch lost the screens" >&2; return 1; }
}

# Waits up to $3 tenths of a second until ps -a shows $2 for process $1.
wait_status_long() {
  local i
  for i in $(seq 1 "$3"); do
    out_has "$2" "$BACKMUX_TEST_BIN" ps -a --filter "name=$1" && return 0
    sleep 0.1
  done
  echo "$1 never showed $2:" >&2
  "$BACKMUX_TEST_BIN" ps -a >&2
  return 1
}

# The numbers of the "N <n>" lines in the log of process $1.
counted_lines() { "$BACKMUX_TEST_BIN" logs "$1" | tr -d '\r' | sed -n 's/^N \([0-9]*\)$/\1/p'; }

# A relay killed here leaves its process running there, and the record
# Lost. backmux start reconnects to the same process, and the output it
# printed meanwhile arrives whole and once.
test_remote_reconnect_after_lost_relay() {
  local first last=0
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --name lost -- sh -c 'echo "RUN $$"; i=0; while :; do i=$((i+1)); echo "N $i"; sleep 0.1; done' >/dev/null || return 1
  wait_screen lost 'N 5' || return 1
  local source="$(remote_folder lost).pinot"
  [ "$(find "$source" -mindepth 1 -maxdepth 1 -type d | wc -l)" -eq 1 ] || return 1
  first=$("$BACKMUX_TEST_BIN" logs lost | grep -o 'RUN [0-9]*')
  kill -9 "$(record_field lost pid)"
  wait_status lost Lost || return 1
  sleep 1 # lines 6 to about 15 are printed there while nothing here receives them
  "$BACKMUX_TEST_BIN" start lost >/dev/null || return 1
  wait_screen lost 'reconnected to the process on here' || return 1
  for _ in $(seq 1 100); do [ "$(counted_lines lost | tail -1)" -gt 25 ] && break; sleep 0.1; done
  [ "$("$BACKMUX_TEST_BIN" logs lost | grep -o 'RUN [0-9]*')" = "$first" ] || { echo "another process runs there" >&2; return 1; }
  counted_lines lost >"$TEST_ROOT/lines"
  last=$(tail -1 "$TEST_ROOT/lines")
  [ "$last" -gt 25 ] && seq 1 "$last" | cmp -s - "$TEST_ROOT/lines" ||
    { echo "the output is not whole and once (to N $last):" >&2; tr '\n' ' ' <"$TEST_ROOT/lines" >&2; echo >&2; return 1; }
  [ "$(find "$source" -mindepth 1 -maxdepth 1 -type d | wc -l)" -eq 1 ] || return 1
  "$BACKMUX_TEST_BIN" info lost --json | python3 -c '
import json, sys
record = json.load(sys.stdin)
assert record["local_launch_uid"] == record["uid"]
assert record["store"] in ("user", "system")
# Replacing a relay no longer ends the lifetime or forces a resnapshot.
assert not record["runs_incomplete"] and not record["log_incomplete"] and not record["screens_incomplete"]
' || return 1
  "$BACKMUX_TEST_BIN" end lost >/dev/null || return 1
  wait_status lost 'Exited (129)' || return 1
}

# A number for a sleep there that only this run of the suite uses: other
# suites on this machine run the same commands, and pgrep sees them all.
# Match "^sleep N$": the local launcher and relay carry the command too.
sleep_mark() { echo "$1$$"; }

# end and kill reach the process there, and the record shows the exit status
# the machine reports.
test_remote_end_and_kill() {
  local folder mark
  mark=$(sleep_mark 7301)
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --name hup -- sh -c 'trap "exit 42" HUP; echo READY; while :; do sleep 0.1; done' >/dev/null || return 1
  wait_screen hup READY || return 1
  "$BACKMUX_TEST_BIN" end hup >/dev/null || return 1
  wait_status hup 'Exited (42)' || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --name hard -- sh -c "trap '' HUP TERM; echo READY; exec sleep $mark" >/dev/null || return 1
  wait_screen hard READY || return 1
  folder=$(remote_folder hard)
  "$BACKMUX_TEST_BIN" kill hard >/dev/null || return 1
  wait_status hard 'Exited (137)' || return 1
  ! pgrep -f "^sleep $mark\$" >/dev/null || { echo "the process there runs on" >&2; return 1; }
  for _ in $(seq 1 50); do [ -e "$folder" ] || break; sleep 0.1; done
  [ ! -e "$folder" ] || { echo "the folder on the machine was kept" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" kill --print hard 2>/dev/null; then echo "kill --print printed a command" >&2; return 1; fi
}

# While the machine cannot be reached, kill says so and the record shows the
# process running; the kill arrives once the machine is back, and the record
# shows the status it reports. Asked again, kill stops waiting: Lost, and a
# later start reconnects to the process.
test_remote_kill_while_unreachable() {
  local down="$TEST_ROOT/down" far gone
  far=$(sleep_mark 7302) gone=$(sleep_mark 7303)
  "$BACKMUX_TEST_BIN" remote add flaky -- sh -c "[ ! -e '$down' ] || exit 255; exec sh -c \"\$0\"" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host flaky --name far -- sh -c "echo READY; exec sleep $far" >/dev/null || return 1
  wait_screen far READY || return 1
  touch "$down" && kill -9 "$(transport_of far)"
  if "$BACKMUX_TEST_BIN" kill far 2>"$TEST_ROOT/err"; then echo "kill reported success with the machine down" >&2; return 1; fi
  grep -q 'has not reported that the process ended' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  wait_status far Up || return 1
  rm -f "$down"
  wait_status_long far 'Exited (137)' 250 || return 1
  ! pgrep -f "^sleep $far\$" >/dev/null || { echo "the process there runs on" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --host flaky --name gone -- sh -c "echo READY; exec sleep $gone" >/dev/null || return 1
  wait_screen gone READY || return 1
  touch "$down" && kill -9 "$(transport_of gone)"
  if "$BACKMUX_TEST_BIN" kill gone 2>/dev/null; then echo "kill reported success with the machine down" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" kill gone >/dev/null || return 1
  wait_status gone Lost || return 1
  pgrep -f "^sleep $gone\$" >/dev/null || { echo "the process there ended unasked" >&2; return 1; }
  rm -f "$down"
  "$BACKMUX_TEST_BIN" start gone >/dev/null || return 1
  wait_screen gone 'reconnected to the process on flaky' || return 1
  "$BACKMUX_TEST_BIN" kill gone >/dev/null || return 1
  wait_status gone 'Exited (137)' || return 1
  ! pgrep -f "^sleep $gone\$" >/dev/null || { echo "the process there runs on after start and kill" >&2; return 1; }
}

# restart ends the process there and starts the command again; after the
# relay here was lost, too, it ends the one still running there first.
test_remote_restart() {
  local runs
  "$BACKMUX_TEST_BIN" remote add here -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host here --name again -- sh -c 'echo "RUN $$"; exec cat' >/dev/null || return 1
  wait_screen again RUN || return 1
  "$BACKMUX_TEST_BIN" restart again >/dev/null || return 1
  for _ in $(seq 1 100); do [ "$("$BACKMUX_TEST_BIN" logs again | grep -c '^RUN')" = 2 ] && break; sleep 0.1; done
  kill -9 "$(record_field again pid)"
  wait_status again Lost || return 1
  "$BACKMUX_TEST_BIN" restart again >/dev/null || return 1
  wait_screen again 'the earlier process there ended with exit status 129' || return 1
  for _ in $(seq 1 100); do [ "$("$BACKMUX_TEST_BIN" logs again | grep -c '^RUN')" = 3 ] && break; sleep 0.1; done
  runs=$("$BACKMUX_TEST_BIN" logs again | tr -d '\r' | grep '^RUN' | sort -u | wc -l)
  [ "$runs" = 3 ] || { echo "$runs processes ran, not 3:" >&2; "$BACKMUX_TEST_BIN" logs again >&2; return 1; }
  [ "$(pgrep -fc "$HOME/.cache/backmux/remote/[0-9a-f]*/backmux-shim")" -le 2 ] || { echo "an old holder is still there" >&2; pgrep -af backmux-shim >&2; return 1; }
  "$BACKMUX_TEST_BIN" end again >/dev/null || return 1
  wait_status again 'Exited (129)' || return 1
}

# backmux installed on a machine whose system this build has no shim for (a
# 32-bit Raspberry Pi): the launch is a plain ssh session, as it is when
# backmux is not installed there, and remote ls says it is installed.
test_remote_installed_no_shim() {
  local there="$TEST_ROOT/pi32" out
  mkdir -p "$there" || return 1
  printf '#!/bin/sh\ncase $1 in -s) echo Linux ;; -m) echo armv7l ;; *) exec /bin/uname "$@" ;; esac\n' >"$there/uname" || return 1
  chmod +x "$there/uname" && ln -s "$BACKMUX_TEST_REAL_BIN" "$there/backmux" || return 1
  "$BACKMUX_TEST_BIN" remote add pi32 -- env "PATH=$there:/usr/bin:/bin" /bin/sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host pi32 --name p32 -- sh -c 'echo "ON PI32"; exec cat' >/dev/null || return 1
  wait_screen p32 'ON PI32' || return 1
  out=$("$BACKMUX_TEST_BIN" remote ls | grep '^pi32 ')
  grep -q 'Linux armv7l, installed' <<<"$out" || { echo "ls: $out" >&2; return 1; }
  [ ! -d "$HOME/.cache/backmux/remote" ] || { echo "a shim was copied for a system with none" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end p32 >/dev/null 2>&1 || true
}

# backmux remote rename on a machine added here: its color and the records of
# its processes move to the new name; a process running there keeps running
# and restarts there; the old name still starts a process there, recorded
# under the new name; a name another machine has is refused.
test_remote_rename() {
  local out
  "$BACKMUX_TEST_BIN" remote add box -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" remote add other -- sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" remote color box teal >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --host box --name onbox -- sh -c 'echo "RUN $$"; exec cat' >/dev/null || return 1
  wait_screen onbox RUN || return 1
  if "$BACKMUX_TEST_BIN" remote rename box other 2>"$TEST_ROOT/err"; then echo "a name another machine has was taken" >&2; return 1; fi
  grep -q 'the name other is taken by another machine' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" remote rename box crate)" = "Renamed box to crate." ] || return 1
  out=$("$BACKMUX_TEST_BIN" remote ls)
  { grep -q '^crate ' <<<"$out" && ! grep -q '^box ' <<<"$out"; } || { echo "ls: $out" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" remote color crate)" = teal ] || { echo "the color did not move" >&2; return 1; }
  [ "$(record_field onbox host)" = crate ] || { echo "the record names $(record_field onbox host)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send onbox --text 'STILL-THERE' -k Enter || return 1
  wait_screen onbox STILL-THERE || return 1
  "$BACKMUX_TEST_BIN" restart onbox >/dev/null || return 1
  for _ in $(seq 1 100); do [ "$("$BACKMUX_TEST_BIN" logs onbox | grep -c '^RUN')" = 2 ] && break; sleep 0.1; done
  [ "$("$BACKMUX_TEST_BIN" logs onbox | grep -c '^RUN')" = 2 ] || { echo "restart did not run it again" >&2; "$BACKMUX_TEST_BIN" logs onbox >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --host box --name viaold -- sh -c 'echo VIA-OLD; exec cat' >/dev/null || return 1
  wait_screen viaold VIA-OLD || return 1
  [ "$(record_field viaold host)" = crate ] || { echo "a launch by the old name names $(record_field viaold host)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end onbox >/dev/null && "$BACKMUX_TEST_BIN" end viaold >/dev/null || return 1
  wait_status onbox 'Exited' && wait_status viaold 'Exited' || return 1
  [ "$(record_field onbox host)" = crate ] || { echo "the exit stamp wrote back $(record_field onbox host)" >&2; return 1; }
  # renamed back: the name is the machine's again, not a pointer to crate
  [ "$("$BACKMUX_TEST_BIN" remote rename crate box)" = "Renamed crate to box." ] || return 1
  [ "$(record_field onbox host)" = box ] || return 1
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

test_remote_probe_deadline() {
  python3 - "$BACKMUX_TEST_BIN" <<'CHECK'
import os
import subprocess
import sys

bm = sys.argv[1]
env = dict(os.environ, BACKMUX_TEST_PROBE_MS="500")
for case, stream in [("closed", "exec 1>&- 2>&-"), ("open", "echo BACKMUX-SYSTEM Linux x86_64")]:
    # The transport stays alive past the deadline, even after SIGTERM.
    command = "trap '' TERM; " + stream + "; exec sleep 5"
    subprocess.run([bm, "remote", "add", case, "--", "sh", "-c", command], check=True)
    result = subprocess.run([bm, "remote", "check", case], capture_output=True, text=True,
                            env=env, timeout=3)
    assert result.returncode == 1 and "timed out" in result.stderr, result
listing = subprocess.check_output([bm, "remote", "ls"], text=True)
assert listing.count("not checked") == 2, listing
CHECK
}

register_remote_tests() {
  run_test "A remote probe deadline covers the streams and transport exit" test_remote_probe_deadline
  run_test "backmux remote add, ls and rm keep the remote machines; --host refuses a name not among them" test_remote_machines
  run_test "a terminal on a remote machine runs under the shim: its screen and input pass through a lost connection, and ending it removes its folder there" test_remote_terminal
  run_test "a remote process's exit status comes back to its record, with HOME reached through a symlink" test_remote_exit_status
  run_test "a remote process's output passes through lost connections whole, once and in order" test_remote_output_through_outages
  run_test "a remote process is recorded there at its own moments and kept here; a relaunch goes on in the same recording" test_remote_recording
  run_test "a relay killed here leaves the record Lost; start reconnects to the same process and its output arrives whole" test_remote_reconnect_after_lost_relay
  run_test "end and kill reach the remote process, and the record shows the exit status its machine reports" test_remote_end_and_kill
  run_test "kill waits for a machine that cannot be reached; asked again it stops waiting, and the record shows Lost" test_remote_kill_while_unreachable
  run_test "restart ends the remote process and starts it again, also after the relay here was lost" test_remote_restart
  run_test "a machine of a system with no shim gets a plain ssh session; one that cannot be reached starts nothing" test_remote_plain_ssh
  run_test "a machine with backmux installed but no shim for its system gets a plain ssh session, as without backmux" test_remote_installed_no_shim
  run_test "remote rename on a machine added here moves its color and processes; one running there keeps running and restarts; the old name still reaches it" test_remote_rename
}
