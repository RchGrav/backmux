# The suite's test runner: run_test and finish_tests. Sourced by
# tests/test_backmux.sh, which defines new_env, cleanup_env and the rest.
#
# run_test DESC FN [TIMES] runs FN in a fresh environment (new_env) with a
# deadline of BACKMUX_TEST_TIMEOUT seconds, TIMES times over when given, and
# reports PASS, FAIL or SKIP. TIMES is for a test whose own work takes the
# CPU, such as a build: its time grows with the machine's load.
#
# BACKMUX_TEST_JOBS=N runs up to N tests at once. The default is the CPU
# count. It is 1 when the test user needs sudo, because those tests share one
# home directory; otherwise each test has its own TEST_ROOT and HOME. A test
# running alongside others has its output held in a file and printed whole
# when it ends, in the order the tests finish. With 1 job, output is live.
#
# Each test's run time is kept, and finish_tests lists the slowest
# BACKMUX_TEST_SLOWEST tests (default 10; 0 lists none). With several jobs,
# tests share the CPUs, so a time is longer than the test alone would take.
#
# BACKMUX_TEST_SHARD=k/N (1 <= k <= N) runs only shard k of N matched tests
# using modulo partitioning: (TEST_INDEX - 1) % N == (k - 1).
#
# Compatible with bash 3.2 (macOS) and bash >= 4.3 (uses event-driven wait -n).

TEST_JOBS=""
TEST_PIDS=()
TEST_OUTS=()
TEST_SEQ=0
TEST_INDEX=0
TEST_SHARD_INDEX=1
TEST_SHARD_TOTAL=1
TEST_HAS_WAIT_N=0
if [ "${BASH_VERSINFO[0]:-0}" -gt 4 ] ||
   { [ "${BASH_VERSINFO[0]:-0}" -eq 4 ] && [ "${BASH_VERSINFO[1]:-0}" -ge 3 ]; }; then
  TEST_HAS_WAIT_N=1
fi

