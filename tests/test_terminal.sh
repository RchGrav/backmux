# tests/test_terminal.sh - terminal state: a terminal's record follows what
# it is doing (its program, the shell's directory, the foreground workload,
# its children), and save keeps it. Sourced by test_backmux.sh, which
# registers these with run_test. Why a file of its own: the 500-line rule
# (AGENTS.md) - new tests go in files by area.

# A terminal's record follows what it is doing, not only how it was launched:
# the shell's directory, the foreground workload with its exact argv and
# directory, idle once that ends, a pipeline as one, and the last observation
# once the terminal ends. Paths with spaces, as people's folders have.
# ts_is RECORD CWD FOREGROUND WORKLOAD_CWD [WORKLOAD ARGV...]: the record's
# terminal says exactly that (argv compared as an array, not joined).
ts_is() {
  python3 - "$@" <<'PY'
import json, sys
path, cwd, fg, wcwd, *argv = sys.argv[1:]
t = json.load(open(path)).get("terminal") or {}
w = t.get("workload") or {}
sys.exit(0 if [t.get("cwd", ""), t.get("foreground", ""), w.get("cwd", ""), w.get("argv", [])] == [cwd, fg, wcwd, argv] else 1)
PY
}
ts_field() { # record key: one field of the record's terminal, as JSON
  python3 -c 'import json,sys; print(json.dumps((json.load(open(sys.argv[1])).get("terminal") or {}).get(sys.argv[2])))' "$1" "$2"
}
ts_until() { # as ts_is, after a list (which refreshes), until it holds
  local i
  for i in $(seq 1 40); do
    "$BACKMUX_TEST_BIN" list >/dev/null 2>&1
    ts_is "$@" && return 0
    sleep 0.1
  done
  echo "terminal: $(python3 -c 'import json,sys; print(json.dumps(json.load(open(sys.argv[1])).get("terminal"))[:400])' "$1") (want: ${*:2})" >&2
  return 1
}
ts_start() { # name dir: a bash terminal started in dir, at its prompt; prints its record's path
  local id
  id=$(cd "$2" && "$BACKMUX_TEST_BIN" -dt --name "$1" -- bash --norc) || return 1
  "$BACKMUX_TEST_BIN" wait "$1" --match '$' --timeout 5000 >/dev/null || return 1
  record_path "$id"
}
test_terminal_state_follows_the_shell() {
  command -v bash >/dev/null 2>&1 || skip "no bash"
  local path a="$TEST_ROOT/ts A" b="$TEST_ROOT/ts B" c="$TEST_ROOT/ts C"
  mkdir -p "$a" "$b" "$c"
  # the kernel reports a process's real directory (macOS: /var is /private/var)
  a=$(cd "$a" && pwd -P) b=$(cd "$b" && pwd -P) c=$(cd "$c" && pwd -P)
  path=$(ts_start ts "$a") || return 1
  ts_until "$path" "$a" idle "" || return 1
  "$BACKMUX_TEST_BIN" send ts "cd '$b' && (cd '$c' && exec sleep 301)" --enter >/dev/null || return 1
  ts_until "$path" "$b" workload "$c" sleep 301 || return 1
  out_has '^workload:  sleep 301$' "$BACKMUX_TEST_BIN" info ts || return 1
  # a look that cannot read the foreground keeps the workload last read
  BACKMUX_TEST_FOREGROUND_UNREADABLE=1 "$BACKMUX_TEST_BIN" list >/dev/null 2>&1 || return 1
  ts_is "$path" "$b" workload "$c" sleep 301 && [ "$(ts_field "$path" foreground_unread)" = true ] ||
    { echo "an unreadable look lost the workload: $(ts_field "$path" workload)" >&2; return 1; }
  out_has '^workload:  sleep 301 (as last read; it could not be read now)$' env BACKMUX_TEST_FOREGROUND_UNREADABLE=1 "$BACKMUX_TEST_BIN" info ts ||
    return 1
  ts_until "$path" "$b" workload "$c" sleep 301 && [ "$(ts_field "$path" foreground_unread)" = null ] ||
    { echo "a readable look did not clear unread" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send ts -k C-c >/dev/null || return 1
  ts_until "$path" "$b" idle "" || return 1
  "$BACKMUX_TEST_BIN" send ts 'sleep 302 | sleep 303' --enter >/dev/null || return 1
  ts_until "$path" "$b" pipeline "$b" sleep 302 || return 1
  out_has 'part of a pipeline' "$BACKMUX_TEST_BIN" info ts || return 1
  "$BACKMUX_TEST_BIN" end ts >/dev/null 2>&1 || true
  ts_is "$path" "$b" pipeline "$b" sleep 302 || { echo "the end lost the last observation" >&2; return 1; }
  out_has 'the last observation before it ended' "$BACKMUX_TEST_BIN" info ts || return 1
}

# The workload's argv is kept whole: an argument with spaces, an empty one,
# and one of 20000 characters (longer than any fixed command-line buffer).
test_terminal_workload_argv_is_exact() {
  command -v bash >/dev/null 2>&1 || skip "no bash"
  local path dir long
  dir=$(cd "$TEST_ROOT" && pwd -P)
  long=$(printf 'x%.0s' $(seq 1 20000))
  path=$(ts_start tsargv "$dir") || return 1
  "$BACKMUX_TEST_BIN" send tsargv 'L=$(printf "x%.0s" $(seq 1 20000))' --enter >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send tsargv "sh -c 'sleep 300; :' 'a b' '' \"\$L\"" --enter >/dev/null || return 1
  ts_until "$path" "$dir" workload "$dir" sh -c 'sleep 300; :' 'a b' '' "$long" || return 1
  "$BACKMUX_TEST_BIN" end tsargv >/dev/null 2>&1 || true
}

# The program is read from the live process: a shell that replaces itself
# (exec) is what runs now, a shell or not. Background children count as
# children while the shell stays idle (what exec will need to know).
test_terminal_live_program_and_children() {
  command -v bash >/dev/null 2>&1 || skip "no bash"
  local path dir
  dir=$(cd "$TEST_ROOT" && pwd -P)
  path=$(ts_start tslive "$dir") || return 1
  "$BACKMUX_TEST_BIN" send tslive 'sleep 300 &' --enter >/dev/null || return 1
  ts_until "$path" "$dir" idle "" || return 1
  [ "$(ts_field "$path" children)" -ge 1 ] || { echo "children: $(ts_field "$path" children)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tslive 'kill %1; exec sh' --enter >/dev/null || return 1
  local i
  for i in $(seq 1 40); do
    "$BACKMUX_TEST_BIN" list >/dev/null 2>&1
    [ "$(ts_field "$path" argv)" = '["sh"]' ] && break
    sleep 0.1
  done
  [ "$(ts_field "$path" argv)" = '["sh"]' ] && [ "$(ts_field "$path" hosting_shell)" = true ] ||
    { echo "after exec sh: argv $(ts_field "$path" argv), hosting $(ts_field "$path" hosting_shell)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tslive 'exec sleep 300' --enter >/dev/null || return 1
  for i in $(seq 1 40); do
    "$BACKMUX_TEST_BIN" list >/dev/null 2>&1
    [ "$(ts_field "$path" argv)" = '["sleep", "300"]' ] && break
    sleep 0.1
  done
  [ "$(ts_field "$path" argv)" = '["sleep", "300"]' ] && [ "$(ts_field "$path" hosting_shell)" = false ] ||
    { echo "after exec sleep: argv $(ts_field "$path" argv), hosting $(ts_field "$path" hosting_shell)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end tslive >/dev/null 2>&1 || true
}

test_recall_restores_observed_direct_program() {
  local path start changed
  mkdir -p "$TEST_ROOT/initial" "$TEST_ROOT/changed"
  start=$(cd "$TEST_ROOT/initial" && pwd -P)
  changed=$(cd "$TEST_ROOT/changed" && pwd -P)
  path=$(ts_start tsdirect "$start") || return 1
  "$BACKMUX_TEST_BIN" send tsdirect "cd '$changed' && exec sleep 300" --enter || return 1
  ts_until "$path" "$changed" "" "" || return 1
  "$BACKMUX_TEST_BIN" end tsdirect >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" recall tsdirect >/dev/null || return 1
  "$BACKMUX_TEST_BIN" inspect tsdirect >"$TEST_ROOT/direct.json" || return 1
  python3 - "$path" "$start" "$changed" <<'PY' || return 1
import json, os, sys
path, launch_directory, live_directory = sys.argv[1:]
record = json.load(open(path))
assert os.path.basename(record["argv"][0]) == "bash", record["argv"]
assert record["working"] == launch_directory, record["working"]
assert record["observed"]["cwd"] == live_directory, record["observed"]
assert record["observed"]["argv"] == ["sleep", "300"], record["observed"]
assert record["terminal"]["hosting_shell"] is False, record["terminal"]
PY
  "$BACKMUX_TEST_BIN" end tsdirect >/dev/null 2>&1
}

test_layout_retains_and_matches_terminal_configurations() {
  local anchor linked original first second first_name second_name path loaded
  local a="$TEST_ROOT/layout-a" b="$TEST_ROOT/layout-b" layout="$HOME/.config/backmux/layouts/kept"
  mkdir -p "$a" "$b" || return 1
  a=$(cd "$a" && pwd -P) b=$(cd "$b" && pwd -P)
  anchor=$("$BACKMUX_TEST_BIN" detach --name anchor -- sh -c 'echo ANCHOR-READY; exec cat') || return 1
  linked=$("$BACKMUX_TEST_BIN" detach --name linked -- sh -c 'echo LINKED-READY; exec cat' mark-linked) || return 1
  "$BACKMUX_TEST_BIN" save anchor >/dev/null && "$BACKMUX_TEST_BIN" save linked >/dev/null || return 1
  original=$(cd "$a" && "$BACKMUX_TEST_BIN" detach --name original -- bash --norc) || return 1
  "$BACKMUX_TEST_BIN" wait original --match '$' --timeout 5000 >/dev/null || return 1
  start_term term anchor 120 30 || return 1
  pick_pane term mark-linked && pick_pane term --norc || return 1
  arrange_panes term original 1B linked 1C || return 1
  "$BACKMUX_TEST_BIN" layout save kept >/dev/null || return 1
  grep -qx "session 11C $linked linked" "$layout" || return 1
  python3 - "$layout" "$a" "$original" <<'PYTEST' || return 1
import json, pathlib, sys
lines = pathlib.Path(sys.argv[1]).read_text().splitlines()
recipe, = [json.loads(line.split(" ", 2)[2]) for line in lines if line.startswith("recipe 11B ")]
assert recipe["terminal"]["cwd"] == sys.argv[2], recipe
assert {"id", "name", "pid", "log_path"}.isdisjoint(recipe), recipe
assert all(sys.argv[3] not in line for line in lines)
PYTEST
  cp "$layout" "$TEST_ROOT/layout.initial" || return 1
  "$BACKMUX_TEST_BIN" end original >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || return 1
  if "$BACKMUX_TEST_BIN" inspect "$original" >/dev/null 2>&1; then return 1; fi

  loaded=$("$BACKMUX_TEST_BIN" layout load kept) || return 1
  [[ "$loaded" == *'New 1, cleared 0, failed 0'* ]] || { echo "$loaded" >&2; return 1; }
  read -r first first_name < <("$BACKMUX_TEST_BIN" inspect --format '{{.Id}} {{.Name}}' 1B) || return 1
  [ "$first" != "$original" ] && [ "$first_name" != original ] || return 1
  path=$(record_path "$first") || return 1
  ts_until "$path" "$a" idle "" || return 1
  "$BACKMUX_TEST_BIN" send "$first" "cd '$b'" --enter >/dev/null || return 1
  ts_until "$path" "$b" idle "" || return 1

  "$BACKMUX_TEST_BIN" layout load kept >/dev/null || return 1
  read -r second second_name < <("$BACKMUX_TEST_BIN" inspect --format '{{.Id}} {{.Name}}' 1B) || return 1
  [ "$second" != "$first" ] && [ "$second_name" != "$first_name" ] || return 1
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' 1C)" = "$linked" ] || return 1
  ts_until "$(record_path "$second")" "$a" idle "" || return 1
  cmp "$TEST_ROOT/layout.initial" "$layout" || return 1

  "$BACKMUX_TEST_BIN" end linked >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" rm "$linked" >/dev/null || return 1
  loaded=$("$BACKMUX_TEST_BIN" layout load kept) || return 1
  [[ "$loaded" == *'New 1, cleared 1, failed 0'* ]] || { echo "$loaded" >&2; return 1; }
  ! grep -q "^session 11C " "$layout" && grep -qx "session 11A $anchor anchor" "$layout" || return 1
  if "$BACKMUX_TEST_BIN" inspect "$linked" >/dev/null 2>&1; then return 1; fi
  "$BACKMUX_TEST_BIN" end anchor "$first" "$second" term >/dev/null 2>&1 || true
}

# A save that could not write the terminal's state is not a save, and says so.
test_save_fails_when_terminal_state_cannot_be_written() {
  command -v bash >/dev/null 2>&1 || skip "no bash"
  local path dir rc
  dir=$(cd "$TEST_ROOT" && pwd -P)
  path=$(ts_start tssave "$dir") || return 1
  "$BACKMUX_TEST_BIN" send tssave 'cd /' --enter >/dev/null || return 1
  sleep 0.3
  rc=0; BACKMUX_TEST_TERM_WRITE_FAILS=1 "$BACKMUX_TEST_BIN" save tssave 2>"$TEST_ROOT/tssave.err" || rc=$?
  [ "$rc" -ne 0 ] && grep -q "cannot save tssave: its terminal's state could not be written" "$TEST_ROOT/tssave.err" ||
    { echo "save: rc=$rc" >&2; cat "$TEST_ROOT/tssave.err" >&2; return 1; }
  ! grep -q '"saved": true' "$path" || { echo "a failed save marked the process saved" >&2; return 1; }
  "$BACKMUX_TEST_BIN" save tssave 2>/dev/null || return 1
  grep -q '"saved": true' "$path" && ts_is "$path" / idle "" || { echo "the save after did not keep it" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end tssave >/dev/null 2>&1 || true
}

# recall rebuilds a terminal as it was left: the shell in its directory, its
# environment source sourced, the workload with its exact argv (spaces, an
# empty argument) in its own directory, and the shell still there after the
# workload ends. A pipeline is not guessed at: recall says so.
test_recall_rebuilds_the_terminal() {
  command -v bash >/dev/null 2>&1 || skip "no bash"
  local path a="$TEST_ROOT/tr A" b="$TEST_ROOT/tr B" c="$TEST_ROOT/tr C" script='echo "$TS_FOO" > out; sleep 300'
  mkdir -p "$a" "$b" "$c"
  a=$(cd "$a" && pwd -P) b=$(cd "$b" && pwd -P) c=$(cd "$c" && pwd -P)
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then chown "$TEST_UID:$TEST_GID" "$c" || return 1; fi
  printf 'export TS_FOO=from-source\n' >"$TEST_ROOT/tr env.sh"
  path=$(ts_start tsr "$a") || return 1
  "$BACKMUX_TEST_BIN" set tsr source="$TEST_ROOT/tr env.sh" 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" send tsr "cd '$b' && (cd '$c' && exec sh -c '$script' 'a b' '')" --enter >/dev/null || return 1
  ts_until "$path" "$b" workload "$c" sh -c "$script" 'a b' '' || return 1
  "$BACKMUX_TEST_BIN" end tsr >/dev/null 2>&1 || true
  : >"$c/out"
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then chown "$TEST_UID:$TEST_GID" "$c/out" || return 1; fi
  "$BACKMUX_TEST_BIN" recall tsr >/dev/null 2>&1 || return 1
  ts_until "$path" "$b" workload "$c" sh -c "$script" 'a b' '' || return 1
  local i
  for i in $(seq 1 30); do [ -s "$c/out" ] && break; sleep 0.1; done
  [ "$(cat "$c/out")" = from-source ] || { echo "the environment source was not sourced: '$(cat "$c/out")'" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tsr -k C-c >/dev/null || return 1
  ts_until "$path" "$b" idle "" || { echo "the shell did not stay after the workload" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tsr 'sleep 302 | sleep 303' --enter >/dev/null || return 1
  ts_until "$path" "$b" pipeline "$b" sleep 302 || return 1
  "$BACKMUX_TEST_BIN" end tsr >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" recall tsr >/dev/null 2>"$TEST_ROOT/tsr.err" || return 1
  grep -q 'the pipeline it ran was not started again' "$TEST_ROOT/tsr.err" || { cat "$TEST_ROOT/tsr.err" >&2; return 1; }
  ts_until "$path" "$b" idle "" || return 1
  "$BACKMUX_TEST_BIN" end tsr >/dev/null 2>&1 || true
}

# A process that says which signal ended it, in $2. On a terminal with -t.
signal_witness() {
  local dest
  dest=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" "$1" --name "$2" -- /bin/sh -c 'trap "echo HUP >'"$dest/$2.sig"'; exit" HUP; trap "echo TERM >'"$dest/$2.sig"'; exit" TERM; echo ready; while :; do sleep 0.1; done' </dev/null >/dev/null
}

# end hangs up a process that has a terminal, as closing its terminal would,
# and sends SIGTERM to one that has none; --print names the same signal.
# stop is docker stop: SIGTERM, terminal or not.
test_end_hangs_up_a_terminal() {
  local got dest start
  dest=$(actor_dir) || return 1
  signal_witness -dt wt || return 1
  signal_witness -d wd || return 1
  signal_witness -dt ws || return 1
  "$BACKMUX_TEST_BIN" wait wt --match ready --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait ws --match ready --timeout 5000 >/dev/null || return 1
  got=$("$BACKMUX_TEST_BIN" end --print wt) || return 1
  case "$got" in "kill -HUP -- -"*) ;; *) echo "end --print on a terminal: [$got]" >&2; return 1 ;; esac
  got=$("$BACKMUX_TEST_BIN" end --print wd) || return 1
  case "$got" in "kill -TERM -- -"*) ;; *) echo "end --print with no terminal: [$got]" >&2; return 1 ;; esac
  "$BACKMUX_TEST_BIN" end wt wd >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" stop ws >/dev/null 2>&1 || return 1
  [ "$(cat "$dest/wt.sig" 2>/dev/null)" = HUP ] || { echo "end sent a terminal [$(cat "$dest/wt.sig" 2>/dev/null)], not a hang-up" >&2; return 1; }
  [ "$(cat "$dest/wd.sig" 2>/dev/null)" = TERM ] || { echo "end sent a process with no terminal [$(cat "$dest/wd.sig" 2>/dev/null)], not SIGTERM" >&2; return 1; }
  [ "$(cat "$dest/ws.sig" 2>/dev/null)" = TERM ] || { echo "stop sent a terminal [$(cat "$dest/ws.sig" 2>/dev/null)], not SIGTERM as docker stop does" >&2; return 1; }
  # a shell, which ignores SIGTERM, goes at once when hung up
  "$BACKMUX_TEST_BIN" -dt --name wsh -- bash --norc </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait wsh --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  start=$(steady_s)
  "$BACKMUX_TEST_BIN" end wsh >/dev/null 2>&1 || return 1
  [ $(($(steady_s) - start)) -lt 3 ] || { echo "ending a shell took as long as it did before the hang-up" >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete wt wd ws wsh >/dev/null 2>&1 || true
}

# To end several, every one is asked before any is waited for. Three that
# ignore the request take one wait of 5 seconds between them, not one each;
# all three are then killed.
# Seconds that only go forward, for timing a command. Why not date: a
# machine's wall clock is set back seconds at a time while tests run
# (measured under WSL: 2.8 s back within 8 s), and a 5 s wait then measured 3.
steady_s() {
  if [ -r /proc/uptime ]; then cut -d. -f1 /proc/uptime; else date +%s; fi
}

test_end_several_waits_once() {
  local i start took
  for i in 1 2 3; do
    "$BACKMUX_TEST_BIN" -dw --name "stub$i" -- /bin/sh -c 'trap "" TERM HUP; while :; do sleep 30; done' >/dev/null || return 1
  done
  start=$(steady_s)
  "$BACKMUX_TEST_BIN" end stub1 stub2 stub3 >/dev/null 2>"$TEST_ROOT/es.err" || { cat "$TEST_ROOT/es.err" >&2; return 1; }
  took=$(($(steady_s) - start))
  ! out_has 'Up .* stub[123]$' "$BACKMUX_TEST_BIN" list || { echo "end left one running" >&2; "$BACKMUX_TEST_BIN" list >&2; return 1; }
  [ "$took" -ge 4 ] || { echo "end gave them $took s, not the 5 they are due" >&2; return 1; }
  [ "$took" -lt 10 ] || { echo "end took $took s for three: it waited for each in turn" >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete stub1 stub2 stub3 >/dev/null 2>&1 || true
}

# purge all ends a board of shells at once: each is hung up, and all are
# asked before any is waited for (33 shells once took 3 minutes).
test_purge_all_waits_once() {
  local i start took
  for i in 1 2 3; do
    "$BACKMUX_TEST_BIN" -dt --name "pa$i" -- bash --norc </dev/null >/dev/null || return 1
  done
  "$BACKMUX_TEST_BIN" wait pa3 --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  start=$(steady_s)
  "$BACKMUX_TEST_BIN" purge all </dev/null >/dev/null 2>"$TEST_ROOT/paw.err" || { cat "$TEST_ROOT/paw.err" >&2; return 1; }
  took=$(($(steady_s) - start))
  out_has 'Stopped 3 processes' cat "$TEST_ROOT/paw.err" || { echo "purge all did not say it stopped the three" >&2; cat "$TEST_ROOT/paw.err" >&2; return 1; }
  ! out_has ' pa[123]$' "$BACKMUX_TEST_BIN" list all || { echo "purge all left a shell" >&2; return 1; }
  [ "$took" -lt 4 ] || { echo "purge all took $took s for three shells" >&2; return 1; }
}

# In the Record Manager, a click on an entry selects it, and a click on the
# selected entry does what Enter does: a running terminal is attached as a
# pane and the manager closes.
test_manager_click_selects_and_attaches() {
  local c r
  "$BACKMUX_TEST_BIN" detach --name lk0 -- sh -c 'echo LK0-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name lkone -- sh -c 'echo LKONE-UP; exec cat' >/dev/null || return 1
  start_term lkterm lk0 140 30 || return 1
  "$BACKMUX_TEST_BIN" send lkterm -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait lkterm --match 'Record Manager' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek lkterm >&2; return 1; }
  wait_mouse lkterm || return 1
  read -r c r < <(screen_pos lkterm 'lkone ') || { echo "no lkone in the Record Manager" >&2; "$BACKMUX_TEST_BIN" peek lkterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lkterm --mouse "click,$((c + 1)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait lkterm --regex '│ lkone' --timeout 5000 >/dev/null || { echo "a click did not select lkone" >&2; "$BACKMUX_TEST_BIN" peek lkterm >&2; return 1; }
  out_has 'Enter  Attach as a pane' "$BACKMUX_TEST_BIN" peek lkterm || { echo "the details do not offer to attach" >&2; "$BACKMUX_TEST_BIN" peek lkterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send lkterm --mouse "click,$((c + 1)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait lkterm --match 'LKONE-UP' --timeout 5000 >/dev/null || { echo "a click on the selected entry did not attach it" >&2; "$BACKMUX_TEST_BIN" peek lkterm >&2; return 1; }
  wait_gone lkterm 'Record Manager' || { echo "the Record Manager stayed up after attaching" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill lk0 lkone lkterm >/dev/null 2>&1 || true
}

# Check the pane geometry and recording size on the same workspace bar.
check_quadrants_and_recording_size() {
  local c r base layout
  base=$(mux_slots)
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_gone term V1-UP || return 1
  read -r c r < <(screen_pos term ' Quadrants ') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
  # Quadrants keeps zoom on; Ctrl-Space z turns it off and both panes show
  "$BACKMUX_TEST_BIN" wait term --idle 200 --timeout 5000 >/dev/null || return 1
  out_has ' ZOOM ' "$BACKMUX_TEST_BIN" peek term || { echo "Quadrants turned zoom off" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  "$BACKMUX_TEST_BIN" wait term --match V1-UP --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait term --match V2-UP --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" peek --json v1 | python3 -c '
import json, sys
t = json.load(sys.stdin)
assert t["cols"] < 100 and t["rows"] < 16, t
' || return 1
  [ "$(mux_slots)" = "$base" ] || return 1
  layout=$(mux_shown)
  [[ $layout == *11A:v1* && $layout == *11B:v2* ]] || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'REC [1-9][0-9]*[KMG]' --timeout 8000 >/dev/null || return 1
  read -r c r < <(screen_pos term ' Quadrants ') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 200 --timeout 5000 >/dev/null || return 1
  [ "$(mux_shown)" != "$layout" ] || return 1
  "$BACKMUX_TEST_BIN" resize term 50 16 >/dev/null || return 1
  wait_gone term 'REC ' || return 1
}

# Local clipboard helpers, wrapped OAuth URLs, pane OSC 52, and Alt-drag over
# mouse-enabled programs all reach the system clipboard without line breaks.
test_clipboard_helpers_and_program_osc52() {
  local bin="$TEST_ROOT/clipbin" out="$TEST_ROOT/clipbin/xclip.out" url col row end_col end_row i # out: where the root lane's throwaway user can write
  mkdir -p "$bin" && chmod 777 "$bin" || return 1
  cat >"$bin/xclip" <<EOF || return 1
#!/bin/sh
printf '%s:' "\$*" >"$out.tmp"
cat >>"$out.tmp"
mv "$out.tmp" "$out"
EOF
  chmod +x "$bin/xclip" || return 1
  url="https://auth.example.test/oauth2/authorize?client_id=backmux&code=TOKEN1234567890ABCDEF"
  "$BACKMUX_TEST_BIN" detach --size 34 14 --name oauth-pane -- /bin/sh >/dev/null || return 1

  BACKMUX_TEST_CLIPBOARD=1 DISPLAY=:99 WAYLAND_DISPLAY="" PATH="$bin:/usr/bin:/bin" \
    "$BACKMUX_TEST_BIN" -dt --size 70 16 --name clip-ws -- \
    env BACKMUX_TEST_CLIPBOARD=1 DISPLAY=:99 WAYLAND_DISPLAY="" PATH="$bin:/usr/bin:/bin" \
    "$BACKMUX_TEST_REAL_BIN" attach oauth-pane >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send clip-ws -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do [ "$(mux_slots | wc -w)" -ge 2 ] && break; sleep 0.1; done
  for i in $(seq 1 30); do out_has '"mouse": "drag"' "$BACKMUX_TEST_BIN" peek clip-ws --json && break; sleep 0.1; done
  read -r col row < <(screen_pos clip-ws 'oauth-pane') && "$BACKMUX_TEST_BIN" send clip-ws --mouse "click,$col,$((row + 2))" || return 1
  "$BACKMUX_TEST_BIN" send oauth-pane "printf '\\033[2J\\033[H%s\\n' '$url'" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait clip-ws --match 'KEN1234567890ABCDEF' --timeout 5000 >/dev/null || return 1
  read -r col row < <(screen_pos clip-ws 'https://auth') || return 1
  read -r end_col end_row < <(screen_pos clip-ws 'ABCDEF') || return 1
  end_col=$((end_col + 5))
  "$BACKMUX_TEST_BIN" send clip-ws --mouse "press,$col,$row" --mouse "drag,$end_col,$end_row" --mouse "release,$end_col,$end_row" || return 1
  for i in $(seq 1 30); do [ -f "$out" ] && break; sleep 0.1; done
  [ "$(cat "$out" 2>/dev/null)" = "-selection clipboard:$url" ] ||
    { echo "wrapped URL copy mismatch: $(cat "$out" 2>/dev/null)" >&2; "$BACKMUX_TEST_BIN" peek clip-ws >&2; return 1; }

  rm -f "$out"
  "$BACKMUX_TEST_BIN" detach --name osc-app -- sh -c ': mark-osc; sleep 0.3; printf "\033]52;c;UFJPR1JBTS1PU0M1Mg==\a\033[?1002h\033[?1006hMOUSE-TUI-CODE\n"; sleep 30' >/dev/null || return 1
  # at this size the Record Manager shows the list alone: osc-app, the newest running terminal, is first
  "$BACKMUX_TEST_BIN" send clip-ws -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait clip-ws --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send clip-ws -k Up -k Up -k Up -k Up -k Enter || return 1
  wait_gone clip-ws 'Record Manager' || return 1
  for i in $(seq 1 30); do [ -f "$out" ] && break; sleep 0.1; done
  [ "$(cat "$out" 2>/dev/null)" = "-selection clipboard:PROGRAM-OSC52" ] ||
    { echo "program OSC 52 not forwarded: $(cat "$out" 2>/dev/null)" >&2; return 1; }

  rm -f "$out"
  "$BACKMUX_TEST_BIN" wait clip-ws --match 'MOUSE-TUI-CODE' --timeout 5000 >/dev/null || return 1
  read -r col row < <(screen_pos clip-ws 'MOUSE-TUI-CODE') || return 1
  end_col=$((col + 14))
  "$BACKMUX_TEST_BIN" send clip-ws --text "$(printf '\033[<8;%d;%dM\033[<40;%d;%dM\033[<8;%d;%dm' "$((col + 1))" "$((row + 1))" "$end_col" "$((row + 1))" "$end_col" "$((row + 1))")" || return 1
  for i in $(seq 1 30); do [ -f "$out" ] && break; sleep 0.1; done
  [ "$(cat "$out" 2>/dev/null)" = "-selection clipboard:MOUSE-TUI-CODE" ] ||
    { echo "Alt-drag over mouse TUI failed: $(cat "$out" 2>/dev/null)" >&2; "$BACKMUX_TEST_BIN" peek clip-ws >&2; return 1; }
  "$BACKMUX_TEST_BIN" end clip-ws oauth-pane osc-app >/dev/null 2>&1 || true
}

# Zoom stays on while panes and windows are selected, until Ctrl-Space z
# turns it off. PuTTY Esc-prefixed DECCKM arrows and CSI-u Ctrl-Space work.
test_zoom_navigation_and_putty_keys() {
  local map_col
  "$BACKMUX_TEST_BIN" detach --name zm1 -- sh -c 'printf "\033[?1hZM1-UP\n"; exec cat' mark-zm1 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name zm2 -- sh -c 'printf "\033[?1hZM2-UP\n"; exec cat' mark-zm2 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name zm3 -- sh -c 'echo ZM3-UP; exec cat' mark-zm3 >/dev/null || return 1
  start_term zmterm zm1 120 24 || return 1
  pick_pane zmterm mark-zm2 || return 1
  pick_pane zmterm mark-zm3 || return 1
  "$BACKMUX_TEST_BIN" swap zm1 1A >/dev/null || return 1
  "$BACKMUX_TEST_BIN" swap zm2 1B >/dev/null || return 1
  "$BACKMUX_TEST_BIN" swap zm3 2A >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send zmterm -k C-Space -k 1 || return 1
  "$BACKMUX_TEST_BIN" wait zmterm --match 'ZM1-UP' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait zmterm --match 'ZM2-UP' --timeout 5000 >/dev/null || return 1
  out_has 'Info  ⠁⠀ ⠁⠀' "$BACKMUX_TEST_BIN" peek zmterm ||
    { echo "braille maps not pinned next to Info" >&2; "$BACKMUX_TEST_BIN" peek zmterm >&2; return 1; }
  map_col=$(screen_pos zmterm '⠁⠀ ⠁⠀' | cut -d' ' -f1)

  # Zoom zm1. The prefix and Right select zm2, which is then the zoomed
  # pane; the next key ends selecting and reaches zm2.
  "$BACKMUX_TEST_BIN" send zmterm -k C-Space -k z || return 1
  wait_gone zmterm 'ZM2-UP' || return 1
  "$BACKMUX_TEST_BIN" send zmterm -k C-Space -k Right || return 1
  "$BACKMUX_TEST_BIN" wait zmterm --match 'ZM2-UP' --timeout 5000 >/dev/null || { echo "the prefix and Right did not select zm2 while zoomed" >&2; "$BACKMUX_TEST_BIN" peek zmterm >&2; return 1; }
  wait_gone zmterm 'ZM1-UP' || { echo "selecting a pane turned zoom off" >&2; return 1; }
  out_has ' ZOOM ' "$BACKMUX_TEST_BIN" peek zmterm || { echo "the name bar does not show ZOOM" >&2; "$BACKMUX_TEST_BIN" peek zmterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send zmterm 'in-zm2' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait zm2 --match 'in-zm2' --timeout 5000 >/dev/null || return 1

  # PuTTY Alt-Left under DECCKM (\e\eOD) selects zm1, still zoomed.
  "$BACKMUX_TEST_BIN" send zmterm --text $'\033\033OD' || return 1
  "$BACKMUX_TEST_BIN" wait zmterm --match 'ZM1-UP' --timeout 5000 >/dev/null || return 1
  wait_gone zmterm 'ZM2-UP' || { echo "Alt-Left turned zoom off" >&2; return 1; }

  # Ctrl-Space 2 shows window 2, still zoomed.
  "$BACKMUX_TEST_BIN" send zmterm -k C-Space -k 2 || return 1
  "$BACKMUX_TEST_BIN" wait zmterm --match 'ZM3-UP' --timeout 5000 >/dev/null || return 1
  # Window 2 in Zone 1: left map is window 2 (⠈⠀), right map is zone 1 (⠁⠀), column unchanged.
  out_has 'Info  ⠈⠀ ⠁⠀' "$BACKMUX_TEST_BIN" peek zmterm ||
    { echo "window/zone braille order wrong" >&2; "$BACKMUX_TEST_BIN" peek zmterm >&2; return 1; }
  [ "$(screen_pos zmterm '⠈⠀ ⠁⠀' | cut -d' ' -f1)" = "$map_col" ] ||
    { echo "braille maps shifted horizontally" >&2; "$BACKMUX_TEST_BIN" peek zmterm >&2; return 1; }
  # CSI-u Ctrl-Space, then 1: window 1, zoomed on one of its panes. Ctrl-Space z
  # turns zoom off and both show.
  "$BACKMUX_TEST_BIN" send zmterm --text $'\033[32;5u1' || return 1
  "$BACKMUX_TEST_BIN" wait zmterm --regex 'ZM[12]-UP' --timeout 5000 >/dev/null || return 1
  out_has ' ZOOM ' "$BACKMUX_TEST_BIN" peek zmterm || { echo "showing a window turned zoom off" >&2; "$BACKMUX_TEST_BIN" peek zmterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send zmterm -k C-Space -k z || return 1
  "$BACKMUX_TEST_BIN" wait zmterm --match 'ZM1-UP' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait zmterm --match 'ZM2-UP' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" end zmterm zm1 zm2 zm3 >/dev/null 2>&1 || true
}
# The scrollback holds its place while the program prints; the playback bar's buttons work.
test_scrollback_holds_and_playback_buttons() {
  "$BACKMUX_TEST_BIN" detach --size 80 12 --name hold -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send hold 'for i in $(seq 1 60); do echo "held-$i"; done; while :; do echo tick; sleep 0.05; done' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait hold --regex '^tick$' --timeout 5000 >/dev/null || return 1
  start_term holdterm hold 80 12 || return 1
  "$BACKMUX_TEST_BIN" send holdterm -k S-PageUp -k Home && "$BACKMUX_TEST_BIN" wait holdterm --regex '^held-1$' --timeout 5000 >/dev/null || return 1
  sleep 0.5 # more lines printed: the place shown must not follow them
  out_has '^held-1$' "$BACKMUX_TEST_BIN" peek holdterm || { echo "the scrollback moved while the program printed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send holdterm --text $'\033[<65;5;5M\033[<65;5;5M' || return 1
  "$BACKMUX_TEST_BIN" wait holdterm --regex '^held-12$' --timeout 5000 >/dev/null || { echo "the wheel did not scroll while the program printed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send holdterm -k End -k C-Space -k , ' ' && "$BACKMUX_TEST_BIN" wait holdterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  local row=$(($("$BACKMUX_TEST_BIN" peek holdterm | grep -n PAUSED | cut -d: -f1) - 1))
  "$BACKMUX_TEST_BIN" send holdterm --mouse "click,2,$row" || return 1
  "$BACKMUX_TEST_BIN" wait holdterm --regex '\|\|  ▶▶  ◀ ' --timeout 5000 >/dev/null || { echo "Rewind did not play backward" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send holdterm --mouse "click,6,$row" --mouse "click,25,$row" || return 1
  "$BACKMUX_TEST_BIN" wait holdterm --regex 'PAUSED +-[0-9][0-9]:' --timeout 5000 >/dev/null || { echo "Pause or the timecode button failed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send holdterm --mouse "click,6,$row" --mouse "click,10,$row" || return 1
  "$BACKMUX_TEST_BIN" wait holdterm --regex '▶ 2\.00×' --timeout 5000 >/dev/null || { echo "Play and Forward did not play forward" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end holdterm hold >/dev/null 2>&1 || true
}
