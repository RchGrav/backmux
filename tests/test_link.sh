# tests/test_link.sh - linked machines (backmux remote link;
# docs/linked-workspaces.md, section 8). The other machine is this one with
# a HOME of its own, reached with env ... sh -c in place of ssh; its backmux
# is the test's, found on its PATH. Sourced by test_backmux.sh, which calls
# register_link_tests; wait_screen comes from test_remote.sh.

# backmux on the other machine, as the test's user.
link_there() { BACKMUX_ACTOR_HOME="$TEST_ROOT/there" "$BACKMUX_TEST_BIN" "$@"; }

link_store_here() { echo "$HOME/.local/state/backmux/links"; }
link_store_there() { echo "$TEST_ROOT/there/.local/state/backmux/links"; }

# Waits until FILE holds TEXT.
link_wait_file() {
  local i
  for i in $(seq 1 100); do
    grep -qF -- "$2" "$1" 2>/dev/null && return 0
    sleep 0.1
  done
  echo "$1 never held $2:" >&2
  cat "$1" >&2 2>/dev/null || echo "(no file)" >&2
  return 1
}

link_setup() {
  local there="$TEST_ROOT/there"
  mkdir -p "$there/bin" && chmod 700 "$there" && ln -s "$BACKMUX_TEST_REAL_BIN" "$there/bin/backmux" || return 1
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then chown -R "$TEST_UID:$TEST_GID" "$there" || return 1; fi
  "$BACKMUX_TEST_BIN" remote add there -- env HOME="$there" BACKMUX_TEST_INVOKING_HOME="$there" \
    PATH="$there/bin:/usr/bin:/bin" sh -c >/dev/null
}

# The link and the processes there end with the test: the harness ends
# only the processes of the store here.
link_cleanup() {
  "$BACKMUX_TEST_BIN" remote unlink there >/dev/null 2>&1 || true
  link_there kill farsh >/dev/null 2>&1 || true
  link_there kill tws >/dev/null 2>&1 || true
  link_there kill tmgr >/dev/null 2>&1 || true
}