if [ -n "${BACKMUX_TEST_SHARD:-}" ]; then
  case "$BACKMUX_TEST_SHARD" in
    */*/*|/*|*/|*[!0-9/]*)
      echo "FATAL: BACKMUX_TEST_SHARD must be k/N (1 <= k <= N), got '$BACKMUX_TEST_SHARD'" >&2
      exit 1
      ;;
    */*)
      TEST_SHARD_INDEX=${BACKMUX_TEST_SHARD%%/*}
      TEST_SHARD_TOTAL=${BACKMUX_TEST_SHARD#*/}
      if [ -z "$TEST_SHARD_INDEX" ] || [ -z "$TEST_SHARD_TOTAL" ] ||
         [ "$((10#$TEST_SHARD_TOTAL))" -lt 1 ] ||
         [ "$((10#$TEST_SHARD_INDEX))" -lt 1 ] ||
         [ "$((10#$TEST_SHARD_INDEX))" -gt "$((10#$TEST_SHARD_TOTAL))" ]; then
        echo "FATAL: BACKMUX_TEST_SHARD must be k/N (1 <= k <= N), got '$BACKMUX_TEST_SHARD'" >&2
        exit 1
      fi
      TEST_SHARD_INDEX=$((10#$TEST_SHARD_INDEX))
      TEST_SHARD_TOTAL=$((10#$TEST_SHARD_TOTAL))
      ;;
    *)
      echo "FATAL: BACKMUX_TEST_SHARD must be k/N (1 <= k <= N), got '$BACKMUX_TEST_SHARD'" >&2
      exit 1
      ;;
  esac
fi

wait_for_slot() {
  if [ "$TEST_HAS_WAIT_N" -eq 1 ]; then
    local rc=0
    wait -n 2>/dev/null || rc=$?
    [ "$rc" -ne 127 ] || sleep 0.05
  else
    sleep 0.1
  fi
}

# Milliseconds since the epoch; whole seconds where bash has no EPOCHREALTIME.
now_ms() {
  if [ -n "${EPOCHREALTIME:-}" ]; then
    local t=${EPOCHREALTIME/,/.}
    echo $((${t%.*} * 1000 + 10#$(printf '%.3s' "${t#*.}")))
  else
    echo $((SECONDS * 1000))
  fi
}

# One test, start to end. The verdict goes to the file $1 as one line:
# pass, fail or skip, a tab, the run time in milliseconds, a tab, then the
# description. $4: the deadline's multiple (run_test's TIMES).
run_one() {
  local verdict_file="$1" desc="$2" fn="$3" times="${4:-1}" rc="" pid verdict started
  local timeout_secs=$((BACKMUX_TEST_TIMEOUT * times))
  local timed_out_file="$verdict_file.timeout" wd_fifo="$verdict_file.wd" watchdog_pid=""
  echo "RUN: $desc"
  started=$(now_ms)
  if ! new_env; then
    printf 'fail\t0\t%s\n' "$desc" >"$verdict_file"
    return
  fi
  export HOME TEST_ROOT BACKMUX_TEST_BIN BACKMUX_TEST_REAL_BIN BACKMUX_TEST_SYSTEM_STATE_DIR ROOT_HOME ACTOR_HOME
  export TEST_USER TEST_UID TEST_GID USER_ACTOR_NEEDS_SUDO ROOT_ACTOR_AVAILABLE SUDO_BIN
  export BACKMUX_ACTOR_HOME BACKMUX_ACTOR_USER BACKMUX_ACTOR_SUDO_BIN BACKMUX_USER_ACTOR_NEEDS_SUDO
  # Help is for its reader (runtime/help_reader.c); the suite reads the
  # person's pages whoever runs it, an agent included. Reader tests set it.
  export BACKMUX_TEST_HELP_READER=person
  rm -f "$timed_out_file" "$wd_fifo"
  mkfifo "$wd_fifo"
  set +e
  # On failure, name the last step that ran (a `|| return 1` says nothing).
  ( set -Eeuo pipefail; set -T
    # bash 3.2 also runs the DEBUG trap for the EXIT handler's own commands.
    trap '[[ $BASH_COMMAND == return* || $BASH_COMMAND == bm_rc=* || $BASH_COMMAND == "trap - DEBUG" ]] || bm_step="$BASH_COMMAND (${BASH_SOURCE[0]##*/}:$LINENO)"' DEBUG
    trap 'bm_rc=$?; trap - DEBUG; case $bm_rc in 0|77|78) ;; *) printf "failed at: %s\n" "${bm_step:-?}" >&2 ;; esac' EXIT
    "$fn" ) &
  pid=$!
  # Event-driven timeout watchdog using builtin `read -t` on a FIFO (zero child
  # `sleep` processes, so nothing can orphan to PPID=1 on fast tests).
  (
    if read -r -t "$timeout_secs" _ <>"$wd_fifo" 2>/dev/null; then
      exit 0
    fi
    if kill -0 "$pid" 2>/dev/null; then
      : >"$timed_out_file"
      print_timeout_diagnostics "$desc" "$fn" "$timeout_secs"
      terminate_pid_tree "$pid" TERM
      sleep 0.5
      terminate_pid_tree "$pid" KILL
    fi
  ) &
  watchdog_pid=$!
  wait "$pid"
  rc=$?
  if [ -f "$timed_out_file" ]; then
    wait "$watchdog_pid" 2>/dev/null || true
    rm -f "$timed_out_file" "$wd_fifo"
    rc=124
  else
    printf '\n' 1<>"$wd_fifo" 2>/dev/null || true
    kill "$watchdog_pid" 2>/dev/null || true
    wait "$watchdog_pid" 2>/dev/null || true
    rm -f "$wd_fifo"
  fi
  set -e
  if [ "$rc" -eq 0 ]; then
    verdict=pass
  elif [ "$rc" -eq 78 ]; then
    verdict=skip
  elif [ "$rc" -eq 77 ]; then
    if [ "${BACKMUX_REQUIRE_ROOT_TESTS:-0}" -eq 1 ]; then
      verdict=fail desc="$desc (skipped, but BACKMUX_REQUIRE_ROOT_TESTS=1)"
    else
      verdict=skip
    fi
  else
    verdict=fail
  fi
  printf '%s\t%s\t%s\n' "$verdict" "$(($(now_ms) - started))" "$desc" >"$verdict_file"
  cleanup_env
}

# Counts a finished test's verdict and prints its PASS, FAIL or SKIP line.
report_verdict() {
  local verdict ms desc
  if ! IFS=$'\t' read -r verdict ms desc <"$1"; then
    fail "$2 (no verdict)"
    return
  fi
  printf '%s\t%s\n' "$ms" "$desc" >>"$SUITE_ROOT/test-times"
  case "$verdict" in
    pass) pass "$desc" ;;
    skip) skip_note "$desc" ;;
    *) fail "$desc" ;;
  esac
}

# Prints and counts every test that has finished.
collect_tests() {
  local i pid pids=() outs=()
  for i in "${!TEST_PIDS[@]}"; do
    pid=${TEST_PIDS[$i]}
    if kill -0 "$pid" 2>/dev/null; then
      pids+=("$pid")
      outs+=("${TEST_OUTS[$i]}")
      continue
    fi
    wait "$pid" 2>/dev/null || true
    cat "${TEST_OUTS[$i]}"
    report_verdict "${TEST_OUTS[$i]}.verdict" "${TEST_OUTS[$i]}"
  done
  TEST_PIDS=(${pids[@]+"${pids[@]}"})
  TEST_OUTS=(${outs[@]+"${outs[@]}"})
}

run_test() {
  local desc="$1" fn="$2" times="${3:-1}" out
  # BACKMUX_TEST_ONLY=<regex>: run only tests whose function or description match.
  if [ -n "${BACKMUX_TEST_ONLY:-}" ] && ! [[ "$fn $desc" =~ $BACKMUX_TEST_ONLY ]]; then return 0; fi
  TEST_INDEX=$((TEST_INDEX + 1))
  if [ "$TEST_SHARD_TOTAL" -gt 1 ] && [ $(( (TEST_INDEX - 1) % TEST_SHARD_TOTAL )) -ne $((TEST_SHARD_INDEX - 1)) ]; then
    return 0
  fi
  if [ -z "$TEST_JOBS" ]; then
    TEST_JOBS=${BACKMUX_TEST_JOBS:-$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 1)}
    if [ -z "${BACKMUX_TEST_JOBS:-}" ] && [ -r /proc/sys/fs/inotify/max_user_instances ]; then
      local inotify_max inotify_cap
      inotify_max=$(cat /proc/sys/fs/inotify/max_user_instances 2>/dev/null || true)
      if [[ "$inotify_max" =~ ^[0-9]+$ ]]; then
        inotify_cap=$((inotify_max / 32))
        [ "$inotify_cap" -ge 1 ] || inotify_cap=1
        [ "$TEST_JOBS" -le "$inotify_cap" ] || TEST_JOBS=$inotify_cap
      fi
    fi
    [ "$USER_ACTOR_NEEDS_SUDO" -ne 1 ] || TEST_JOBS=1
  fi
  TEST_SEQ=$((TEST_SEQ + 1))
  out="$SUITE_ROOT/test-output.$TEST_SEQ"
  if [ "$TEST_JOBS" -le 1 ]; then
    run_one "$out.verdict" "$desc" "$fn" "$times"
    report_verdict "$out.verdict" "$desc"
    return 0
  fi
  while [ "${#TEST_PIDS[@]}" -ge "$TEST_JOBS" ]; do
    collect_tests
    [ "${#TEST_PIDS[@]}" -lt "$TEST_JOBS" ] || wait_for_slot
  done
  ( run_one "$out.verdict" "$desc" "$fn" "$times" ) >"$out" 2>&1 &
  TEST_PIDS+=("$!")
  TEST_OUTS+=("$out")
}

# Waits for every test still running, printing each as it finishes.
finish_tests() {
  local n=${BACKMUX_TEST_SLOWEST:-10}
  while [ "${#TEST_PIDS[@]}" -gt 0 ]; do
    collect_tests
    [ "${#TEST_PIDS[@]}" -eq 0 ] || wait_for_slot
  done
  [ "$n" -gt 0 ] && [ -s "$SUITE_ROOT/test-times" ] || return 0
  echo "slowest tests (seconds, $TEST_JOBS at a time):"
  # awk reads to the end: head would close the pipe early, and sort's
  # SIGPIPE under pipefail ended the suite before its summary
  sort -t "$(printf '\t')" -k1,1nr "$SUITE_ROOT/test-times" |
    awk -F '\t' -v n="$n" 'NR <= n { printf "  %6.1f  %s\n", $1 / 1000, $2 }'
}
