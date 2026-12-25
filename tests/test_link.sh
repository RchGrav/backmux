# tests/test_link.sh - linked machines (backmux remote link;
# docs/linked-workspaces.md, section 8). The other machine is this one with
# a HOME of its own, reached with env ... sh -c in place of ssh; its backmux
# is the test's, found on its PATH. Sourced by test_backmux.sh, which calls
# register_link_tests; wait_screen comes from test_remote.sh.

# backmux on the other machine, as the test's user.
link_there() { BACKMUX_ACTOR_HOME="$TEST_ROOT/there" "$BACKMUX_TEST_BIN" "$@"; }

link_store_here() { echo "$HOME/.local/state/backmux/links"; }
link_store_there() { echo "$TEST_ROOT/there/.local/state/backmux/links"; }

link_wait_path() {
  python3 "$(dirname "${BASH_SOURCE[0]}")/wait_file.py" "$@"
}

link_wait_file() {
  link_wait_path "$1" --contains="$2"
}

link_test_bar() {
  # These tests wait for the optional Records button before sending keys.
  local layout='L:counters,chat,info,windows,zones;R:records,move,lock,slide,equal,help,stats,clock'
  "$BACKMUX_TEST_BIN" config set bar-layout "$layout" >/dev/null || return 1
  link_there config set bar-layout "$layout" >/dev/null
}

link_setup() {
  local there="$TEST_ROOT/there"
  mkdir -p "$there/bin" && chmod 700 "$there" && ln -s "$BACKMUX_TEST_REAL_BIN" "$there/bin/backmux" || return 1
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then chown -R "$TEST_UID:$TEST_GID" "$there" || return 1; fi
  link_test_bar || return 1
  "$BACKMUX_TEST_BIN" remote add there -- env HOME="$there" BACKMUX_TEST_INVOKING_HOME="$there" \
    PATH="$there/bin:/usr/bin:/bin" sh -c >/dev/null
}

# The link and the processes there end with the test: the harness ends
# only the processes of the store here. Every process there, by ID: a
# terminal's own shell (backmux shell --name tsh) is a process of its own
# and runs on when its terminal ends.
link_cleanup() {
  local id
  link_there remote unlink here >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" remote unlink there >/dev/null 2>&1 || true
  for id in $(link_there ps -q 2>/dev/null); do link_there kill "$id" >/dev/null 2>&1 || true; done
}