link_attach_steps() {
  local out id held
  link_there -dt --name farsh -- sh -c 'echo FAR-UP; exec cat' >/dev/null || return 1
  id=$(link_there inspect --format '{{.Id}}' farsh) || return 1
  # a machine where backmux is not installed cannot be linked
  "$BACKMUX_TEST_BIN" remote add bare -- env PATH=/usr/bin:/bin HOME=/nonexistent sh -c >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" remote link bare 2>"$TEST_ROOT/err"; then echo "a machine without backmux was linked" >&2; return 1; fi
  grep -q 'a link needs backmux on both machines' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" remote link there) || { echo "link: $out" >&2; return 1; }
  [ "$out" = "Linked there: its processes are listed in the Record Manager." ] || { echo "link: $out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" remote ls | grep -q '^there  *Linux .*installed, linked ' || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  link_wait_file "$(link_store_here)/there.list" "p $id tty 0 farsh " || return 1
  # only the machine that links lists the other's: the other has no command that reaches this one
  if ls "$(link_store_there)"/*.list 2>/dev/null; then echo "the other machine keeps a list of this one" >&2; return 1; fi
  # a workspace here lists it in the Record Manager and attaches it
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lkws -- "$BACKMUX_TEST_REAL_BIN" shell --name lksh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lkws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lkws -k C-Space -k '|' || return 1 # a second pane, so the workspace stays once farsh leaves
  wait_screen lkws '2 sh' 2>/dev/null || true
  "$BACKMUX_TEST_BIN" send lkws -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait lkws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lkws --text /farsh -k Enter || return 1
  wait_screen lkws 'On there: sh -c' || return 1
  "$BACKMUX_TEST_BIN" peek lkws | grep -Eq 'farsh@there .* there  ' || { echo "the State column does not say there" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lkws -k Enter || return 1
  wait_screen lkws 'FAR-UP' || return 1
  wait_screen lkws '┤ farsh@there ├' || return 1
  "$BACKMUX_TEST_BIN" send lkws --text LINK-TYPED -k Enter || return 1
  wait_screen lkws 'LINK-TYPED' || return 1
  # there, the console shows the same, and says which machine holds it
  [ -f "$(link_store_there)/$id.held" ] || { echo "the other machine does not mark farsh as held" >&2; return 1; }
  link_there detach --size 140 30 --name tmgr -- "$BACKMUX_TEST_REAL_BIN" manager >/dev/null || return 1
  link_there wait tmgr --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  link_there send tmgr --text /farsh -k Enter || return 1
  link_there wait tmgr --match 'attached on ' --timeout 5000 >/dev/null || { echo "the other machine does not say who holds farsh" >&2; link_there peek tmgr >&2; return 1; }
  link_there kill tmgr >/dev/null 2>&1 || true
  # a layout here does not save another machine's process
  "$BACKMUX_TEST_BIN" send lkws -k C-Space -k S || return 1
  "$BACKMUX_TEST_BIN" wait lkws --match 'Layout name' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lkws --text lklay -k Enter || return 1
  link_wait_file "$HOME/.config/backmux/layouts/lklay" 'pane ' || return 1
  if grep -q farsh "$HOME/.config/backmux/layouts/lklay"; then echo "the layout saved farsh" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send lkws -k Escape || return 1
  # attached there again: it moves back, and its pane here leaves
  link_there detach --size 100 20 --name tws -- "$BACKMUX_TEST_REAL_BIN" attach farsh >/dev/null || return 1
  wait_screen lkws 'farsh: the connection to there ended' || return 1
  for _ in $(seq 1 50); do [ ! -e "$(link_store_there)/$id.held" ] && break; sleep 0.1; done
  [ ! -e "$(link_store_there)/$id.held" ] || { echo "farsh is still marked as held from here" >&2; return 1; }
  link_there send farsh --text BACK-THERE -k Enter || return 1
  for _ in $(seq 1 50); do link_there peek tws 2>/dev/null | grep -q BACK-THERE && break; sleep 0.1; done
  link_there peek tws | grep -q BACK-THERE || { echo "farsh is not attached there again" >&2; link_there peek tws >&2; return 1; }
  # unlinked: the link ends, and its list goes
  out=$("$BACKMUX_TEST_BIN" remote unlink there) || return 1
  [ "$out" = "Unlinked there." ] || { echo "unlink: $out" >&2; return 1; }
  if ls "$(link_store_here)"/*.list 2>/dev/null; then echo "the list was kept after unlink" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" remote ls | grep -q '^there  *Linux .*installed  ' || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill lkws >/dev/null 2>&1 || true
}

test_link_attach() {
  link_setup || return 1
  link_attach_steps
  local rc=$?
  link_cleanup
  return $rc
}

link_names_steps() {
  link_there -dt --name farsh -- sh -c 'echo FAR-UP; exec cat' >/dev/null || return 1
  link_there -d --name farjob -- sh -c 'echo done' >/dev/null || return 1
  link_there save farsh >/dev/null || return 1
  # NAME@MACHINE as a command's target: the command runs on that machine
  "$BACKMUX_TEST_BIN" send farsh@there --text VIA-TARGET -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait farsh@there --match VIA-TARGET --timeout 5000 >/dev/null || { echo "wait farsh@there" >&2; return 1; }
  "$BACKMUX_TEST_BIN" peek farsh@there | grep -q '^FAR-UP' || { echo "peek farsh@there" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.Name}}' farsh@there)" = farsh ] || { echo "inspect farsh@there" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek nosuch@there 2>"$TEST_ROOT/err"; then echo "peek nosuch@there succeeded" >&2; return 1; fi
  grep -q "no process matches 'nosuch'" "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" " ended 0 farjob " || return 1
  link_wait_file "$(link_store_here)/there.list" " tty 1 farsh " || return 1
  # the Record Manager: name@machine; the other machine's ended and saved processes in their tabs
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lnws -- "$BACKMUX_TEST_REAL_BIN" shell --name lnsh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lnws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lnws -k C-Space -k r || return 1
  wait_screen lnws 'farsh@there' || return 1
  "$BACKMUX_TEST_BIN" send lnws --text /@there -k Enter -k Tab || return 1 # the filter matches @machine
  wait_screen lnws 'farjob@there' || return 1
  "$BACKMUX_TEST_BIN" send lnws -k Down -k Up || return 1
  "$BACKMUX_TEST_BIN" peek lnws | grep -q 'Ended 1' || { echo "the filter on @there did not count one ended process" >&2; "$BACKMUX_TEST_BIN" peek lnws >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lnws -k Enter || return 1
  wait_screen lnws 'It ended on there: launch it there.' || return 1
  "$BACKMUX_TEST_BIN" send lnws -k Tab || return 1
  wait_screen lnws 'Saved 1' || return 1
  "$BACKMUX_TEST_BIN" peek lnws | grep -q 'farsh@there' || { echo "the Saved tab does not show farsh@there" >&2; return 1; }
  # attached: the name bar says name@machine, and the pane's rename runs there
  "$BACKMUX_TEST_BIN" send lnws -k Tab -k Tab -k Enter || return 1
  wait_screen lnws 'VIA-TARGET' || return 1
  "$BACKMUX_TEST_BIN" peek lnws | head -1 | grep -q '┤ farsh@there ├' || { echo "the name bar does not say farsh@there" >&2; "$BACKMUX_TEST_BIN" peek lnws >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lnws -k C-Space -k n --text farther -k Enter || return 1
  for _ in $(seq 1 50); do link_there inspect --format '{{.Name}}' farther >/dev/null 2>&1 && break; sleep 0.1; done
  [ "$(link_there inspect --format '{{.Name}}' farther 2>/dev/null)" = farther ] || { echo "the rename did not reach the other machine" >&2; return 1; }
  wait_screen lnws 'farther@there' || return 1
  "$BACKMUX_TEST_BIN" kill lnws >/dev/null 2>&1 || true
}

test_link_names() {
  link_setup || return 1
  link_names_steps
  local rc=$?
  link_cleanup
  link_there kill farther >/dev/null 2>&1 || true
  return $rc
}

register_link_tests() {
  run_test "linked machines: NAME@MACHINE runs a command there; the Record Manager shows name@machine and the other machine's ended and saved processes; a rename on the name bar runs there" test_link_names
  run_test "linked machines: a running terminal of the other machine is listed in the Record Manager and attached from it; attached there again, it moves back; unlink ends the link" test_link_attach
}
