# tests/test_link_manager.sh - linked machines in the Record Manager
# (docs/linked-workspaces.md, section 8, rules 11 and 12; section 11,
# rules 5 and 6): the Remotes tab, backmux remote check and color, and the
# other machine's layouts. Sourced by test_backmux.sh after test_link.sh,
# whose helpers (link_setup, link_there, link_cleanup) it uses.

# The Remotes tab, and backmux remote check and color.
link_remotes_steps() {
  out_has '^blue$' "$BACKMUX_TEST_BIN" remote color there || return 1
  "$BACKMUX_TEST_BIN" remote color there red || return 1
  out_has '^red$' "$BACKMUX_TEST_BIN" remote color there || return 1
  if "$BACKMUX_TEST_BIN" remote color there mauve 2>/dev/null; then echo "a color that is not one was taken" >&2; return 1; fi
  out_has '^there: .*, installed$' "$BACKMUX_TEST_BIN" remote check there || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lrws -- "$BACKMUX_TEST_REAL_BIN" shell --name lrsh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lrws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lrws -k C-Space -k r || return 1
  wait_screen lrws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send lrws -k Tab -k Tab -k Tab -k Tab || return 1 # the fifth tab
  wait_screen lrws 'c Check' || return 1
  "$BACKMUX_TEST_BIN" peek lrws | grep -q 'there .*Remote' || { "$BACKMUX_TEST_BIN" peek lrws >&2; return 1; }
  # l links it, apart from the workspace
  "$BACKMUX_TEST_BIN" send lrws l || return 1
  for _ in $(seq 1 100); do "$BACKMUX_TEST_BIN" remote ls | grep -q 'linked' && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" remote ls | grep -q '^there .*, linked' || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  wait_screen lrws 'l Unlink' || return 1
  wait_screen lrws 'Linked there' || return 1
  # o: the next color
  "$BACKMUX_TEST_BIN" send lrws o || return 1
  wait_screen lrws 'there is green now.' || return 1
  out_has '^green$' "$BACKMUX_TEST_BIN" remote color there || return 1
  # n adds a machine, and d twice removes it
  "$BACKMUX_TEST_BIN" send lrws n --text 'box ssh box.example' -k Enter || return 1
  wait_screen lrws 'Added box.' || return 1
  out_has '^box  ' "$BACKMUX_TEST_BIN" remote ls || return 1
  "$BACKMUX_TEST_BIN" send lrws d || return 1
  wait_screen lrws 'Press d again to remove box' || return 1
  "$BACKMUX_TEST_BIN" send lrws d || return 1
  wait_screen lrws 'Removed box.' || return 1
  if "$BACKMUX_TEST_BIN" remote ls | grep -q '^box '; then echo "box was not removed" >&2; return 1; fi
  # Enter lists the machine's processes
  link_there -dt --name farsh -- sh -c 'exec cat' >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" " farsh " || return 1
  "$BACKMUX_TEST_BIN" send lrws -k Enter || return 1
  wait_screen lrws 'farsh@there' || return 1
  "$BACKMUX_TEST_BIN" peek lrws | grep -q '@there' || return 1
}

test_link_remotes() {
  link_setup || return 1
  local rc=0
  link_remotes_steps || rc=$?
  "$BACKMUX_TEST_BIN" kill lrws >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

# The other machine's layouts (section 8, rules 11 and 12): listed here
# as name@machine; a load takes that machine's running terminals and starts
# nothing; saved here, the panes are this machine's, with "from" lines.
link_layouts_steps() {
  local out lay="$TEST_ROOT/there/.config/backmux/layouts" mine="$HOME/.config/backmux/layouts/mine"
  link_there -dt --name farsh -- sh -c 'echo FAR-UP; exec cat' >/dev/null || return 1
  link_there -dt --name fartwo -- sh -c 'echo TWO-UP; exec cat' >/dev/null || return 1
  mkdir -p "$lay" && printf '# Backmux layout 4\nview 0 0\npane 1A farsh\npane 1B fartwo\npane 2A gone\n' >"$lay/farlay" || return 1
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" "y farlay pane 1B fartwo" || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lyws -- "$BACKMUX_TEST_REAL_BIN" shell --name lysh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lyws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lyws -k C-Space -k r || return 1
  wait_screen lyws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send lyws -k S-Tab -k S-Tab || return 1 # Layouts, past Remotes
  wait_screen lyws 'farlay@there' || return 1
  wait_screen lyws 'Enter Load here  n New layout' || return 1
  "$BACKMUX_TEST_BIN" send lyws s || return 1
  wait_screen lyws 'A layout of there: n saves the zone in view as a layout here.' || return 1
  "$BACKMUX_TEST_BIN" send lyws -k Enter || return 1
  wait_screen lyws '┤ farsh@there ├' || return 1
  wait_screen lyws '┤ fartwo@there ├' || return 1
  # backmux layout load NAME@MACHINE: the panes shown here are taken, and nothing starts
  out=$("$BACKMUX_TEST_BIN" layout load farlay@there 2>&1) && { echo "a load with a missing pane succeeded" >&2; return 1; }
  [[ "$out" == *'Loaded layout farlay@there into zone 1 with missing panes. Taken 2, attached 0, started 0, new 0, detached 0, failed 1. gone (not on that machine)'* ]] ||
    { echo "$out" >&2; return 1; }
  if link_there ps | grep -q ' gone '; then echo "the load started gone there" >&2; return 1; fi
  # saved here: this machine's own panes by name, each with where it came from
  "$BACKMUX_TEST_BIN" send lyws -k C-Space -k s || return 1
  wait_screen lyws 'Layout name' || return 1
  "$BACKMUX_TEST_BIN" send lyws --text mine -k Enter || return 1
  wait_screen lyws 'Saved zone 1 as layout mine.' || return 1
  grep -qx 'pane 1A farsh' "$mine" && grep -qx 'from 1A there farsh' "$mine" && grep -qx 'from 1B there fartwo' "$mine" ||
    { echo "the layout saved here is not this machine's with from lines" >&2; cat "$mine" >&2; return 1; }
  wait_screen lyws 'panes saved from farsh@there, fartwo@there' || return 1
  # a load of it takes nothing from there: new shells of those names here
  "$BACKMUX_TEST_BIN" send lyws -k Escape || return 1
  wait_gone lyws 'Record Manager' || return 1
  out=$("$BACKMUX_TEST_BIN" layout load mine 2>&1) || { echo "$out" >&2; return 1; }
  [[ "$out" == *'Taken 0, attached 0, started 0, new 2, detached 2, failed 0.'* ]] || { echo "$out" >&2; return 1; }
  wait_screen lyws '┤ farsh ├' || return 1
  [ "$(link_there inspect --format '{{.State.Status}}' farsh)" = running ] || { echo "farsh there did not keep running" >&2; return 1; }
}

test_link_layouts() {
  link_setup || return 1
  local rc=0
  link_layouts_steps || rc=$?
  "$BACKMUX_TEST_BIN" kill lyws >/dev/null 2>&1 || true
  link_there kill fartwo >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

register_link_manager_tests() {
  run_test "linked machines: the Record Manager lists the other machine's layouts; a load takes its running terminals and starts nothing; saved here, the panes are this machine's" test_link_layouts
  run_test "linked machines: the Remotes tab links a machine, sets its color, adds and removes a machine, and lists a machine's processes; remote check and color" test_link_remotes
}
