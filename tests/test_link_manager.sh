# tests/test_link_manager.sh - linked machines in the Record Manager
# (docs/linked-workspaces.md, section 8, rules 11 and 12; section 10;
# section 11, rules 5 and 6): the Remotes tab, backmux remote check and
# color, the other machine's layouts, and its recordings. Sourced by
# test_backmux.sh after test_link.sh, whose helpers (link_setup,
# link_there, link_cleanup) it uses.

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
  out_has 'there .*Remote' "$BACKMUX_TEST_BIN" screenshot lrws || { "$BACKMUX_TEST_BIN" screenshot lrws >&2; return 1; }
  # l links it, apart from the terminal
  "$BACKMUX_TEST_BIN" send lrws l || return 1
  link_wait_file "$(link_store_here)/there.status" "linked" || return 1
  out_has '^there .*, linked' "$BACKMUX_TEST_BIN" remote ls || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  wait_screen lrws 'l Unlink' || return 1
  wait_screen lrws 'Linked there' || return 1
  # o: the next color
  "$BACKMUX_TEST_BIN" send lrws o || return 1
  wait_screen lrws 'there is green now.' || return 1
  out_has '^green$' "$BACKMUX_TEST_BIN" remote color there || return 1
  # n opens the remote machine page; a command not on PATH is not saved.
  # false reaches no machine, so the check after a save fails at once.
  "$BACKMUX_TEST_BIN" send lrws n || return 1
  wait_screen lrws 'New remote machine' || return 1
  "$BACKMUX_TEST_BIN" send lrws --text box -k Down --text 'nosuch-ssh box.example' -k Enter || return 1
  wait_screen lrws 'not found on PATH: nosuch-ssh' || return 1
  if "$BACKMUX_TEST_BIN" remote ls | grep -q '^box '; then echo "a refused machine was added" >&2; return 1; fi
  local command
  command="false box.example $(printf 'x %.0s' {1..60})last-argument"
  "$BACKMUX_TEST_BIN" send lrws -k C-u --text "$command" -k Enter || return 1
  wait_screen lrws 'Added box.' || return 1
  wait_screen lrws 'connection command exited with status 1' || return 1
  "$BACKMUX_TEST_BIN" send lrws c || return 1
  wait_screen lrws 'Requested remote check box.' || return 1
  wait_screen lrws 'connection command exited with status 1' || return 1
  out_has '^box .*false box.example .*last-argument$' "$BACKMUX_TEST_BIN" remote ls || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  # e opens its page: a new command and name are saved together; r renames it
  "$BACKMUX_TEST_BIN" send lrws e || return 1
  wait_screen lrws 'Edit remote machine: box' || return 1
  "$BACKMUX_TEST_BIN" send lrws -k Down -k C-u --text 'false crate.example' -k Up -k C-u --text cask -k Enter || return 1
  wait_screen lrws 'Saved cask.' || return 1
  out_has '^cask .*false crate.example' "$BACKMUX_TEST_BIN" remote ls || return 1
  "$BACKMUX_TEST_BIN" send lrws r -k C-u --text crate -k Enter || return 1
  wait_screen lrws 'Renamed cask to crate.' || return 1
  out_has '^crate .*false crate.example' "$BACKMUX_TEST_BIN" remote ls || return 1
  # d twice removes it
  "$BACKMUX_TEST_BIN" send lrws d || return 1
  wait_screen lrws 'Press d or Delete again to remove crate. Its processes keep running.' || return 1
  "$BACKMUX_TEST_BIN" send lrws d || return 1
  wait_screen lrws 'Removed crate.' || return 1
  if "$BACKMUX_TEST_BIN" remote ls | grep -q '^crate '; then echo "crate was not removed" >&2; return 1; fi
  # Enter lists the machine's processes
  link_there -dt --name farsh -- sh -c 'exec cat' >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" " farsh " || return 1
  "$BACKMUX_TEST_BIN" send lrws -k Enter || return 1
  wait_screen lrws 'farsh@there' || return 1
  out_has '@there' "$BACKMUX_TEST_BIN" screenshot lrws || return 1
  # a linked machine added here, renamed: the link connects again under the new name
  [ "$("$BACKMUX_TEST_BIN" remote rename there yonder)" = "Renamed there to yonder." ] || return 1
  link_wait_file "$(link_store_here)/yonder.list" " farsh " || return 1
  link_wait_file "$(link_store_here)/yonder.status" "linked" || return 1
  out_has '^yonder .*, linked' "$BACKMUX_TEST_BIN" remote ls || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lrws -k Escape || return 1 # the filter @there
  wait_screen lrws 'farsh@yonder' || return 1
  [ "$("$BACKMUX_TEST_BIN" remote rename yonder there)" = "Renamed yonder to there." ] || return 1
  link_wait_file "$(link_store_here)/there.list" " farsh " || return 1
}

