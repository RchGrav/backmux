# tests/test_docker.sh - the Docker-style surface: commands that must act as
# Docker's do, for scripts written for docker. Sourced by test_backmux.sh,
# which registers these with run_test. Why a file of its own: the 500-line
# rule (AGENTS.md) - new tests go in files by area.

# backmux run reads docker run's grammar: the first operand is the program
# (never a backmux verb), -w is the working directory, arguments pass as
# typed, no terminal without -t, the program's exit status comes back, a
# detached run keeps it for wait, and run's own errors exit 125.
test_docker_run_grammar() {
  local rc out dir
  rc=0; "$BACKMUX_TEST_BIN" run list >/dev/null 2>"$TEST_ROOT/dr.err" || rc=$?
  [ "$rc" -eq 127 ] && grep -q "cannot start 'list'" "$TEST_ROOT/dr.err" || { echo "run list: rc=$rc" >&2; cat "$TEST_ROOT/dr.err" >&2; return 1; }
  dir=$(cd /tmp && pwd -P)
  [ "$("$BACKMUX_TEST_BIN" run --rm -w /tmp /bin/pwd)" = "$dir" ] || { echo "run -w /tmp" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" run --rm --workdir=/tmp /bin/pwd)" = "$dir" ] || { echo "run --workdir=/tmp" >&2; return 1; }
  mkdir -p "$TEST_ROOT/args/etcx"
  [ "$(cd "$TEST_ROOT/args" && "$BACKMUX_TEST_BIN" run --rm /bin/echo etcx)" = etcx ] || { echo "a path-like argument was rewritten" >&2; return 1; }
  rc=0; out=$("$BACKMUX_TEST_BIN" run --rm sh -c 'tty; exit 42' 2>/dev/null) || rc=$?
  [ "$rc" -eq 42 ] && [ "$out" = "not a tty" ] || { echo "run without -t: rc=$rc out=$out" >&2; return 1; }
  [ "$(TS_RUN_E=passed "$BACKMUX_TEST_BIN" run --rm -e TS_RUN_E sh -c 'echo "$TS_RUN_E"')" = passed ] || { echo "-e KEY did not pass it through" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" run -d sh -c 'exit 42' 2>"$TEST_ROOT/dr.err") || return 1
  printf '%s\n' "$out" | grep -Eqx '[a-f][0-9a-f]{63}' && [ ! -s "$TEST_ROOT/dr.err" ] ||
    { echo "run -d printed: $out / $(cat "$TEST_ROOT/dr.err")" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" wait "$out" 2>/dev/null)" = 42 ] || { echo "run -d lost the exit status" >&2; return 1; }
  for args in "" "--bogus x" "-z x" "-p 80:80 x" "-w"; do
    rc=0; "$BACKMUX_TEST_BIN" run $args >/dev/null 2>&1 || rc=$?
    [ "$rc" -eq 125 ] || { echo "run $args: rc=$rc (want 125)" >&2; return 1; }
  done
  local retained before after
  retained=$("$BACKMUX_TEST_BIN" create --name planned -e PLAN_MARK=initial -w /tmp sh -c 'pwd; exit 23') || return 1
  [ "$("$BACKMUX_TEST_BIN" inspect -f '{{.State.Status}}' "$retained")" = created ] || return 1
  rc=0; out=$("$BACKMUX_TEST_BIN" start -a planned) || rc=$?
  [ "$rc" -eq 23 ] && [ "$out" = "$dir" ] || return 1
  [ "$("$BACKMUX_TEST_BIN" wait "$retained")" = 23 ] || return 1
  "$BACKMUX_TEST_BIN" set planned "working=$TEST_ROOT" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" set planned args -- -c 'exit 17' >/dev/null || return 1
  rc=0; "$BACKMUX_TEST_BIN" start -a planned >/dev/null || rc=$?
  [ "$rc" -eq 17 ] || return 1
  "$BACKMUX_TEST_BIN" inspect planned | python3 -c '
import json, sys
item = json.load(sys.stdin)[0]
assert item["initial_launch"]["argv"] == ["sh", "-c", "pwd; exit 23"]
assert item["initial_launch"]["cwd"] == sys.argv[1]
assert item["initial_launch"]["env"] == ["PLAN_MARK=initial"]
assert item["State"]["ExitCode"] == 17
' "$dir" || return 1
  retained=$("$BACKMUX_TEST_BIN" run -d --rm --name restartable -- /bin/sleep 60) || return 1
  before=$("$BACKMUX_TEST_BIN" inspect -f '{{.State.Pid}}' "$retained") || return 1
  [ "$("$BACKMUX_TEST_BIN" restart --timeout 0 restartable)" = restartable ] || return 1
  after=$("$BACKMUX_TEST_BIN" inspect -f '{{.State.Pid}}' "$retained") || return 1
  [ "$before" != "$after" ] && [ "$after" -gt 1 ] || return 1
  [ "$("$BACKMUX_TEST_BIN" stop restartable)" = restartable ] || return 1
}

test_docker_log_streams_and_timestamps() {
  local rc=0
  local seconds
  for seconds in 1 2 4 8 16; do
    "$BACKMUX_TEST_BIN" config set keyframe-seconds "$seconds" &&
      [ "$("$BACKMUX_TEST_BIN" config get keyframe-seconds)" = "$seconds" ] || return 1
  done
  ! "$BACKMUX_TEST_BIN" config set keyframe-seconds 3 >/dev/null 2>&1 || return 1
  [ "$("$BACKMUX_TEST_BIN" config get keyframe-seconds)" = 16 ] || return 1
  local out="$TEST_ROOT/stdout" err="$TEST_ROOT/stderr"
  "$BACKMUX_TEST_BIN" run --name streams sh -c 'printf "standard output\n"; printf "standard error\n" >&2; exit 42' \
    >"$out" 2>"$err" || rc=$?
  [ "$rc" -eq 42 ] && grep -qx 'standard output' "$out" && grep -qx 'standard error' "$err" || return 1
  "$BACKMUX_TEST_BIN" logs --timestamps --since 2000-01-01T00:00:00Z streams >"$out" 2>"$err" || return 1
  local stamp='^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}\.[0-9]{9}Z '
  grep -Eq "${stamp}standard output$" "$out" && grep -Eq "${stamp}standard error$" "$err" || return 1
  "$BACKMUX_TEST_BIN" logs --until=2000-01-01 streams >"$out" 2>"$err" || return 1
  [ ! -s "$out" ] && [ ! -s "$err" ] || return 1
  local terminal_id detached_id waiter_id
  terminal_id=$("$BACKMUX_TEST_BIN" run -dt --name terminal-log sh -c 'printf "terminal output\n"; printf "terminal error\n" >&2') || return 1
  "$BACKMUX_TEST_BIN" wait terminal-log >/dev/null || return 1
  "$BACKMUX_TEST_BIN" config unset keyframe-seconds || return 1
  detached_id=$("$BACKMUX_TEST_BIN" -d -- /bin/echo brokerless-output 2>&1 | extract_id) || return 1
  waiter_id=$("$BACKMUX_TEST_BIN" -dw -- /bin/echo brokerless-waiter 2>&1 | extract_id) || return 1
  "$BACKMUX_TEST_BIN" wait "$waiter_id" >/dev/null || return 1
  local detached_log
  detached_log=$(log_path "$detached_id") || return 1
  for _ in $(seq 20); do
    if grep -qx brokerless-output "$detached_log"; then break; fi
    sleep 0.05
  done
  grep -qx brokerless-output "$detached_log" || return 1
  grep -qx brokerless-waiter "$(log_path "$waiter_id")" || return 1
  python3 -c 'import sys; assert open(sys.argv[1], "rb").read(4).hex() == "28b52ffd"' \
    "$(log_path "$terminal_id")" || return 1
  "$BACKMUX_TEST_BIN" logs -t terminal-log >"$out" 2>"$err" || return 1
  grep -Eq "${stamp}terminal output" "$out" && grep -Eq "${stamp}terminal error" "$out" && [ ! -s "$err" ] || return 1
  rc=0
  printf 'pipe data\n' | "$BACKMUX_TEST_BIN" run -i --name split-pipe sh -c \
    'IFS= read -r line; printf "%s\n" "$line"; printf "pipe error\n" >&2; exit 37' >"$out" 2>"$err" || rc=$?
  [ "$rc" -eq 37 ] && grep -qx 'pipe data' "$out" && grep -qx 'pipe error' "$err" || return 1
  "$BACKMUX_TEST_BIN" logs split-pipe >"$out" 2>"$err" || return 1
  grep -qx 'pipe data' "$out" && grep -qx 'pipe error' "$err" || return 1

  "$BACKMUX_TEST_BIN" run -di --name archive-pipes /bin/sh -c '
    printf "standard "; sleep 0.2; echo "separate error" >&2; sleep 0.2; echo "output"
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait archive-pipes >/dev/null || return 1
  "$THST_TEXT" "$(recording_of archive-pipes)" >"$out" || return 1
  grep -qx 'standard output' "$out" && grep -qx 'separate error' "$out" || return 1

  "$BACKMUX_TEST_BIN" run -di --name docker-attach /bin/sh -c '
    IFS= read -r line; [ "$line" = release ] || exit 99
    echo attach-out; echo attach-err >&2; exit 42
  ' >/dev/null || return 1
  # Release the command with input from a separate process, after the attach starts.
  (sleep 0.3; "$BACKMUX_TEST_BIN" send docker-attach release --enter) &
  local ending=$!
  rc=0
  printf 'ignored\n' | "$BACKMUX_TEST_BIN" attach --no-stdin docker-attach >"$out" 2>"$err" || rc=$?
  wait "$ending" || return 1
  [ "$rc" -eq 42 ] && grep -qx attach-out "$out" && grep -qx attach-err "$err" || return 1

  "$BACKMUX_TEST_BIN" run -di --name archive-burst seq 64000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait archive-burst >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs archive-burst >"$out" || return 1
  cmp <(seq 64000) "$out" || return 1
  "$BACKMUX_TEST_BIN" logs --tail 3 archive-burst >"$out" || return 1
  cmp <(seq 63998 64000) "$out" || return 1
  "$THST_TEXT" "$(recording_of archive-burst)" --size 80x4 >"$out" || return 1
  grep -qx 64000 "$out"
}

test_exec_uses_existing_childless_shell() {
  local here="$TEST_ROOT/exec-here" there="$TEST_ROOT/exec-there" rc=0
  mkdir -p "$here" "$there"
  ts_start exec-shell "$here" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send exec-shell 'export EXEC_INHERITED=kept; printf "EXEC_READY\n"' --enter || return 1
  "$BACKMUX_TEST_BIN" wait exec-shell --regex '^EXEC_READY$' --timeout 4000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" exec -w "$there" -e EXEC_OVERRIDE=value exec-shell /bin/sh -c \
    'pwd -P; printf "%s\n" "$EXEC_INHERITED" "$EXEC_OVERRIDE" "$1" "$2"; echo witness >&2; exit 42' \
    test --system --quiet >"$TEST_ROOT/exec.out" 2>"$TEST_ROOT/exec.err" || rc=$?
  [ "$rc" -eq 42 ] && grep -qx 'witness' "$TEST_ROOT/exec.err" ||
    { echo "exec status $rc" >&2; cat "$TEST_ROOT/exec.err" >&2; return 1; }
  [ "$(cat "$TEST_ROOT/exec.out")" = "$(printf '%s\n' "$(cd "$there" && pwd -P)" kept value --system --quiet)" ] ||
    { cat "$TEST_ROOT/exec.out" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" exec exec-shell /bin/pwd -P)" = "$(cd "$here" && pwd -P)" ] || return 1
  printf 'a\0b' >"$TEST_ROOT/binary-input"
  "$BACKMUX_TEST_BIN" exec -i exec-shell /bin/cat <"$TEST_ROOT/binary-input" >"$TEST_ROOT/binary-output" || return 1
  cmp "$TEST_ROOT/binary-input" "$TEST_ROOT/binary-output" || return 1
  [ -z "$("$BACKMUX_TEST_BIN" exec -d exec-shell /bin/echo DETACHED-EXEC)" ] || return 1
  "$BACKMUX_TEST_BIN" wait exec-shell --regex '^DETACHED-EXEC$' --timeout 4000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send exec-shell 'sleep 30 & printf "HAS_CHILD\n"' --enter || return 1
  "$BACKMUX_TEST_BIN" wait exec-shell --regex '^HAS_CHILD$' --timeout 4000 >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" exec exec-shell /bin/echo refused >"$TEST_ROOT/exec.out" 2>"$TEST_ROOT/exec.err"; then return 1; fi
  [ ! -s "$TEST_ROOT/exec.out" ] && grep -q 'shell has child processes' "$TEST_ROOT/exec.err" || return 1
  "$BACKMUX_TEST_BIN" end exec-shell >/dev/null 2>&1
}
