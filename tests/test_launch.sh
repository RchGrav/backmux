# backmux manager launch: what r and Enter do in the Record Manager.
# Sourced by tests/test_backmux.sh, which registers it with run_test.

# The last DIR= line a process's log holds.
launch_dir_of() { "$BACKMUX_TEST_BIN" logs "$1" | grep '^DIR=' | tail -1; }

# launch starts in the caller's folder (the Record Manager runs it in the
# active pane's) unless the record pins one with set working=. A launch does
# not change the record's working folder: relaunch, which layout restore uses,
# still starts where the process was first launched. With multi=on, each
# launch is a new process from the launch recipe, with its own Backmux ID and
# the record's name with the next free number (agent-2, agent-3), and the
# record stays as it was; relaunch still starts the process under its own ID.
test_manager_launch_folder_and_multi() {
  local base a b c id first second rc=0
  base=$(actor_dir) || return 1
  a="$base/a" b="$base/b" c="$base/c"
  mkdir -p "$a" "$b" "$c" || return 1
  [ "${USER_ACTOR_NEEDS_SUDO:-0}" -ne 1 ] || chown "$TEST_UID:$TEST_GID" "$a" "$b" "$c" || return 1
  id=$(cd "$a" && "$BACKMUX_TEST_BIN" -dw --name agent -- sh -c 'echo "DIR=$(pwd)"') || return 1
  "$BACKMUX_TEST_BIN" wait agent --exit --timeout 5000 >/dev/null || return 1
  [ "$(launch_dir_of agent)" = "DIR=$a" ] || { echo "first run: $(launch_dir_of agent)" >&2; return 1; }

  [ "$(cd "$b" && "$BACKMUX_TEST_BIN" manager launch agent 2>/dev/null)" = "$id" ] ||
    { echo "launch did not start the process under its own ID" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait agent --exit --timeout 5000 >/dev/null || return 1
  [ "$(launch_dir_of agent)" = "DIR=$b" ] || { echo "launch from b ran in: $(launch_dir_of agent)" >&2; return 1; }

  (cd "$c" && "$BACKMUX_TEST_BIN" manager relaunch agent >/dev/null 2>&1) || return 1
  "$BACKMUX_TEST_BIN" wait agent --exit --timeout 5000 >/dev/null || return 1
  [ "$(launch_dir_of agent)" = "DIR=$a" ] || { echo "relaunch from c ran in: $(launch_dir_of agent)" >&2; return 1; }

  "$BACKMUX_TEST_BIN" set agent "working=$a" >/dev/null 2>&1 || return 1
  (cd "$c" && "$BACKMUX_TEST_BIN" manager launch agent >/dev/null 2>&1) || return 1
  "$BACKMUX_TEST_BIN" wait agent --exit --timeout 5000 >/dev/null || return 1
  [ "$(launch_dir_of agent)" = "DIR=$a" ] || { echo "pinned launch from c ran in: $(launch_dir_of agent)" >&2; return 1; }

  "$BACKMUX_TEST_BIN" unset agent working >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" set agent multi=on >/dev/null 2>&1 || return 1
  out_has '^multi: *on' "$BACKMUX_TEST_BIN" info agent || return 1
  first=$(cd "$b" && "$BACKMUX_TEST_BIN" manager launch agent 2>/dev/null) || return 1
  second=$(cd "$c" && "$BACKMUX_TEST_BIN" manager launch agent 2>/dev/null) || return 1
  [ -n "$first" ] && [ -n "$second" ] && [ "$first" != "$id" ] && [ "$second" != "$id" ] && [ "$first" != "$second" ] ||
    { echo "multi=on launches: $id, $first, $second" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.Name}}' "$first") $("$BACKMUX_TEST_BIN" inspect --format '{{.Name}}' "$second")" = 'agent-2 agent-3' ] ||
    { echo "the copies are not named agent-2 and agent-3" >&2; "$BACKMUX_TEST_BIN" list all >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait "$first" --exit --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait "$second" --exit --timeout 5000 >/dev/null || return 1
  [ "$(launch_dir_of "$first")" = "DIR=$b" ] && [ "$(launch_dir_of "$second")" = "DIR=$c" ] ||
    { echo "copies ran in: $(launch_dir_of "$first"), $(launch_dir_of "$second")" >&2; return 1; }
  out_has ' agent$' "$BACKMUX_TEST_BIN" list all || return 1
  [ "$(launch_dir_of agent)" = "DIR=$a" ] || { echo "a copy changed the record's log" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" manager relaunch agent 2>/dev/null)" = "$id" ] ||
    { echo "relaunch with multi=on did not start the process under its own ID" >&2; return 1; }

  "$BACKMUX_TEST_BIN" set agent multi=maybe >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 1 ] || { echo "set multi=maybe exited $rc, not 1 (usage)" >&2; return 1; }
}
