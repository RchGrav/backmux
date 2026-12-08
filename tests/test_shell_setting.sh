# tests/test_shell_setting.sh - a launch record's Shell setting (backmux set
# NAME shell=; runtime/restore.c, runtime/call.c). Shell on: the shell
# starts and the program is typed into it, so the process stays at the
# shell's prompt when the program ends; off: the program runs directly and
# the process ends with it. Saving a shell that runs a program fills in
# Shell and the program. Sourced by test_backmux.sh, which calls
# register_shell_setting_tests; wait_status and record_field come from
# test_remote.sh.

# Waits until info NAME shows a line matching the pattern.
info_until() {
  local i
  for i in $(seq 1 50); do
    "$BACKMUX_TEST_BIN" info "$1" 2>/dev/null | grep -q -- "$2" && return 0
    sleep 0.1
  done
  echo "info $1 never showed $2:" >&2
  "$BACKMUX_TEST_BIN" info "$1" >&2 2>&1 || true
  return 1
}

test_shell_setting() {
  command -v bash >/dev/null 2>&1 || skip "no bash"
  # the output differs from the typed line: SP-$((40+2)) prints SP-42
  "$BACKMUX_TEST_BIN" -dt --name sp -- sh -c 'echo SP-$((40+2))' >/dev/null || return 1
  wait_status sp 'Exited (0)' || return 1
  if "$BACKMUX_TEST_BIN" set sp shell=nosuchshell 2>"$TEST_ROOT/err"; then echo "a shell that does not exist was set" >&2; return 1; fi
  grep -q "shell: 'nosuchshell' was not found" "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" set sp shell=bash 2>/dev/null || return 1
  info_until sp '^shell: */.*bash (the program is typed into it)$' || return 1
  "$BACKMUX_TEST_BIN" recall sp >/dev/null 2>&1 || return 1
  wait_screen sp 'SP-42' || return 1
  sleep 0.5
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.State.Status}}' sp)" = running ] || { echo "the shell did not stay after the program" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end sp >/dev/null 2>&1 || true
  wait_status sp 'Exited' || return 1
  # off: the program runs directly again, and the process ends with it
  "$BACKMUX_TEST_BIN" unset sp shell 2>/dev/null || return 1
  if "$BACKMUX_TEST_BIN" info sp | grep -q '^shell: .*(the program is typed into it)$'; then echo "unset shell left it on" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" recall sp >/dev/null 2>&1 || return 1
  wait_status sp 'Exited (0)' || return 1
}

# Saving bash running a program fills in Shell (bash) and the program with
# its arguments; recall types it into bash again.
test_shell_setting_from_save() {
  command -v bash >/dev/null 2>&1 || skip "no bash"
  "$BACKMUX_TEST_BIN" -dt --name bc -- bash --norc >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait bc --match '$' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send bc 'sleep 301' --enter >/dev/null || return 1
  info_until bc '^workload:  sleep 301' || return 1
  "$BACKMUX_TEST_BIN" save bc >/dev/null 2>&1 || return 1
  info_until bc '^shell: */.*bash (the program is typed into it)$' || return 1
  info_until bc '^program:   /.*sleep$' || return 1
  info_until bc '^args:      301$' || return 1
  "$BACKMUX_TEST_BIN" end bc >/dev/null 2>&1 || true
  wait_status bc 'Exited' || return 1
  "$BACKMUX_TEST_BIN" recall bc >/dev/null 2>&1 || return 1
  info_until bc '^workload:  .*sleep 301' || return 1
  "$BACKMUX_TEST_BIN" end bc >/dev/null 2>&1 || true
}

register_shell_setting_tests() {
  run_test "set shell=: on, the program is typed into that shell and the process stays at its prompt; unset, it runs directly and ends with the program" test_shell_setting
  run_test "save fills in Shell and the program for a shell running a program; recall types it into the shell again" test_shell_setting_from_save
}
