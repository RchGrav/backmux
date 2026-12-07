# tests/test_inherit.sh - what a process started by Backmux inherits from
# the process that started it. Sourced by test_backmux.sh, which registers
# these with run_test; its helpers (start_term, out_has) are used here. Why a
# file of its own: the 500-line rule (AGENTS.md).

# A bash terminal started from a Backmux bash terminal inherits that shell's
# PROMPT_COMMAND, which ends in that shell's prompt hook. The hook writes to
# that shell's pipes by descriptor number. The new shell keeps the person's
# own part and drops the inherited hook. Before, the new shell ran both, and
# the inherited hook printed "bash: 99: Bad file descriptor" at each prompt.
test_shell_drops_an_inherited_prompt_hook() {
  command -v bash >/dev/null 2>&1 || { skip "no bash"; return; }
  PROMPT_COMMAND=$'OWN_PART=ran\n__backmux_dispatch() { :; }; builtin printf "p\\n" >&99' \
    "$BACKMUX_TEST_BIN" -dt --name hookshell -- bash --norc >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait hookshell --match '$' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send hookshell 'echo "hooks=$(echo "$PROMPT_COMMAND" | grep -c __backmux_dispatch) own=$OWN_PART"' --enter || return 1
  "$BACKMUX_TEST_BIN" wait hookshell --regex '^hooks=1 own=ran$' --timeout 5000 >/dev/null || { echo "the inherited hook was kept, or the person's own part was dropped" >&2; "$BACKMUX_TEST_BIN" peek hookshell >&2; return 1; }
  ! out_has 'Bad file descriptor' "$BACKMUX_TEST_BIN" peek hookshell || { echo "the inherited hook ran" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end hookshell >/dev/null 2>&1 || true
}

# Ctrl-Space Enter runs backmux -dt from the workspace and reads the new
# terminal's ID from a temporary file. The new shell gets none of the
# workspace's temporary files. Before, it inherited them by descriptor
# number, and a write of the shell's could land in a later launch's output.
test_new_terminal_inherits_no_workspace_file() {
  [ -d /proc/self/fd ] || { skip "no /proc"; return; }
  local wpid name pid n
  "$BACKMUX_TEST_BIN" detach --name inh -- sh -c 'exec cat' >/dev/null || return 1
  start_term inhterm inh 100 24 || return 1
  wpid=$("$BACKMUX_TEST_BIN" inspect inhterm | sed -n 's/.*"pid": \([0-9]*\).*/\1/p' | head -n1)
  "$BACKMUX_TEST_BIN" send inhterm -k C-Space -k Enter || return 1
  for n in $(seq 1 50); do
    # the workspace writes its place file when its first pane is added
    name=$(awk '/^[0-9][0-9][A-D] / && $3 != "inh" {print $3}' "$HOME/.local/state/backmux/chat/mux.$wpid" 2>/dev/null || true)
    [ -n "$name" ] && break
    sleep 0.1
  done
  [ -n "$name" ] || { echo "Ctrl-Space Enter opened no pane" >&2; "$BACKMUX_TEST_BIN" peek inhterm >&2; return 1; }
  pid=$("$BACKMUX_TEST_BIN" inspect "$name" | sed -n 's/.*"pid": \([0-9]*\).*/\1/p' | head -n1)
  [ -n "$pid" ] || return 1
  # tmpfile() removes its file at once, so an inherited one shows as deleted
  ! ls -l "/proc/$pid/fd" 2>/dev/null | grep -q '(deleted)' || { echo "the new shell holds a workspace file:" >&2; ls -l "/proc/$pid/fd" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end inhterm inh "$name" >/dev/null 2>&1 || true
}
