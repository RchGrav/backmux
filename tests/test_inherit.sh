# tests/test_inherit.sh - what a process started by Backmux inherits from
# the process that started it. Sourced by test_backmux.sh, which registers
# these with run_test; its helpers (start_term, out_has) are used here. Why a
# file of its own: the 500-line rule (AGENTS.md).

# backmux exec types one command into the shell (src/console/shell_exec.c)
# and puts nothing in the shell or its environment: a shell started by
# Backmux has no PROMPT_COMMAND, a program it starts sees no Backmux hook,
# and exec works in a shell that is not bash.
test_exec_leaves_no_hook() {
  env -u PROMPT_COMMAND "$BACKMUX_TEST_BIN" -dt --name hookless -- sh >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" send hookless 'echo READY' --enter || return 1
  "$BACKMUX_TEST_BIN" wait hookless --regex '^READY$' --timeout 5000 >/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" exec hookless /bin/sh -c 'echo "pc=${PROMPT_COMMAND:-none}"')" = "pc=none" ] ||
    { echo "exec in sh failed, or a prompt hook reached the program" >&2; "$BACKMUX_TEST_BIN" screenshot hookless >&2; return 1; }
  "$BACKMUX_TEST_BIN" send hookless 'abc' || return 1
  if "$BACKMUX_TEST_BIN" exec hookless /bin/true 2>"$TEST_ROOT/hookless.err"; then echo "exec typed over text on the shell's line" >&2; return 1; fi
  grep -q "command line holds text" "$TEST_ROOT/hookless.err" || { cat "$TEST_ROOT/hookless.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end hookless >/dev/null 2>&1 || true
}

# Input larger than a pipe holds reaches a program that writes as it reads
# (the helper writes its input as the pipe takes it). Keys a program in the
# foreground reads are its own: after it ends, the shell's line is empty.
test_exec_big_input_and_foreground_keys() {
  local n
  env -u PROMPT_COMMAND "$BACKMUX_TEST_BIN" -dt --name bigin -- sh >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" send bigin 'echo READY' --enter || return 1
  "$BACKMUX_TEST_BIN" wait bigin --regex '^READY$' --timeout 5000 >/dev/null || return 1
  n=$(head -c 120000 /dev/zero | tr '\0' a | timeout 20 "$BACKMUX_TEST_BIN" exec -i bigin cat | wc -c) || true
  [ "$n" = 120000 ] || { echo "exec -i cat returned $n bytes of 120000" >&2; "$BACKMUX_TEST_BIN" screenshot bigin >&2; return 1; }
  "$BACKMUX_TEST_BIN" send bigin 'cat' --enter || return 1
  for n in $(seq 1 50); do "$BACKMUX_TEST_BIN" exec bigin /bin/true 2>/dev/null || break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" send bigin 'typed to cat' --enter -k C-d || return 1
  "$BACKMUX_TEST_BIN" wait bigin --regex '^typed to cat' --timeout 5000 >/dev/null || return 1
  for n in $(seq 1 50); do "$BACKMUX_TEST_BIN" exec bigin /bin/true 2>"$TEST_ROOT/bigin.err" && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" exec bigin /bin/true 2>"$TEST_ROOT/bigin.err" ||
    { echo "keys read by cat left the shell's line marked as holding text" >&2; cat "$TEST_ROOT/bigin.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end bigin >/dev/null 2>&1 || true
}

# Ctrl-Space Enter runs backmux -dt from the terminal and reads the new
# terminal's ID from a temporary file. The new shell gets none of the
# terminal's temporary files. Before, it inherited them by descriptor
# number, and a write of the shell's could land in a later launch's output.
test_new_terminal_inherits_no_workspace_file() {
  [ -d /proc/self/fd ] || { skip "no /proc"; return; }
  local wpid name pid n
  "$BACKMUX_TEST_BIN" detach --name inh -- sh -c 'exec cat' >/dev/null || return 1
  start_term inhterm inh 100 24 || return 1
  wpid=$("$BACKMUX_TEST_BIN" inspect inhterm | sed -n 's/.*"pid": \([0-9]*\).*/\1/p' | head -n1)
  "$BACKMUX_TEST_BIN" send inhterm -k C-Space -k Enter || return 1
  for n in $(seq 1 50); do
    # the terminal writes its place file when its first pane is added
    name=$(awk '/^[0-9][0-9][A-D] / && $3 != "inh" {print $3}' "$HOME/.local/state/backmux/chat/mux.$wpid" 2>/dev/null || true)
    [ -n "$name" ] && break
    sleep 0.1
  done
  [ -n "$name" ] || { echo "Ctrl-Space Enter opened no pane" >&2; "$BACKMUX_TEST_BIN" screenshot inhterm >&2; return 1; }
  pid=$("$BACKMUX_TEST_BIN" inspect "$name" | sed -n 's/.*"pid": \([0-9]*\).*/\1/p' | head -n1)
  [ -n "$pid" ] || return 1
  # tmpfile() removes its file at once, so an inherited one shows as deleted
  ! ls -l "/proc/$pid/fd" 2>/dev/null | grep -q '(deleted)' || { echo "the new shell holds a terminal file:" >&2; ls -l "/proc/$pid/fd" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end inhterm inh "$name" >/dev/null 2>&1 || true
}

# Every process knows its own address; a process launched from inside another
# learns its parent's.
test_call_identity_environment() {
  # Launched from outside any managed process (the suite itself may run inside one).
  out=$(env -u BACKMUX_NAME -u BACKMUX_ID -u BACKMUX_PARENT "$BACKMUX_TEST_BIN" -dw --name selfaware -- /bin/sh -c 'echo "name=$BACKMUX_NAME id=$BACKMUX_ID parent=${BACKMUX_PARENT:-none}"') || return 1
  id=$(printf '%s\n' "$out" | sed -n '/^[0-9a-f]\{12\}$/p')
  "$BACKMUX_TEST_BIN" wait selfaware --timeout 5000 >/dev/null || return 1
  out_has "^name=selfaware id=$id parent=none\$" "$BACKMUX_TEST_BIN" logs selfaware || { "$BACKMUX_TEST_BIN" logs selfaware >&2; return 1; }
  BACKMUX_NAME=lead "$BACKMUX_TEST_BIN" -dw --name kid -- /bin/sh -c 'echo "parent=$BACKMUX_PARENT name=$BACKMUX_NAME"' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait kid --timeout 5000 >/dev/null || return 1
  out_has '^parent=lead name=kid$' "$BACKMUX_TEST_BIN" logs kid || { "$BACKMUX_TEST_BIN" logs kid >&2; return 1; }
  # From inside a process with an ID, the parent is that ID: a name can be
  # renamed or reused, the ID cannot.
  BACKMUX_ID="$id" BACKMUX_NAME=lead "$BACKMUX_TEST_BIN" -dw --name kid2 -- /bin/sh -c 'echo "parent=$BACKMUX_PARENT"' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait kid2 --timeout 5000 >/dev/null || return 1
  out_has "^parent=$id\$" "$BACKMUX_TEST_BIN" logs kid2 || { "$BACKMUX_TEST_BIN" logs kid2 >&2; return 1; }
}