link_attach_steps() {
  local out id held
  # Run farsh in /tmp so the Record Manager's "in <cwd>" detail line leaves room for "attached on <machine>".
  (cd /tmp && link_there -dt --name farsh -- sh -c 'echo FAR-UP; exec cat') >/dev/null || return 1
  id=$(link_there inspect --format '{{.Id}}' farsh) || return 1
  link_there wait farsh --match FAR-UP --timeout 5000 >/dev/null || return 1
  # a machine where backmux is not installed cannot be linked
  "$BACKMUX_TEST_BIN" remote add bare -- env PATH=/usr/bin:/bin HOME=/nonexistent sh -c >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" remote link bare 2>"$TEST_ROOT/err"; then echo "a machine without backmux was linked" >&2; return 1; fi
  grep -q 'a link needs backmux on both machines' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" remote link there) || { echo "link: $out" >&2; return 1; }
  [ "$out" = "Linked there: its processes are listed in the Record Manager." ] || { echo "link: $out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" remote ls | grep -q '^there  *Linux .*installed, linked ' || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  link_wait_file "$(link_store_here)/there.list" "p $id tty 0 farsh " || return 1
  # the link runs both ways: the other machine lists this one's processes too
  link_wait_path "$(link_store_there)/*.list" || { echo "the other machine keeps no list of this one" >&2; return 1; }
  # a terminal here lists it in the Record Manager and attaches it
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lkws -- "$BACKMUX_TEST_REAL_BIN" shell --name lksh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lkws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lkws -k C-Space -k Enter || return 1 # a second pane, so the terminal stays once farsh leaves
  wait_screen lkws '2 sh' 2>/dev/null || true
  "$BACKMUX_TEST_BIN" send lkws -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait lkws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lkws --text /farsh -k Enter || return 1
  wait_screen lkws 'farsh@there' || return 1
  wait_screen lkws 'sh -c' || return 1
  local bytes
  bytes=$(python3 - "$TEST_ROOT/there/.local/state/backmux" "$id" <<'PYBYTES'
import pathlib, sys
root, ident = pathlib.Path(sys.argv[1]), sys.argv[2]
parts = [root / (ident + ext) for ext in ('.runs', '.th6', '.th6.tail', '.th6.closing')]
parts.extend((root / (ident + ".pinot")).glob("*/*_*"))
stats = [p.stat() for p in parts if p.is_file()]
print(sum({(s.st_dev, s.st_ino): s.st_blocks * 512 for s in stats}.values()))
PYBYTES
  ) || return 1
  [ "$bytes" -gt 0 ] && wait_screen lkws "Rec $bytes B" || { "$BACKMUX_TEST_BIN" screenshot lkws >&2; return 1; }
  "$BACKMUX_TEST_BIN" screenshot lkws | awk '/farsh@there .* Running / && gsub(/there/, "&") == 1 {ok=1} END {exit !ok}' || { echo "expected one machine name and Running in State" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lkws -k Enter || return 1
  wait_screen lkws 'FAR-UP' || return 1
  wait_screen lkws '┥ farsh@there ┝' || return 1
  "$BACKMUX_TEST_BIN" send lkws --text LINK-TYPED -k Enter || return 1
  wait_screen lkws 'LINK-TYPED' || return 1
  # there, the console shows the same, and says which machine holds it
  [ -f "$(link_store_there)/$id.held" ] || { echo "the other machine does not mark farsh as held" >&2; return 1; }
  link_there detach --size 140 30 --name tmgr -- "$BACKMUX_TEST_REAL_BIN" manager >/dev/null || return 1
  link_there wait tmgr --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  link_there send tmgr --text /farsh -k Enter || return 1
  link_there wait tmgr --match 'attached on ' --timeout 5000 >/dev/null || { echo "the other machine does not say who holds farsh" >&2; link_there screenshot tmgr >&2; return 1; }
  link_there kill tmgr >/dev/null 2>&1 || true
  # a layout here saves another machine's process as this machine's pane
  # of its name, with where it came from (section 8, rule 12)
  "$BACKMUX_TEST_BIN" send lkws -k C-Space -k S || return 1
  "$BACKMUX_TEST_BIN" wait lkws --match 'Layout name' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lkws --text lklay -k Enter || return 1
  link_wait_file "$HOME/.config/backmux/layouts/lklay" 'pane ' || return 1
  grep -Eq '^pane [1-9][A-D] farsh$' "$HOME/.config/backmux/layouts/lklay" &&
    grep -Eq '^from [1-9][A-D] there farsh$' "$HOME/.config/backmux/layouts/lklay" ||
    { echo "the layout did not save farsh as this machine's pane from there" >&2; cat "$HOME/.config/backmux/layouts/lklay" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lkws -k Escape || return 1
  # attached there again: it moves back, and its pane here leaves
  link_there detach --size 100 20 --name tws -- "$BACKMUX_TEST_REAL_BIN" attach farsh >/dev/null || return 1
  wait_screen lkws 'farsh: the connection to there ended' || return 1
  link_wait_path "$(link_store_there)/$id.held" --absent || return 1
  [ ! -e "$(link_store_there)/$id.held" ] || { echo "farsh is still marked as held from here" >&2; return 1; }
  link_there send farsh --text BACK-THERE -k Enter || return 1
  link_there wait tws --match BACK-THERE --timeout 5000 >/dev/null || return 1
  link_there screenshot tws | grep -q BACK-THERE || { echo "farsh is not attached there again" >&2; link_there screenshot tws >&2; return 1; }
  # unlinked: the link ends, and its list goes
  out=$("$BACKMUX_TEST_BIN" remote unlink there) || return 1
  [ "$out" = "Unlinked there." ] || { echo "unlink: $out" >&2; return 1; }
  if ls "$(link_store_here)"/*.list 2>/dev/null; then echo "the list was kept after unlink" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" remote ls | grep -q '^there  *Linux .*installed  ' || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill lkws >/dev/null 2>&1 || true
}

test_link_attach() {
  link_setup || return 1
  local rc=0
  link_attach_steps || rc=$?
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
  "$BACKMUX_TEST_BIN" screenshot farsh@there | grep -q '^FAR-UP' || { echo "screenshot farsh@there" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.Name}}' farsh@there)" = farsh ] || { echo "inspect farsh@there" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot nosuch@there 2>"$TEST_ROOT/err"; then echo "screenshot nosuch@there succeeded" >&2; return 1; fi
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
  "$BACKMUX_TEST_BIN" screenshot lnws | grep -q 'Ended 1' || { echo "the filter on @there did not count one ended process" >&2; "$BACKMUX_TEST_BIN" screenshot lnws >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lnws -k Enter || return 1
  wait_screen lnws 'It ended on there: launch it there.' || return 1
  "$BACKMUX_TEST_BIN" send lnws -k Tab || return 1
  wait_screen lnws 'Saved 1' || return 1
  "$BACKMUX_TEST_BIN" screenshot lnws | grep -q 'farsh@there' || { echo "the Saved tab does not show farsh@there" >&2; return 1; }
  # attached: the name bar says name@machine, and the pane's rename runs there
  "$BACKMUX_TEST_BIN" send lnws -k Tab -k Tab -k Tab -k Enter || return 1 # past Layouts and Remotes to Running
  wait_screen lnws 'VIA-TARGET' || return 1
  "$BACKMUX_TEST_BIN" screenshot lnws | head -1 | grep -q '┥ farsh@there ┝' || { echo "the name bar does not say farsh@there" >&2; "$BACKMUX_TEST_BIN" screenshot lnws >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lnws -k C-Space -k n --text farther -k Enter || return 1
  link_wait_file "$(link_store_here)/there.list" ' farther ' || return 1
  [ "$(link_there inspect --format '{{.Name}}' farther 2>/dev/null)" = farther ] || { echo "the rename did not reach the other machine" >&2; return 1; }
  wait_screen lnws 'farther@there' || return 1
  "$BACKMUX_TEST_BIN" kill lnws >/dev/null 2>&1 || true
}

test_link_names() {
  link_setup || return 1
  local rc=0
  link_names_steps || rc=$?
  link_cleanup
  link_there kill farther >/dev/null 2>&1 || true
  return $rc
}

link_both_ways_steps() {
  local nid list host here="$TEST_ROOT/herebin"
  "$BACKMUX_TEST_BIN" -dt --name nearsh -- sh -c 'echo NEAR-UP; exec cat' >/dev/null || return 1
  nid=$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' nearsh) || return 1
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  # the machine that was linked lists this one's processes, under this machine's host name
  list=$(link_wait_path "$(link_store_there)/*.list" --contains "p $nid tty " --print-path) || return 1
  [ -n "$list" ] || { echo "the other machine keeps no list of this one" >&2; return 1; }
  link_wait_file "$list" "p $nid tty 0 nearsh " || return 1
  host=$(basename "$list" .list)
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_reverse_logs.py" "$host" || return 1
  # a terminal there attaches a terminal process of this machine: the stream comes back over the link
  link_there detach --size 120 30 --name tws -- "$BACKMUX_TEST_REAL_BIN" shell --name tsh /bin/sh >/dev/null || return 1
  link_there wait tws --match 'Records' --timeout 5000 >/dev/null || return 1
  link_there send tws -k C-Space -k r || return 1
  link_there wait tws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  link_there send tws --text /nearsh -k Enter || return 1
  link_there wait tws --match "nearsh@$host" --timeout 5000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  link_there send tws -k Enter || return 1
  link_there wait tws --match "┥ nearsh@$host ┝" --timeout 10000 >/dev/null || { echo "nearsh was not attached there" >&2; link_there screenshot tws >&2; return 1; }
  link_there wait tws --match 'NEAR-UP' --timeout 10000 >/dev/null || { echo "nearsh was not attached there" >&2; link_there screenshot tws >&2; return 1; }
  link_there send tws --text BACK-TYPED -k Enter || return 1
  link_there wait tws --match 'BACK-TYPED' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" screenshot nearsh | grep -q BACK-TYPED || { echo "the typing did not reach nearsh" >&2; return 1; }
  # this machine marks it as held by the machine's name here
  link_wait_file "$(link_store_here)/$nid.held" "there " || return 1
  # there, a target nearsh@HOST runs the command here, over the link
  link_there screenshot "nearsh@$host" | grep -q BACK-TYPED || { echo "screenshot nearsh@$host did not run here" >&2; return 1; }
  if link_there screenshot "nosuch@$host" 2>"$TEST_ROOT/err"; then echo "screenshot nosuch@$host succeeded" >&2; return 1; fi
  grep -q "no process matches 'nosuch'" "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  if link_there attach "nearsh@$host" </dev/null 2>"$TEST_ROOT/err"; then echo "attach ran over the link" >&2; return 1; fi
  grep -q 'attach needs a terminal' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  # linked from both machines, each process is listed once, under the remote machine's name
  mkdir -p "$here" && ln -sf "$BACKMUX_TEST_REAL_BIN" "$here/backmux" || return 1
  link_there remote add here -- env HOME="$HOME" BACKMUX_TEST_INVOKING_HOME="$HOME" PATH="$here:/usr/bin:/bin" sh -c >/dev/null || return 1
  link_there remote link here >/dev/null || return 1
  link_wait_file "$(link_store_there)/here.list" "p $nid tty 0 nearsh " || return 1
  link_there send tws -k C-Space -k r || return 1
  link_there wait tws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  link_there send tws --text /nearsh -k Enter || return 1
  link_there wait tws --match 'nearsh@here' --timeout 5000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  [ "$(link_there screenshot tws | grep -c 'nearsh@')" -eq 2 ] || { echo "nearsh is not listed once (its row and the name bar)" >&2; link_there screenshot tws >&2; return 1; }
  link_there send tws -k Escape || return 1
  # the pane's rename on the name bar runs here
  link_there send tws -k C-Space -k n --text nearer -k Enter || return 1
  link_wait_file "$(link_store_there)/here.list" ' nearer ' || return 1
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.Name}}' "$nid")" = nearer ] || { echo "the rename did not reach this machine" >&2; link_there screenshot tws >&2; return 1; }
  link_there kill tws >/dev/null 2>&1 || true
}

test_link_both_ways() {
  unix_sockets_only || return $?
  link_setup || return 1
  local rc=0
  link_both_ways_steps || rc=$?
  link_cleanup
  return $rc
}

# The other machine reached through two cat processes, which link_drop
# kills to drop a connection while both ends run on; while
# $TEST_ROOT/down exists, the machine cannot be reached.
link_setup_droppable() {
  local there="$TEST_ROOT/there" adir
  adir=$(actor_dir) || return 1
  mkdir -p "$there/bin" && chmod 700 "$there" && ln -s "$BACKMUX_TEST_REAL_BIN" "$there/bin/backmux" || return 1
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then chown -R "$TEST_UID:$TEST_GID" "$there" || return 1; fi
  link_test_bar || return 1
  cat >"$TEST_ROOT/dropsh" <<EOF || return 1
#!/bin/sh
[ -e "$TEST_ROOT/down" ] && { echo "ssh: connect to host there: Network is unreachable" >&2; exit 255; }
case "\$1" in *'serve --accept'*) [ -p "$TEST_ROOT/gate" ] && read -r _ <"$TEST_ROOT/gate" ;; esac
echo "\$\$ \$1" >>"$adir/conns"
# only the cats hold the connection: killed, both ends see it end
exec 3<&0 4>&1 </dev/null >/dev/null
cat <&3 3<&- 4>&- | env HOME="$there" BACKMUX_TEST_INVOKING_HOME="$there" PATH="$there/bin:/usr/bin:/bin" sh -c "\$1" 3<&- 4>&- | cat >&4 3<&- 4>&- &
exec 3<&- 4>&-
wait
EOF
  chmod 755 "$TEST_ROOT/dropsh" && "$BACKMUX_TEST_BIN" remote add there -- "$TEST_ROOT/dropsh" >/dev/null
}

# Drops the connections whose command holds TEXT.
link_drop() {
  local pid rest
  while read -r pid rest; do
    case "$rest" in *"$1"*) pkill -P "$pid" -x cat 2>/dev/null || true ;; esac
  done <"$(actor_dir)/conns"
}

link_grace_steps() {
  local fid
  link_there -dt --name farsh -- sh -c 'echo FAR-UP; exec cat' >/dev/null || return 1
  fid=$(link_there inspect --format '{{.Id}}' farsh) || return 1
  # there, a terminal shows farsh beside its shell
  link_there detach --size 120 30 --name tws -- "$BACKMUX_TEST_REAL_BIN" shell --name tsh /bin/sh >/dev/null || return 1
  link_there wait tws --match 'Records' --timeout 5000 >/dev/null || return 1
  link_there send tws -k C-Space -k Enter -k C-Space -k r || return 1
  link_there wait tws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  link_there send tws --text /farsh -k Enter -k Enter || return 1
  link_there wait tws --match '┥ farsh ┝' --timeout 5000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  # here, a terminal attaches it, and it leaves there
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" "p $fid tty 0 farsh " || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lgws -- "$BACKMUX_TEST_REAL_BIN" shell --name lgsh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lgws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lgws -k C-Space -k Enter -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait lgws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lgws --text /farsh -k Enter -k Enter || return 1
  wait_screen lgws '┥ farsh@there ┝' || return 1
  wait_screen lgws 'FAR-UP' || return 1
  link_there wait tws --match '┥ tsh ┝' --timeout 5000 >/dev/null || return 1
  if link_there screenshot tws | grep -q '[┥┤] farsh [┝├]'; then echo "farsh did not leave the terminal there" >&2; return 1; fi
  [ -f "$(link_store_there)/$fid.place" ] || { echo "the place farsh left was not kept" >&2; return 1; }
  # the connection drops, and the machine cannot be reached for a while:
  # the pane stays and says so; there, farsh waits for it
  touch "$TEST_ROOT/down"
  link_drop 'serve --console'
  wait_screen lgws 'RECONNECTING' || return 1
  link_wait_file "$(link_store_there)/$fid.held" ' waiting' || return 1
  # reachable again within the grace period: the same pane goes on
  rm -f "$TEST_ROOT/down"
  link_wait_path "$(link_store_here)/$fid.state" --absent || return 1
  [ ! -e "$(link_store_here)/$fid.state" ] || { echo "the pane did not connect again" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lgws --text AFTER-DROP -k Enter || return 1
  wait_screen lgws 'AFTER-DROP' || return 1
  if grep -q ' waiting' "$(link_store_there)/$fid.held"; then echo "farsh still waits there" >&2; return 1; fi
  # unreachable past the grace period: the pane closes here, and farsh
  # returns to its place there
  touch "$TEST_ROOT/down"
  link_drop 'serve --console'
  wait_screen lgws 'farsh: the connection to there ended' || return 1
  rm -f "$TEST_ROOT/down"
  # the return goes over the bus, which FIFO consoles do not have
  [ "${BACKMUX_CONSOLE_TRANSPORT:-}" != fifo ] || return 0
  link_there wait tws --regex '[┥┤] farsh [┝├]' --timeout 10000 >/dev/null || return 1
  link_there screenshot tws | grep -q '[┥┤] farsh [┝├]' || { echo "farsh did not return to its place there" >&2; link_there screenshot tws >&2; return 1; }
  link_there send farsh --text BACK-HOME -k Enter || return 1
  link_there wait tws --match 'BACK-HOME' --timeout 5000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  # the other way: a terminal there holds a terminal process of this machine, and
  # its stream, which comes back over the link, drops and comes back
  local nid list=""
  "$BACKMUX_TEST_BIN" -dt --name nearsh -- sh -c 'printf "NEAR-%s\n" UP; exec cat' >/dev/null || return 1
  nid=$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' nearsh) || return 1
  list=$(link_wait_path "$(link_store_there)/*.list" --contains "p $nid tty " --print-path) || return 1
  [ -n "$list" ] || { echo "the other machine does not list nearsh" >&2; return 1; }
  link_there send tws -k C-Space -k r || return 1
  link_there wait tws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  link_there send tws --text /nearsh -k Enter -k Enter || return 1
  link_there wait tws --match '┥ nearsh@' --timeout 10000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  link_there wait tws --match 'NEAR-UP' --timeout 10000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  link_wait_file "$(link_store_here)/$nid.held" "there " || return 1
  local old_pid new_pid
  old_pid=$(awk '{print $3}' "$(link_store_here)/$nid.held")
  mkfifo -m 644 "$TEST_ROOT/gate" || return 1
  exec 8<>"$TEST_ROOT/gate"
  link_drop 'serve --accept'
  if ! link_wait_file "$(link_store_here)/$nid.held" ' waiting'; then
    rm -f "$TEST_ROOT/gate"; printf '\n' >&8; exec 8>&-; return 1
  fi
  rm -f "$TEST_ROOT/gate"; printf '\n' >&8; exec 8>&-
  # Silent resume: with zero typing into tws, the resumed stream takes over and delivers new output.
  link_wait_path "$(link_store_here)/$nid.held" --without " waiting" || return 1
  if grep -q ' waiting' "$(link_store_here)/$nid.held" 2>/dev/null; then echo "nearsh's stream did not come back" >&2; return 1; fi
  new_pid=$(awk '{print $3}' "$(link_store_here)/$nid.held")
  [ -n "$new_pid" ] && [ "$new_pid" != "$old_pid" ] || { echo "silent resume did not take over ($old_pid -> $new_pid)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send nearsh --text SILENT-OUT -k Enter || return 1
  link_there wait tws --match 'SILENT-OUT' --timeout 5000 >/dev/null || { echo "silent resume did not deliver output" >&2; link_there screenshot tws >&2; return 1; }
  link_there send tws --text NEAR-AFTER -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait nearsh --match NEAR-AFTER --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" screenshot nearsh | grep -q NEAR-AFTER || { echo "the typing did not reach nearsh after the drop" >&2; link_there screenshot tws >&2; return 1; }
}

test_link_grace() {
  unix_sockets_only || return $?
  export BACKMUX_TEST_LINK_GRACE_MS=6000
  link_setup_droppable || return 1
  local rc=0
  link_grace_steps || rc=$?
  "$BACKMUX_TEST_BIN" kill lgws >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

link_msg_steps() {
  local fid nid list="" host out addr
  link_there -dt --name farsh -- sh -c 'exec cat' >/dev/null || return 1
  link_there resize farsh 200 24 >/dev/null || return 1
  fid=$(link_there inspect --format '{{.Id}}' farsh) || return 1
  "$BACKMUX_TEST_BIN" -dt --name nearsh -- sh -c 'exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" resize nearsh 200 24 >/dev/null || return 1
  nid=$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' nearsh) || return 1
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" "p $fid tty 0 farsh " || return 1
  list=$(link_wait_path "$(link_store_there)/*.list" --contains "p $nid tty " --print-path) || return 1
  [ -n "$list" ] || { echo "the other machine keeps no list of this one" >&2; return 1; }
  host=$(basename "$list" .list)
  # a message there names its sender as name@machine, the address a reply uses
  out=$(BACKMUX_ID=$nid "$BACKMUX_TEST_BIN" msg farsh@there HELLO-FAR) || return 1
  [ -n "$out" ] || { echo "no delivery ID" >&2; return 1; }
  link_there wait farsh --match HELLO-FAR --timeout 5000 >/dev/null || { link_there screenshot farsh >&2; return 1; }
  link_there screenshot farsh | tr -d '\n' | grep -qF "[msg from nearsh@$host to farsh; reply: backmux msg --as farsh nearsh@$host \"...\"] HELLO-FAR" ||
    { link_there screenshot farsh >&2; return 1; }
  # the reply, over the link, names the other machine as this machine calls it
  BACKMUX_ID=$fid link_there msg "nearsh@$host" REPLY-NEAR >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait nearsh --match REPLY-NEAR --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot nearsh >&2; return 1; }
  "$BACKMUX_TEST_BIN" screenshot nearsh | tr -d '\n' | grep -qF '[msg from farsh@there to nearsh; reply: backmux msg --as nearsh farsh@there "..."] REPLY-NEAR' ||
    { "$BACKMUX_TEST_BIN" screenshot nearsh >&2; return 1; }
  # from outside any process, --wait-reply waits here for the answer from there
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg farsh@there ASK-FAR --wait-reply --timeout 10000 >"$TEST_ROOT/ask.out" 2>"$TEST_ROOT/ask.err" &
  local asker=$!
  link_there wait farsh --match 'ASK-FAR' --timeout 5000 >/dev/null || { link_there screenshot farsh >&2; return 1; }
  addr=$(link_there screenshot farsh | tr -d '\n' | grep -o 'reply: backmux msg --as [^ ]* [^ ]* "..."] ASK-FAR' | head -1 | awk '{print $6}')
  case "$addr" in *@"$host") ;; *) echo "no reply address in: $(link_there screenshot farsh)" >&2; return 1 ;; esac
  BACKMUX_ID=$fid link_there msg "$addr" ANSWER-NEAR >/dev/null || return 1
  wait "$asker" || { cat "$TEST_ROOT/ask.err" >&2; return 1; }
  grep -q 'farsh@there.*ANSWER-NEAR' "$TEST_ROOT/ask.out" || { cat "$TEST_ROOT/ask.out" "$TEST_ROOT/ask.err" >&2; return 1; }
  # while the machine cannot be reached, messages are held here, and sent
  # in order when the link is up again
  touch "$TEST_ROOT/down"
  link_drop 'serve --link'
  BACKMUX_ID=$nid "$BACKMUX_TEST_BIN" msg farsh@there HELD-ONE 2>"$TEST_ROOT/held.err" >/dev/null || { cat "$TEST_ROOT/held.err" >&2; return 1; }
  grep -q 'the message to farsh@there is held, and sent when the link is up again' "$TEST_ROOT/held.err" || { cat "$TEST_ROOT/held.err" >&2; return 1; }
  rm -f "$TEST_ROOT/down" # reachable, but held messages go first: this one waits behind
  BACKMUX_ID=$nid "$BACKMUX_TEST_BIN" msg farsh@there HELD-TWO 2>/dev/null >/dev/null || return 1
  if link_there screenshot farsh | grep -q HELD-; then echo "a held message went before the link was up" >&2; return 1; fi
  link_there wait farsh --match 'HELD-TWO' --timeout 15000 >/dev/null || { link_there screenshot farsh >&2; ls "$(link_store_here)"/there.queue >&2; return 1; }
  link_there screenshot farsh | tr -d '\n' | grep -q 'HELD-ONE.*HELD-TWO' || { link_there screenshot farsh >&2; return 1; }
  [ -z "$(ls "$(link_store_here)/there.queue"/*.msg 2>/dev/null)" ] || { echo "messages are still held" >&2; return 1; }
  # chat lists an agent there as name@machine, and the conversation runs over the link
  local aid
  fake_harness gemini || return 1
  link_there -dt --name agentfar -- "$TEST_ROOT/bin/gemini" >/dev/null || return 1
  link_there resize agentfar 200 24 >/dev/null || return 1
  aid=$(link_there inspect --format '{{.Id}}' agentfar) || return 1
  link_wait_file "$(link_store_here)/there.list" " agentfar gemini " || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lcws -- "$BACKMUX_TEST_REAL_BIN" shell --name lcsh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lcws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lcws -k C-Space -k c || return 1
  wait_screen lcws 'agentfar@there  Gemini CLI' || return 1
  "$BACKMUX_TEST_BIN" send lcws --text agentfar -k Enter || return 1
  wait_screen lcws '-> agentfar@there' || return 1
  "$BACKMUX_TEST_BIN" send lcws -k C-s || return 1 # Assist: the agent there is told this machine's names
  wait_screen lcws '[x] Assist' || return 1
  "$BACKMUX_TEST_BIN" send lcws --text 'hello from chat' -k Enter || return 1
  link_there wait agentfar --match 'hello from chat' --timeout 10000 >/dev/null || { link_there screenshot agentfar >&2; "$BACKMUX_TEST_BIN" screenshot lcws >&2; return 1; }
  addr=$(link_there screenshot agentfar | tr -d '\n' | grep -o 'reply: backmux msg --as [^ ]* [^ ]* "..."] hello from chat' | head -1 | awk '{print $6}')
  case "$addr" in *@"$host") ;; *) echo "no reply address: $(link_there screenshot agentfar)" >&2; return 1 ;; esac
  out_has "backmux screenshot lcsh@$host" link_there logs agentfar || { link_there logs agentfar >&2; return 1; }
  out_has "backmux msg $addr \"Your response\"" link_there logs agentfar || { link_there logs agentfar >&2; return 1; }
  BACKMUX_ID=$aid link_there msg "$addr" CHAT-REPLY >/dev/null || return 1
  wait_screen lcws 'CHAT-REPLY' || return 1
  # what the person wrote in chat there joins the conversation here
  mkdir -p "$TEST_ROOT/there/.local/state/backmux/chat" || return 1
  echo "$(date +%s) > agentfar $(printf THERE-CHAT-LINE | od -An -tx1 | tr -d ' \n')" >>"$TEST_ROOT/there/.local/state/backmux/chat/tperson.log"
  actor_chown "$TEST_ROOT/there/.local"
  wait_screen lcws 'THERE-CHAT-LINE' || { ls "$(link_store_here)" >&2; return 1; }
}

test_link_msg() {
  unix_sockets_only || return $?
  link_setup_droppable || return 1
  local rc=0
  link_msg_steps || rc=$?
  "$BACKMUX_TEST_BIN" kill nearsh lcws >/dev/null 2>&1 || true
  link_there kill agentfar >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

# An attach waits for its stream (section 9, rule 4): the bar says it is
# connecting, the idle shell keeps its place until the stream is up, and an
# attach whose stream ends leaves the terminal as it was. The remote
# console waits for the test to release it after checking the status bar.
link_connecting_steps() {
  local there="$TEST_ROOT/there"
  mkfifo "$there/attach.ready" && actor_chown "$there/attach.ready" || return 1
  "$BACKMUX_TEST_BIN" remote add there -- env HOME="$there" BACKMUX_TEST_INVOKING_HOME="$there" \
    PATH="$there/bin:/usr/bin:/bin" sh -c 'case "$0" in *"serve --console"*) read -r _ <"$HOME/attach.ready" ;; esac; eval "$0"' >/dev/null || return 1
  link_there -dt --name farsh -- sh -c 'echo FAR-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" " tty 0 farsh " || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lcws -- "$BACKMUX_TEST_REAL_BIN" shell --name lcsh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lcws --match 'Records' --timeout 5000 >/dev/null || return 1
  # a stream that ends: backmux is not found there, and the shell stays
  mv "$there/bin/backmux" "$there/bin/backmux.away" || return 1
  "$BACKMUX_TEST_BIN" send lcws -k C-Space -k r || return 1
  wait_screen lcws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send lcws --text /farsh -k Enter || return 1
  wait_screen lcws 'farsh@there' || return 1
  wait_screen lcws 'sh -c' || return 1
  "$BACKMUX_TEST_BIN" send lcws -k Enter || return 1
  wait_screen lcws 'Connecting to farsh@there.' || return 1
  printf '\n' >"$there/attach.ready" || return 1
  "$BACKMUX_TEST_BIN" wait lcws --match 'cannot attach farsh@there: the connection ended' --timeout 10000 >/dev/null ||
    { echo "a failed attach did not say why" >&2; "$BACKMUX_TEST_BIN" screenshot lcws >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.State.Status}}' lcsh)" = running ] || { echo "a failed attach ended the shell" >&2; return 1; }
  mv "$there/bin/backmux.away" "$there/bin/backmux" || return 1
  # connecting: the shell keeps its place until the stream is up
  "$BACKMUX_TEST_BIN" send lcws -k C-Space -k r || return 1
  wait_screen lcws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send lcws --text /farsh -k Enter || return 1
  wait_screen lcws 'farsh@there' || return 1
  wait_screen lcws 'sh -c' || return 1
  "$BACKMUX_TEST_BIN" send lcws -k Enter || return 1
  wait_screen lcws 'Connecting to farsh@there.' || return 1
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.State.Status}}' lcsh)" = running ] || { echo "the shell ended before the stream was up" >&2; return 1; }
  "$BACKMUX_TEST_BIN" screenshot lcws | grep -q '┥ lcsh ┝' || { echo "the shell left its place before the stream was up" >&2; "$BACKMUX_TEST_BIN" screenshot lcws >&2; return 1; }
  printf '\n' >"$there/attach.ready" || return 1
  wait_screen lcws '┥ farsh@there ┝' || return 1
  wait_screen lcws 'FAR-UP' || return 1
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.State.Status}}' lcsh)" = running ] || return 1
  [ "$(slot_name 11A)" = lcsh ] && [ "$(slot_name 11D)" = farsh ] || return 1
}

test_link_connecting() {
  link_setup || return 1
  local rc=0
  link_connecting_steps || rc=$?
  [ -e "$TEST_ROOT/there/bin/backmux.away" ] && mv "$TEST_ROOT/there/bin/backmux.away" "$TEST_ROOT/there/bin/backmux"
  "$BACKMUX_TEST_BIN" kill lcws >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

link_exchange() {
  as_user python3 - "$BACKMUX_TEST_REAL_BIN" "$1" < "$(dirname "${BASH_SOURCE[0]}")/link_exchange.py"
}

test_link_reservations() { link_exchange reservations; }
test_link_updates() { link_exchange updates; }
test_link_duplex() { link_exchange duplex; }
test_link_backlog() { link_exchange backlog; }

# An image pasted into a pane of the other machine's process is stored on that
# machine: over its command, or over the link when it has none here.
link_image_steps() {
  local b="$BACKMUX_TEST_BIN" there="$TEST_ROOT/there" empty=$'\033[200~\033[201~' nid list
  fake_clipboard && image_reader "$HOME/reader.py" || return 1
  cp "$HOME/input.png" "$HOME/reader.py" "$there/" || return 1
  link_there -dt --name farimg -- python3 "$there/reader.py" "$there/input.png" >/dev/null || return 1
  "$b" remote link there >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" "tty 0 farimg " || return 1
  "$b" -dt --size 120 30 --name imgws -- env PATH="$HOME/bin:$PATH" "$BACKMUX_TEST_REAL_BIN" shell --name imgsh /bin/sh >/dev/null || return 1
  wait_screen imgws 'imgsh' || return 1
  "$b" send imgws -k C-Space -k r || return 1
  wait_screen imgws 'Record Manager' || return 1
  "$b" send imgws --text /farimg -k Enter || return 1
  wait_screen imgws 'farimg@there' || return 1
  "$b" send imgws -k Enter || return 1
  wait_screen imgws 'READY' || return 1
  "$b" send imgws --text "$empty" || return 1
  wait_screen imgws 'MATCHED' || return 1

  # there, a pane shows this machine's process, and no command there reaches it
  "$b" -dt --name nearimg -- python3 "$HOME/reader.py" "$HOME/input.png" >/dev/null || return 1
  nid=$("$b" inspect --format '{{.Id}}' nearimg) || return 1
  list=$(link_wait_path "$(link_store_there)/*.list" --contains "p $nid tty " --print-path) || return 1
  [ -n "$list" ] || return 1
  link_there -dt --size 120 30 --name tws -- env PATH="$HOME/bin:$PATH" "$BACKMUX_TEST_REAL_BIN" shell --name tsh /bin/sh >/dev/null || return 1
  link_there wait tws --match 'tsh' --timeout 5000 >/dev/null || return 1
  link_there send tws -k C-Space -k r || return 1
  link_there wait tws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  link_there send tws --text /nearimg -k Enter -k Enter || return 1
  link_there wait tws --match 'READY' --timeout 10000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  link_there send tws --text "$empty" || return 1
  link_there wait tws --match 'MATCHED' --timeout 10000 >/dev/null || { link_there screenshot tws >&2; return 1; }
}

test_link_image_paste() {
  unix_sockets_only || return $?
  [ "$(uname -s)" = Linux ] || return 77
  link_setup || return 1
  local rc=0
  link_image_steps || rc=$?
  link_cleanup
  return $rc
}

register_link_tests() {
  run_test "Paste a clipboard image into a linked pane, with a command and over the link" test_link_image_paste
  run_test "A link reads and writes large process lists concurrently" test_link_duplex
  run_test "Concurrent links reserve separate names and preserve held messages on reconnect" test_link_reservations
  run_test "A link follows chat renames, inbox messages and new layouts" test_link_updates
  run_test "A link drains chat history across multiple batches" test_link_backlog
  run_test "linked machines: an attach waits for its stream: the bar says it is connecting, the idle shell keeps its place until the stream is up, and a stream that ends leaves the terminal as it was" test_link_connecting
  run_test "linked machines: a message to name@machine carries its sender as name@machine both ways; --wait-reply gets the answer from there; while the machine is down, messages are held and then sent in order; chat lists an agent there as name@machine, talks with it, and shows what was written in chat there" test_link_msg
  run_test "linked machines: NAME@MACHINE runs a command there; the Record Manager shows name@machine and the other machine's ended and saved processes; a rename on the name bar runs there" test_link_names
  run_test "linked machines: the link runs both ways: the machine that was linked attaches this machine's terminal and runs commands on it over the link; linked from both, each process is listed once" test_link_both_ways
  run_test "linked machines: a dropped connection: the pane connects again within the grace period, both ways; past it, the pane closes and the process returns to its place on its machine" test_link_grace
  run_test "linked machines: a running terminal of the other machine is listed in the Record Manager and attached from it; attached there again, it moves back; unlink ends the link" test_link_attach
}
