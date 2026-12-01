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

# A click on an entry of the launcher opens it and leaves the launcher up,
# so several can be opened one after another; Esc puts it away.
test_launcher_click_stays_open() {
  local c r n
  "$BACKMUX_TEST_BIN" detach --name lk0 -- sh -c 'echo LK0-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name lkone -- sh -c 'echo LKONE-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name lktwo -- sh -c 'echo LKTWO-UP; exec cat' >/dev/null || return 1
  start_term lkterm lk0 140 30 || return 1
  "$BACKMUX_TEST_BIN" send lkterm -k C-Space -k '[' || return 1
  "$BACKMUX_TEST_BIN" wait lkterm --match 'Tab: list' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek lkterm >&2; return 1; }
  wait_mouse lkterm || return 1
  for n in lkone lktwo; do
    read -r c r < <(screen_pos lkterm "$n ") || { echo "no $n in the launcher" >&2; "$BACKMUX_TEST_BIN" peek lkterm >&2; return 1; }
    "$BACKMUX_TEST_BIN" send lkterm --mouse "click,$((c + 1)),$r" || return 1
    "$BACKMUX_TEST_BIN" wait lkterm --match "$(printf %s "$n" | tr a-z A-Z)-UP" --timeout 5000 >/dev/null || { echo "a click did not attach $n" >&2; "$BACKMUX_TEST_BIN" peek lkterm >&2; return 1; }
    out_has 'Tab: list' "$BACKMUX_TEST_BIN" peek lkterm || { echo "the launcher closed after the click on $n" >&2; "$BACKMUX_TEST_BIN" peek lkterm >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" send lkterm -k Escape || return 1
  wait_gone lkterm 'Tab: list' || { echo "Esc did not put the launcher away" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill lk0 lkone lktwo lkterm >/dev/null 2>&1 || true
}

# Check the pane geometry and recording size on the same workspace bar.
check_quadrants_and_recording_size() {
  local c r base layout
  base=$(mux_slots)
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_gone term V1-UP || return 1
  read -r c r < <(screen_pos term ' Quadrants ') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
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