test_link_remotes() {
  link_setup || return 1
  local rc=0
  link_remotes_steps || rc=$?
  "$BACKMUX_TEST_BIN" kill lrws >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" remote unlink yonder >/dev/null 2>&1 || true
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
  mkdir -p "$lay" && printf '# Backmux layout 7\nview 0 0\npane 1A farsh\npane 1B fartwo\npane 2A gone\n' >"$lay/farlay" || return 1
  actor_chown "$TEST_ROOT/there/.config"
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" "y farlay pane 1B fartwo" || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lyws -- "$BACKMUX_TEST_REAL_BIN" shell --name lysh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lyws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lyws -k C-Space -k r || return 1
  wait_screen lyws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send lyws -k S-Tab -k S-Tab || return 1 # Layouts, past Remotes
  wait_screen lyws 'farlay@there' || return 1
  wait_screen lyws 'Enter Load here  e Edit  n New layout' || return 1
  "$BACKMUX_TEST_BIN" send lyws s || return 1
  wait_screen lyws 'A layout of there: n saves the zone in view as a layout here.' || return 1
  # e opens its page read-only: its panes are listed from that machine
  "$BACKMUX_TEST_BIN" send lyws e || return 1
  wait_screen lyws 'Edit layout: farlay' || return 1
  wait_screen lyws 'Read-only' || return 1
  wait_screen lyws 'farsh' || return 1
  "$BACKMUX_TEST_BIN" send lyws -k Escape || return 1
  wait_gone lyws 'Edit layout' || return 1
  "$BACKMUX_TEST_BIN" send lyws -k Enter || return 1
  wait_screen lyws '┥ farsh@there ┝' || return 1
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
  wait_screen lyws '┥ farsh ┝' || return 1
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

# One request to backmux remote _files MACHINE ID, run by $1 (link_there,
# or the test binary): the first line of its answer. Its input stays open
# until the answer comes.
link_files_ask() {
  local who=$1 machine=$2 id=$3 request=$4 out
  out="$TEST_ROOT/files.$RANDOM"
  : >"$out"
  { printf '%s\n' "$request"; for _ in $(seq 1 100); do [ -s "$out" ] && break; sleep 0.1; done; } |
    "$who" remote _files "$machine" "$id" >>"$out"
  sed -n 1p "$out"
}

# Another machine's recordings (section 10): read through backmux remote
# serve --files, in the scrollback, playback, and the Record Manager; the
# bytes that never change are copied here.
link_recordings_steps() {
  local id eid nid list host out have
  link_there -dt --name farsh -- sh -c 'i=1; while [ $i -le 150 ]; do echo "FAR-LINE-$i"; i=$((i+1)); done; exec cat' >/dev/null || return 1
  link_there -dt --name farend -- sh -c 'echo "FAR-$((6 * 7))-ENDED"; sleep 0.2' >/dev/null || return 1
  link_there -d --name farsvc -- sh -c 'echo SERVICE' >/dev/null || return 1 # a service keeps a log, and no recording
  id=$(link_there inspect --format '{{.Id}}' farsh) && eid=$(link_there inspect --format '{{.Id}}' farend) || return 1
  # the file server: a size, a range, and nothing for what is not there
  out=$(link_files_ask "$BACKMUX_TEST_BIN" there "$id" 's runs') || return 1
  [[ "$out" =~ ^o\ [0-9]+\ [0-9]+$ ]] || { echo "size: $out" >&2; return 1; }
  [ "$(link_files_ask "$BACKMUX_TEST_BIN" there "$id" 'r runs 0 4')" = 'd 4' ] || { echo "a range was not answered" >&2; return 1; }
  [ "$(link_files_ask "$BACKMUX_TEST_BIN" there "$id" 'r runs 0 99999999999')" = n ] || { echo "a range past the end was answered" >&2; return 1; }
  [ "$(link_files_ask "$BACKMUX_TEST_BIN" there 0123456789ab 's runs')" = n ] || { echo "a missing file was answered" >&2; return 1; }
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" "p $id tty 0 farsh " || return 1
  link_wait_file "$(link_store_here)/there.list" "p $eid ended 0 farend " || return 1
  # the scrollback and playback of a pane attached from there
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name lrcws -- "$BACKMUX_TEST_REAL_BIN" shell --name lrcsh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lrcws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lrcws -k C-Space -k r || return 1
  wait_screen lrcws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send lrcws --text /farsh -k Enter || return 1
  wait_screen lrcws 'farsh@there' || return 1
  wait_screen lrcws 'sh -c' || return 1
  "$BACKMUX_TEST_BIN" send lrcws -k Enter || return 1
  wait_screen lrcws 'FAR-LINE-150' || return 1
  "$BACKMUX_TEST_BIN" send lrcws -k S-PageUp -k Home || return 1
  "$BACKMUX_TEST_BIN" wait lrcws --regex 'FAR-LINE-1( |$)' --timeout 10000 >/dev/null ||
    { echo "the scrollback did not show the first line from there" >&2; "$BACKMUX_TEST_BIN" screenshot lrcws >&2; return 1; }
  have="$(link_store_here)/cache/there/$id.runs.have"
  link_wait_file "$have" 'ino ' || return 1
  grep -Eq '^[0-9]+ [1-9][0-9]*$' "$have" || { echo "no bytes of the recording were copied here" >&2; cat "$have" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lrcws q || return 1
  "$BACKMUX_TEST_BIN" send lrcws -k C-Space -k ',' || return 1
  wait_screen lrcws 'Esc Live' || { echo "playback of the pane from there did not start" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lrcws -k End || return 1
  wait_screen lrcws FAR-LINE-150 || { "$BACKMUX_TEST_BIN" screenshot lrcws >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lrcws q || return 1
  # CLI and TUI remote-pane export on linked machines (farsh@there, farsvc@there).
  "$BACKMUX_TEST_BIN" export farsh@there "$TEST_ROOT/farsh.html" || return 1
  "$BACKMUX_TEST_BIN" export farsh@there "$TEST_ROOT/farsh.pinot" || return 1
  "$BACKMUX_TEST_BIN" export farsh@there "$TEST_ROOT/farsh.log" || return 1
  "$BACKMUX_TEST_BIN" export farsvc@there "$TEST_ROOT/farsvc.log" || return 1
  "$BACKMUX_TEST_BIN" manager export farsh@there html "$TEST_ROOT/mgr-farsh.html" || return 1
  python3 "$(dirname "${BASH_SOURCE[0]}")/assert_html_recording.py" "$TEST_ROOT/mgr-farsh.html" 'FAR-LINE-150' || return 1
  python3 - "$TEST_ROOT/farsh.html" "$TEST_ROOT/farsh.pinot" <<'PYTEST' || return 1
import base64, pathlib, re, sys
html = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
m = re.search(r'data-pinot-archive=[^>]*>([^<]+)</script>', html)
assert m, "farsh.html missing Pinot archive payload"
payload = base64.b64decode(m.group(1), validate=True)
assert payload[:9] == b"PINOT002\x06" and payload[-4:] == b"PNIX"
pinot = pathlib.Path(sys.argv[2]).read_bytes()
assert pinot[:9] == b"PINOT002\x06" and pinot[-4:] == b"PNIX"
PYTEST
  grep -q 'FAR-LINE-150' "$TEST_ROOT/farsh.log" || { echo "farsh.log missing FAR-LINE-150" >&2; return 1; }
  grep -q 'SERVICE' "$TEST_ROOT/farsvc.log" || { echo "farsvc.log missing SERVICE" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lrcws -k C-Space -k r || return 1
  wait_screen lrcws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send lrcws / -k C-u --text farsh -k Enter || return 1
  wait_screen lrcws 'farsh@there' || return 1
  "$BACKMUX_TEST_BIN" send lrcws x || return 1
  wait_screen lrcws 'Clip Selection' || { "$BACKMUX_TEST_BIN" screenshot lrcws >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lrcws -k Enter -k Enter || return 1
  wait_screen lrcws 'Save Export' || { "$BACKMUX_TEST_BIN" screenshot lrcws >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lrcws -k C-u --text "$TEST_ROOT/tui-farsh.html" -k Enter || return 1
  wait_screen lrcws 'Export complete' || { "$BACKMUX_TEST_BIN" screenshot lrcws >&2; return 1; }
  python3 "$(dirname "${BASH_SOURCE[0]}")/assert_html_recording.py" "$TEST_ROOT/tui-farsh.html" 'FAR-LINE-150' || return 1
  "$BACKMUX_TEST_BIN" send lrcws -k Enter || return 1
  wait_screen lrcws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send lrcws -k Escape -k Escape || return 1
  wait_gone lrcws 'filter farsh' || return 1
  # p plays an ended process's recording there
  "$BACKMUX_TEST_BIN" send lrcws -k C-Space -k r || return 1
  wait_screen lrcws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send lrcws --text /farend -k Enter -k Tab || return 1 # the Ended tab
  wait_screen lrcws 'farend@there' || return 1
  wait_screen lrcws 'p Play' || return 1
  "$BACKMUX_TEST_BIN" send lrcws p || return 1
  wait_screen lrcws PAUSED || return 1
  "$BACKMUX_TEST_BIN" send lrcws -k End || return 1
  wait_screen lrcws 'FAR-42-ENDED' || { echo "the Record Manager did not play the recording from there" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lrcws q || return 1
  "$BACKMUX_TEST_BIN" send lrcws / -k C-u --text farsvc -k Enter || return 1
  wait_screen lrcws 'farsvc@there' || return 1
  "$BACKMUX_TEST_BIN" send lrcws p || return 1
  wait_screen lrcws 'No recording of it on there.' || return 1
  if ls "$(link_store_here)/cache/there/$(link_there inspect --format '{{.Id}}' farsvc)".* 2>/dev/null; then
    echo "a process with no recording left files here" >&2; return 1
  fi
  # a copy goes once the process is no longer listed there
  [ -e "$(link_store_here)/cache/there/$eid.runs.have" ] || { echo "the played recording was not copied" >&2; ls -la "$(link_store_here)/cache/there" >&2; return 1; }
  link_there rm farend >/dev/null || return 1
  for _ in $(seq 1 100); do grep -q " $eid " "$(link_store_here)/there.list" || break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" send lrcws -k Escape || return 1 # the filter goes, then the list
  wait_gone lrcws 'filter farsvc' || return 1
  "$BACKMUX_TEST_BIN" send lrcws -k Escape || return 1
  wait_screen lrcws '┥ farsh@there ┝' || return 1
  "$BACKMUX_TEST_BIN" send lrcws -k S-PageUp -k Home || return 1 # the scrollback reads from there again
  "$BACKMUX_TEST_BIN" wait lrcws --regex 'FAR-LINE-1( |$)' --timeout 10000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send lrcws q || return 1
  for _ in $(seq 1 50); do ls "$(link_store_here)/cache/there/$eid".* >/dev/null 2>&1 || break; sleep 0.1; done
  if ls "$(link_store_here)/cache/there/$eid".* 2>/dev/null; then echo "the copy of a removed process was kept" >&2; return 1; fi
  # from the machine that was linked, the stream comes back over the link
  "$BACKMUX_TEST_BIN" -dt --name nearrec -- sh -c 'echo NEAR-REC; exec cat' >/dev/null || return 1
  nid=$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' nearrec) || return 1
  for _ in $(seq 1 100); do list=$(ls "$(link_store_there)"/*.list 2>/dev/null | sed -n 1p); [ -n "$list" ] && break; sleep 0.1; done
  host=$(basename "$list" .list)
  link_wait_file "$list" "p $nid tty 0 nearrec " || return 1
  out=$(link_files_ask link_there "$host" "$nid" 's runs') || return 1
  [[ "$out" =~ ^o\ [0-9]+\ [0-9]+$ ]] || { echo "back over the link: $out" >&2; return 1; }
  # remote rm stops the link and removes the machine's copies
  local link_pid=""
  [ -f "$(link_store_here)/there.lock" ] && link_pid=$(tr -dc '0-9' <"$(link_store_here)/there.lock")
  "$BACKMUX_TEST_BIN" remote rm there >/dev/null || return 1
  [ ! -e "$(link_store_here)/cache/there" ] || { echo "remote rm kept the machine's copies" >&2; return 1; }
  [ ! -e "$(link_store_here)/there.list" ] && [ ! -e "$(link_store_here)/there.status" ] ||
    { echo "remote rm kept the link's list or status" >&2; ls -la "$(link_store_here)" >&2; return 1; }
  if [ -n "$link_pid" ]; then
    for _ in $(seq 1 20); do
      case "$(ps -p "$link_pid" -o args= 2>/dev/null || true)" in *'remote _link'*) sleep 0.1 ;; *) break ;; esac
    done
    case "$(ps -p "$link_pid" -o args= 2>/dev/null || true)" in
      *'remote _link'*) echo "remote rm left the link running (pid $link_pid)" >&2; return 1 ;;
    esac
  fi
}

test_link_recordings() {
  unix_sockets_only || return $?
  link_setup || return 1
  local rc=0
  link_recordings_steps || rc=$?
  "$BACKMUX_TEST_BIN" kill lrcws >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

# A machine that links this one is renamed there (section 11, rule 3): its
# link connects again under the new name, the old name still reaches it,
# and a pane there of one of its processes keeps its stream and takes the
# new name. Then the Remotes tab renames it again.
link_rename_steps() {
  local nid list host
  "$BACKMUX_TEST_BIN" -dt --name nearsh -- sh -c 'echo NEAR-UP; exec cat' >/dev/null || return 1
  nid=$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' nearsh) || return 1
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  for _ in $(seq 1 100); do list=$(ls "$(link_store_there)"/*.list 2>/dev/null | head -1 || true); [ -n "$list" ] && break; sleep 0.1; done
  [ -n "$list" ] || { echo "the other machine keeps no list of this one" >&2; return 1; }
  link_wait_file "$list" "p $nid tty 0 nearsh " || return 1
  host=$(basename "$list" .list)
  link_there detach --size 120 30 --name tws -- "$BACKMUX_TEST_REAL_BIN" shell --name tsh /bin/sh >/dev/null || return 1
  link_there wait tws --match 'Records' --timeout 5000 >/dev/null || return 1
  link_there send tws -k C-Space -k r || return 1
  link_there wait tws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  link_there send tws --text /nearsh -k Enter || return 1
  link_there wait tws --match "nearsh@$host" --timeout 5000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  link_there send tws -k Enter || return 1
  link_there wait tws --match 'NEAR-UP' --timeout 10000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  # renamed with the command
  if link_there remote rename there near 2>"$TEST_ROOT/err"; then echo "a machine that does not link there was renamed" >&2; return 1; fi
  grep -q 'no remote machine is named there, and no machine of that name links this one' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  [ "$(link_there remote rename "$host" near)" = "Renamed $host to near." ] || return 1
  link_wait_file "$(link_store_there)/near.list" "p $nid tty 0 nearsh " || return 1
  [ ! -e "$(link_store_there)/$host.list" ] || { echo "the list is still kept under the old name" >&2; return 1; }
  link_there wait tws --match '┥ nearsh@near ┝' --timeout 5000 >/dev/null || { echo "the pane did not take the new name" >&2; link_there screenshot tws >&2; return 1; }
  link_there send tws --text RENAMED-TYPED -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait nearsh --match RENAMED-TYPED --timeout 5000 >/dev/null || { echo "the stream did not last through the rename" >&2; return 1; }
  link_there screenshot nearsh@near | grep -q RENAMED-TYPED || { echo "screenshot nearsh@near did not run here" >&2; return 1; }
  link_there screenshot "nearsh@$host" | grep -q RENAMED-TYPED || { echo "the old name does not reach the machine" >&2; return 1; }
  # renamed in the Remotes tab
  link_there send tws -k C-Space -k r || return 1
  link_there wait tws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  link_there send tws / -k C-u -k Enter -k Tab -k Tab -k Tab -k Tab || return 1
  link_there wait tws --match 'r Rename' --timeout 5000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  link_there send tws -k r -k C-u --text nearby -k Enter || return 1
  link_there wait tws --match 'Renamed near to nearby.' --timeout 5000 >/dev/null || { link_there screenshot tws >&2; return 1; }
  link_wait_file "$(link_store_there)/nearby.list" "p $nid tty 0 nearsh " || return 1
  link_there screenshot nearsh@near | grep -q RENAMED-TYPED || { echo "a name renamed twice does not reach the machine" >&2; return 1; }
}

test_link_rename() {
  unix_sockets_only || return $?
  link_setup || return 1
  local rc=0
  link_rename_steps || rc=$?
  link_cleanup
  return $rc
}

register_link_manager_tests() {
  run_test "linked machines: a machine that links this one is renamed with remote rename and in the Remotes tab: its link connects again under the new name, the old name still reaches it, and its pane keeps its stream" test_link_rename
  run_test "linked machines: another machine's recordings are read through remote serve --files: the scrollback and playback of its pane, p in the Record Manager, and back over the link; the bytes that never change are copied here" test_link_recordings
  run_test "linked machines: the Record Manager lists the other machine's layouts; a load takes its running terminals and starts nothing; saved here, the panes are this machine's" test_link_layouts
  run_test "linked machines: the Remotes tab links a machine, sets its color, adds a machine and changes its name and command on the remote machine page, renames and removes it, and lists a machine's processes; remote check and color; a linked machine renamed links again under the new name" test_link_remotes
}
