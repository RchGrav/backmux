# tests/test_screen.sh - the compositor's screen: the grid of windows and the
# view over it, new panes and splits, backmux shell's own screen, chat
# for agents, and the bar's counters. Sourced by test_backmux.sh,
# which registers these with run_test; its helpers (start_term, pick_pane,
# mux_slots, wait_gone, screen_pos, put_chat_away) are used here. Why a file
# of its own: the 500-line rule (AGENTS.md) - new tests go in files by area.

# A stand-in for an agent harness: a script under the name given (codex is
# one backmux knows), that prints each line it is sent.
fake_harness() {
  mkdir -p "$TEST_ROOT/bin" || return 1
  printf '#!/bin/sh\nstty -echo\necho %s-UP\nwhile IFS= read -r l; do echo "typed:$l"; done\n' "$1" >"$TEST_ROOT/bin/$1" || return 1
  chmod 755 "$TEST_ROOT/bin/$1"
}

mux_viewport() {
  local f
  for f in "$HOME"/.local/state/backmux/chat/mux.*; do
    [ -f "$f" ] || continue
    case "${f##*/}" in mux.*.*) ;; mux.*) sed -n 's/^viewport //p' "$f" ;; esac
  done
}

# The windows are a 3x3 grid and the view moves over it in half-window
# steps: Alt-Right past the right edge slides half a window, so the right
# column of window 1 and the left column of window 2 share the screen. A
# click selects a pane; with help shown, a click or ? on the bar only
# closes help. Ctrl-Space 1-9 shows a window. Ctrl-Space Enter opens your
# shell in the active pane's window, or the next one when it is full.
test_grid_new_terminals() {
  local i names c r
  "$BACKMUX_TEST_BIN" config set bar-layout 'L:counters,chat,info,windows,zones;R:records,move,lock,slide,equal,help,stats,clock' >/dev/null || return 1
  for i in 1 2 3 4 5; do "$BACKMUX_TEST_BIN" detach --name "g$i" -- sh -c "echo G$i-UP; exec cat" "mark-g$i" >/dev/null || return 1; done
  start_term term g1 120 30 || return 1
  for i in 2 3 4 5; do add_pane term "mark-g$i" || return 1; done
  arrange_panes term g2 w1B g3 w1C g4 w1D g5 w2A || return 1
  [ "$(mux_slots)" = "11A:g1 11B:g2 11C:g3 11D:g4 12A:g5 " ] || { echo "slots: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 1 || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "0 0" ] && break; sleep 0.1; done
  # g1, Alt-Right to g2, then past the edge: half a window along, g5 fitted
  # to the column in view
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "1 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "1 0" ] || { echo "Alt-Right did not slide half a window: $(mux_viewport)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex '┤ g2 ├.*┥ g5 ┝' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term to-g5 --enter || return 1
  "$BACKMUX_TEST_BIN" wait g5 --match 'to-g5' --timeout 5000 >/dev/null || { echo "the pane that came in is not the active one" >&2; return 1; }
  # a click in g4, below g2, selects it
  read -r c r < <(screen_pos term ' g4 ') || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$c,$((r + 2))" || return 1
  "$BACKMUX_TEST_BIN" send term to-g4 --enter || return 1
  "$BACKMUX_TEST_BIN" wait g4 --match 'to-g4' --timeout 5000 >/dev/null || { echo "a click did not select the pane" >&2; return 1; }
  read -r c r < <(screen_pos term '1D') || return 1
  # non-modal help shown: a click outside unfocuses help; ? on the bar focuses or closes help
  "$BACKMUX_TEST_BIN" send term -k C-Space --text '?' && "$BACKMUX_TEST_BIN" wait term --match 'Esc to dismiss' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$c,$((r + 2))" && wait_gone term 'Esc to dismiss' || { echo "a click outside did not unfocus help" >&2; return 1; }
  read -r c r < <(screen_pos term ' ? ') || { echo "no ? on the bar" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" && "$BACKMUX_TEST_BIN" wait term --match 'Esc to dismiss' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" && wait_gone term 'New shell' || { echo "? on the bar did not close help" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" && "$BACKMUX_TEST_BIN" wait term --match 'Esc to dismiss' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" && wait_gone term 'New shell' || { echo "? on the bar did not close help" >&2; return 1; }
  # Enter: a new pane (your shell); g4's window is full, so window 2's
  # first free quad in the order A, D, B, C: 2D, with the view on window 2
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do mux_slots | grep -q ' 12D:' && break; sleep 0.1; done
  mux_slots | grep -q ' 12D:' || { echo "no new pane at 12D: $(mux_slots)" >&2; return 1; }
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "2 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "2 0" ] || { echo "the view is not on window 2: $(mux_viewport)" >&2; return 1; }
  names=$(mux_slots | tr ' ' '\n' | sed -n 's/^12D://p')
  "$BACKMUX_TEST_BIN" end "$names" g1 g2 g3 g4 g5 term >/dev/null 2>&1 || true
}

# backmux shell is the person's own screen: it starts on a cleared screen
# (the alternate one: their lines come back as they were when they leave), with chat up
# but the keyboard on the shell, the shell's name bar, and the bar along the
# bottom - counters, the person's name, Info. The prefix then f hides the
# bar; Esc puts chat away (keyboard only); the prefix then c and the name on
# the bar bring it back; the prefix then ? shows the keys in a framed box.
test_shell_is_the_persons_screen() {
  local c r
  "$BACKMUX_TEST_BIN" config set bar-layout 'L:counters,chat,info,windows,zones;R:records,move,lock,slide,equal,help,stats,clock' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 28 --name sterm -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sterm 'echo BEFORE-LINE' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait sterm --regex '^BEFORE-LINE$' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sterm "\"$BACKMUX_TEST_REAL_BIN\" shell --name sh1 /bin/sh; echo SHELL-LEFT" -k Enter || return 1
  wait_call sh1 || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match ' Info ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot sterm | grep -q 'chat ->'; then echo "chat opened over the shell on start" >&2; "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; fi
  if "$BACKMUX_TEST_BIN" screenshot sterm | grep -q 'BEFORE-LINE'; then echo "the shell did not start on a clear screen" >&2; "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; fi
  out_has '"alt_screen": true' "$BACKMUX_TEST_BIN" screenshot sterm --json || { echo "the shell is not on the alternate screen" >&2; return 1; }
  out_has '^━ 1A ━.*┥ sh1 ┝' "$BACKMUX_TEST_BIN" screenshot sterm || { echo "no name bar, or a [|] where it changes nothing" >&2; "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; }
  out_has '^  ≡  \[[0-9]*\] \[[0-9]*\] \[[0-9]*\] .* Info ' "$BACKMUX_TEST_BIN" screenshot sterm || { echo "no bar" >&2; "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait sterm --match 'Keyboard shortcuts' --timeout 5000 >/dev/null || return 1
  out_has 'Enter  New shell' "$BACKMUX_TEST_BIN" screenshot sterm || return 1
  # the keyboard is the shell's
  "$BACKMUX_TEST_BIN" send sterm 'echo TYPED-IN-SHELL' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'TYPED-IN-SHELL' --timeout 5000 >/dev/null || { echo "keys did not reach the shell" >&2; "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; }
  # the name on the bar opens chat and puts it away
  read -r c r < <(screen_pos sterm "$(chat_name_on_bar sterm)") || { echo "no name on the bar" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm --mouse "click,$((c + 1)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'chat ->' --timeout 5000 >/dev/null || { echo "the name on the bar did not open chat" >&2; "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm --mouse "click,$((c + 1)),$r" || return 1
  wait_gone sterm 'chat ->' || { echo "the name on the bar did not put chat away" >&2; return 1; }
  # the bar hides and comes back
  "$BACKMUX_TEST_BIN" send sterm -k C-Space -k b || return 1
  wait_gone sterm ' Info ' || { echo "b did not hide the bar" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm -k C-Space -k b || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match ' Info ' --timeout 5000 >/dev/null || return 1
  # the keys, framed (floating non-modal Help window)
  "$BACKMUX_TEST_BIN" send sterm -k C-Space --text '?' || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'Esc to dismiss' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; }
  out_has 'Help' "$BACKMUX_TEST_BIN" screenshot sterm || { echo "the Help window title is missing" >&2; "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm -k Escape || return 1
  wait_gone sterm 'Esc to dismiss' || return 1
  # One exit must restore the caller's original screen.
  "$BACKMUX_TEST_BIN" send sterm 'exit' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait sterm --regex '^SHELL-LEFT$' --timeout 8000 >/dev/null || { echo "the shell did not end" >&2; "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; }
  out_has '^BEFORE-LINE$' "$BACKMUX_TEST_BIN" screenshot sterm && ! "$BACKMUX_TEST_BIN" screenshot sterm | grep -q 'TYPED-IN-SHELL' || { echo "the person's screen did not come back as it was" >&2; "$BACKMUX_TEST_BIN" screenshot sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" end sh1 sterm >/dev/null 2>&1 || true
}

# The person's chat name, as the bar shows it (its first button after the counters).
chat_name_on_bar() {
  "$BACKMUX_TEST_BIN" screenshot "$1" | tail -1 | sed -n 's/^  ≡  \[[0-9]*\] \[[0-9]*\] \[[0-9]*\]  \([a-z0-9_-]*\) .*/\1/p'
}

# Chat lists only agent harnesses: one backmux knows by name, and one the
# person named with --agent - remembered in the config, so it is an agent
# from then on. A plain program is not listed. With Assist ticked, the
# message asks the agent to look at the app on screen with backmux screenshot and
# to answer with backmux msg.
test_chat_agents_only_and_assist() {
  local me agents
  agents=$(printf 'agent%025d ' {1..36})
  "$BACKMUX_TEST_BIN" config set agents "${agents% }" >/dev/null || return 1
  fake_harness gemini || return 1
  fake_harness mybot || return 1
  # Only the child runs the registry program. The shell's command and name
  # reveal neither the executable nor the registry ID.
  fake_harness childbot || return 1
  mkdir -p "$HOME/.cache/backmux" || return 1
  printf '%s\n' '{"agents":[{"id":"registrybot","distribution":{"npx":{"package":"@demo/childbot@1.0.0"}}}]}' \
    >"$HOME/.cache/backmux/agent-registry.json" || return 1
  actor_chown "$HOME/.cache/backmux"
  "$BACKMUX_TEST_BIN" detach --name childapp -- sh -c '"$1"; :' sh "$TEST_ROOT/bin/childbot" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait childapp --match childbot-UP --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name g1 -- "$TEST_ROOT/bin/gemini" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" --agent -dt --name b1 -- "$TEST_ROOT/bin/mybot" >"$TEST_ROOT/agent.out" 2>"$TEST_ROOT/agent.err" || return 1
  grep -q 'mybot is an agent from now on' "$TEST_ROOT/agent.err" || { cat "$TEST_ROOT/agent.err" >&2; return 1; }
  out_has "^${agents}mybot$" "$BACKMUX_TEST_BIN" config get agents || { echo "--agent did not remember mybot" >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --name plainapp -- sh -c 'echo PLAIN-UP; exec cat' >/dev/null || return 1
  start_term term plainapp 110 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Select recipient' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex 'b1 +mybot' --timeout 5000 >/dev/null || { echo "the --agent harness is not listed" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  out_has 'g1  *Gemini CLI' "$BACKMUX_TEST_BIN" screenshot term || { echo "a known harness is not listed" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  out_has 'childapp  registrybot' "$BACKMUX_TEST_BIN" screenshot term || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  local col
  col=$(screen_pos term registrybot | cut -d' ' -f1) || return 1
  [ "$(screen_pos term mybot | cut -d' ' -f1)" = "$col" ] &&
    [ "$(screen_pos term "Gemini CLI" | cut -d' ' -f1)" = "$col" ] ||
    { echo "Program names start in different columns." >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot term | grep -q 'plainapp\|  term '; then echo "a program that is no agent is listed" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; fi
  me=$("$BACKMUX_TEST_BIN" screenshot term | grep -o '[a-z0-9_-]* chat -> ' | head -1 | cut -d' ' -f1)
  "$BACKMUX_TEST_BIN" send term --text g1 -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'chat -> g1 · Gemini CLI' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # Assist: Ctrl-S ticks the box; the text goes first, then the request
  "$BACKMUX_TEST_BIN" send term -k C-s || return 1
  "$BACKMUX_TEST_BIN" wait term --match '[x] Assist' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 'the menu is wrong' --enter || return 1
  "$BACKMUX_TEST_BIN" wait g1 --regex "typed:\\[msg from $me to g1; reply: backmux msg --as g1 $me ?\"\\.\\.\\.\"\\] the menu is wrong +The user is seeking assistance" --timeout 5000 >/dev/null ||
    { echo "the Assist request did not arrive" >&2; "$BACKMUX_TEST_BIN" screenshot g1 >&2; return 1; }
  out_has 'backmux screenshot plainapp' "$BACKMUX_TEST_BIN" logs g1 || { echo "Assist did not name the app on screen" >&2; "$BACKMUX_TEST_BIN" logs g1 >&2; return 1; }
  out_has "backmux msg $me \"Your response\"" "$BACKMUX_TEST_BIN" logs g1 || { echo "Assist did not say how to answer" >&2; return 1; }
  out_has '\[Assist request included\]' "$BACKMUX_TEST_BIN" screenshot term || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot term | grep -q '\[x\] Assist'; then echo "the box stayed ticked" >&2; return 1; fi
  # an agent that ends leaves chat: its conversation closes to the list, and
  # it is not listed (nor once deleted)
  "$BACKMUX_TEST_BIN" end g1 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Select recipient' --timeout 8000 >/dev/null || { echo "the ended agent's conversation stayed open" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  wait_gone term 'g1 ' || { echo "an ended agent is still listed" >&2; return 1; }
  out_has 'b1  *mybot' "$BACKMUX_TEST_BIN" screenshot term || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete g1 >/dev/null 2>&1 || return 1
  sleep 1.2
  if "$BACKMUX_TEST_BIN" screenshot term | grep -q 'g1'; then echo "a deleted agent shows in chat" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'chat ->' || return 1
  "$BACKMUX_TEST_BIN" end b1 childapp plainapp term >/dev/null 2>&1 || true
}

# The bar's counters open the Record Manager at the first entry of their
# kind: blue the running processes without a terminal (Enter opens a
# server's log in a viewer pane named for it, in the active pane's place,
# which leaves no record when closed), red the ended processes (r
# relaunches one, as a pane).
test_bar_counters_launch() {
  local c r line
  "$BACKMUX_TEST_BIN" config set bar-layout 'L:counters,chat,info,windows,zones;R:records,move,lock,slide,equal,help,stats,clock' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name base -- sh -c 'echo BASE-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" server -w --name srv -- sh -c 'i=0; while :; do i=$((i+1)); echo "SRV-$i"; sleep 1; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name gone1 -- sh -c 'echo GONE1-RAN; exec cat' mark-gone1 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" end gone1 >/dev/null 2>&1 || return 1
  start_term term base 120 30 || return 1
  # a second pane puts the bar up
  "$BACKMUX_TEST_BIN" detach --name side -- sh -c 'echo SIDE-UP; exec cat' mark-side >/dev/null || return 1
  add_pane term mark-side w1B || return 1
  "$BACKMUX_TEST_BIN" wait term --match ' Info ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  line=$("$BACKMUX_TEST_BIN" screenshot term | tail -1)
  read -r c r < <(screen_pos term 'Records   Move') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$c,$r" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Record Manager' --timeout 5000 || return 1
  [ "$(screen_pos term 'Records   Move')" = "$c $r" ] || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$c,$r" || return 1
  wait_gone term 'Record Manager' || return 1
  # blue: the second counter
  c=$(printf '%s\n' "$line" | python3 -c 'import sys; l=sys.stdin.read(); i=l.index("]"); print(l.index("[", i))')
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),29" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Enter Open output' --timeout 5000 >/dev/null || { echo "the blue counter did not select a process without a terminal" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '[┤┥] srv-log [├┝]' --timeout 8000 >/dev/null || { echo "the log did not open in a pane" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex 'SRV-[0-9]' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # red: the third counter - r relaunches the ended process, as a pane
  line=$("$BACKMUX_TEST_BIN" screenshot term | tail -1)
  c=$(printf '%s\n' "$line" | python3 -c 'import sys; l=sys.stdin.read(); i=l.index("]"); j=l.index("]", i + 1); print(l.index("[", j))')
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),29" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Enter Launch' --timeout 5000 >/dev/null || { echo "the red counter did not select an ended process" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  for r in $(seq 1 10); do "$BACKMUX_TEST_BIN" screenshot term | grep '  in ' | grep -q 'mark-gone1' && break; "$BACKMUX_TEST_BIN" send term -k Down; sleep 0.1; done
  "$BACKMUX_TEST_BIN" send term r || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '[┤┥] gone1 [├┝]' --timeout 8000 >/dev/null || { echo "the ended process did not come back as a pane" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  out_has 'Running .* gone1$' "$BACKMUX_TEST_BIN" list || { echo "gone1 is not running again" >&2; return 1; }
  # the viewer leaves no record once it is closed
  "$BACKMUX_TEST_BIN" end srv-log >/dev/null 2>&1 || true
  for r in $(seq 1 30); do out_has ' srv-log$' "$BACKMUX_TEST_BIN" list all -a || break; sleep 0.1; done
  if out_has ' srv-log$' "$BACKMUX_TEST_BIN" list all -a; then echo "the viewer left a record" >&2; return 1; fi
  # A new viewer must leave an unrelated process with its preferred name alone.
  wait_gone term 'srv-log' || return 1
  "$BACKMUX_TEST_BIN" detach --name srv-log -- sh -c 'echo HELD-NAME; exec cat' >/dev/null || return 1
  line=$("$BACKMUX_TEST_BIN" screenshot term | tail -1)
  c=$(printf '%s\n' "$line" | python3 -c 'import sys; l=sys.stdin.read(); print(l.index("[", l.index("]")))')
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),29" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Enter Open output' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'SRV-[0-9]' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  out_has 'HELD-NAME' "$BACKMUX_TEST_BIN" screenshot srv-log || return 1
  "$BACKMUX_TEST_BIN" end srv-log >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" end base side srv gone1 term >/dev/null 2>&1 || true
}

# The slide: with slide on, the view moving to the next window passes
# through frames between the two (X1 part of the way across), then settles
# where it goes. Wait for a frame with the label away from the left edge.
test_slide_shows_frames_between() {
  "$BACKMUX_TEST_BIN" config set slide on >/dev/null || return 1
  export BACKMUX_TEST_SLIDE_MS=400
  "$BACKMUX_TEST_BIN" detach --name l1 -- sh -c 'echo L1-UP; exec cat' >/dev/null || return 1
  start_term term l1 100 20 || { "$BACKMUX_TEST_BIN" logs term 2>&1 | tail -c 600 | cat -v >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --name x1 -- sh -c 'echo X1-UP; exec cat' mark-x1 >/dev/null || return 1
  add_pane term mark-x1 w2A || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 1 || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '^L1-UP' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 2 || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '^.+(│|┃)X1-UP' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '^X1-UP' --timeout 5000 || return 1
  [ "$(mux_viewport)" = "2 0" ] || { echo "the slide did not settle on window 2: $(mux_viewport)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end l1 x1 term >/dev/null 2>&1 || true
}

# A pane's label is a target for every verb: 1B is the process at 1B on
# the terminal showing panes, and 2 the only pane of window 2. A bare
# window number for a split window asks for the quad. A label that is also
# a process's name is refused, not guessed; with no terminal showing panes,
# the word is just a word.
test_places_name_panes_for_every_verb() {
  local rc
  "$BACKMUX_TEST_BIN" detach --name pa -- sh -c 'echo PA-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name pb -- sh -c 'echo PB-UP; exec cat' mark-pb >/dev/null || return 1
  start_term term pa 120 30 || return 1
  add_pane term mark-pb w1B || return 1
  out_has 'PB-UP' "$BACKMUX_TEST_BIN" screenshot w1B || { echo "screenshot w1B did not reach pb" >&2; return 1; }
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg w1b 'to the place' >/dev/null 2>&1 || { echo "msg w1b failed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait pb --match 'to the place' --timeout 5000 >/dev/null || { echo "msg 1b did not reach pb" >&2; return 1; }
  # a bare window number names a pane only while it is alone in its window
  rc=0; "$BACKMUX_TEST_BIN" screenshot w1 >/dev/null 2>"$TEST_ROOT/win.err" || rc=$?
  [ "$rc" -ne 0 ] && grep -q 'w1 has more than one process: say 1A, 1B, 1C or 1D' "$TEST_ROOT/win.err" || { echo "screenshot w1 on a split window did not ask for the quad (rc=$rc)" >&2; cat "$TEST_ROOT/win.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" swap pb w2A >/dev/null 2>&1 || return 1
  out_has 'PB-UP' "$BACKMUX_TEST_BIN" screenshot w2 || { echo "screenshot w2 did not reach pb, alone in window 2" >&2; return 1; }
  out_has 'PA-UP' "$BACKMUX_TEST_BIN" screenshot w1 || { echo "screenshot w1 did not reach pa, alone in window 1" >&2; return 1; }
  # a process named like a label: refused
  "$BACKMUX_TEST_BIN" detach --name w1a -- sh -c 'exec cat' >/dev/null || return 1
  rc=0; "$BACKMUX_TEST_BIN" info w1a >/dev/null 2>"$TEST_ROOT/amb.err" || rc=$?
  [ "$rc" -eq 6 ] && grep -q "both pane 1A (pa)" "$TEST_ROOT/amb.err" || { echo "a label and a name alike were not refused (rc=$rc)" >&2; cat "$TEST_ROOT/amb.err" >&2; return 1; }
  # no terminal showing panes: w1a is the process named w1a
  "$BACKMUX_TEST_BIN" end term >/dev/null 2>&1 || true
  for rc in $(seq 1 30); do [ -z "$(mux_slots)" ] && break; sleep 0.1; done
  out_has '^name: *w1a$' "$BACKMUX_TEST_BIN" info w1a || { echo "with no panes shown, w1a is not the process w1a" >&2; "$BACKMUX_TEST_BIN" info w1a >&2; return 1; }
  "$BACKMUX_TEST_BIN" end pa pb w1a >/dev/null 2>&1 || true
}

# The map (docs/map-spec.md): a pane has a home quad and is moved a quad at
# a time. Ctrl-Alt-arrows move the active pane, and a pane in the way trades
# homes with it. With a saved layout, a pane that was only passed over goes
# back to its saved home when the moving pane leaves it. Arrows with Shift
# held are not Backmux's. Ctrl-Space m moves with plain arrows. A label
# (window, quad) names a pane for every verb. The Record Manager selects
# a visible process without changing its home.
test_map_moves_and_zones() {
  local i k
  for i in 1 2 3; do "$BACKMUX_TEST_BIN" detach --name "m$i" -- sh -c "echo M$i-UP; exec cat" "mark-m$i" >/dev/null || return 1; done
  start_term term m1 120 30 || return 1
  add_pane term mark-m2 || return 1
  add_pane term mark-m3 || return 1
  arrange_panes term m2 w1B m3 w1C || return 1
  [ "$(mux_slots)" = "11A:m1 11B:m2 11C:m3 " ] || { echo "slots: $(mux_slots)" >&2; return 1; }
  # Alt-Right to the right pane, and again at the screen's edge: the view
  # moves one quad, half way into empty window 2, and m2 (quads B and D)
  # fills the screen. Once more: all of window 2, which says it has no
  # panes. Alt-Left twice comes back (m2, then m1), Alt-Right selects m2.
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "1 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "1 0" ] || { echo "Alt-Right at the screen's edge did not move the view one quad: $(mux_viewport)" >&2; return 1; }
  for i in $(seq 1 50); do [ "$("$BACKMUX_TEST_BIN" screenshot m2 --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["cols"])')" = 120 ] && break; sleep 0.1; done
  [ "$i" -lt 50 ] && ! out_has 'No processes here' "$BACKMUX_TEST_BIN" screenshot term || { echo "m2 does not fill the screen half way into empty window 2" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'No processes here' --timeout 5000 >/dev/null || { echo "the empty window does not say it has no panes" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  for k in M-Left M-Left M-Right; do "$BACKMUX_TEST_BIN" send term -k "$k" || return 1; sleep 0.3; done
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "0 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "0 0" ] || { echo "Alt-Left did not bring the view back: $(mux_viewport)" >&2; return 1; }
  # Select m1 from m2. Both processes must keep their homes.
  "$BACKMUX_TEST_BIN" send term -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'm1 +cat +Pane 1A' --timeout 5000 >/dev/null || { echo "the Record Manager does not show a pane's label" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --text /m1 -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'mark-m1' --timeout 5000 || return 1
  out_has 'Enter Select pane' "$BACKMUX_TEST_BIN" screenshot term || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  wait_gone term 'Record Manager' || return 1
  [ "$(mux_slots)" = "11A:m1 11B:m2 11C:m3 " ] || { echo "Selecting a visible pane changed its home: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term to-m1 --enter || return 1
  "$BACKMUX_TEST_BIN" wait m1 --match 'to-m1' --timeout 5000 >/dev/null || { echo "The selected process did not receive input." >&2; return 1; }
  # the prefix and arrows select until another key: Down to m3, and the text goes to m3
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Down || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term to-m3 --enter || return 1
  "$BACKMUX_TEST_BIN" wait m3 --match 'to-m3' --timeout 5000 >/dev/null || { echo "the prefix and Down did not select m3, or the next key did not reach it" >&2; return 1; }
  # nothing saved: the active pane (m3, at 11C) trades with each pane in its way
  "$BACKMUX_TEST_BIN" send term $'\033[1;7A' || return 1
  for i in $(seq 1 30); do [ "$(mux_slots)" = "11A:m3 11B:m2 11C:m1 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:m3 11B:m2 11C:m1 " ] || { echo "Ctrl-Alt-Up did not trade with 11A: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term $'\033[1;7C' || return 1
  for i in $(seq 1 30); do [ "$(mux_slots)" = "11A:m2 11B:m3 11C:m1 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:m2 11B:m3 11C:m1 " ] || { echo "Ctrl-Alt-Right did not trade with 11B: $(mux_slots)" >&2; return 1; }
  # saved: m2 belongs at 11A. m3 goes left over it, then down: m2 was only
  # passed over, so it is back at 11A, and m1 - where m3 stopped - has traded
  "$BACKMUX_TEST_BIN" layout save map1 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term $'\033[1;7D' || return 1
  for i in $(seq 1 30); do [ "$(mux_slots)" = "11A:m3 11B:m2 11C:m1 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:m3 11B:m2 11C:m1 " ] || { echo "Ctrl-Alt-Left: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term $'\033[1;7B' || return 1
  for i in $(seq 1 30); do [ "$(mux_slots)" = "11A:m2 11B:m1 11C:m3 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:m2 11B:m1 11C:m3 " ] || { echo "the pane passed over did not go back to its saved home: $(mux_slots)" >&2; return 1; }
  # arrows with Shift held are not Backmux's: no zone step, no move
  "$BACKMUX_TEST_BIN" send term $'\033[1;4C' $'\033[1;8B' || return 1
  sleep 0.4
  [ "$(mux_viewport)" = "0 0" ] && [ "$(mux_slots)" = "11A:m2 11B:m1 11C:m3 " ] || { echo "a Shift-arrow moved the view or a pane: $(mux_viewport) $(mux_slots)" >&2; return 1; }
  # Ctrl-Space m: plain arrows move the active pane (m3) until Enter; its
  # label names it for a verb
  "$BACKMUX_TEST_BIN" send term -k C-Space -k m -k Right || return 1
  for i in $(seq 1 30); do mux_slots | grep -q '11D:m3' && break; sleep 0.1; done
  mux_slots | grep -q '11D:m3' || { echo "Ctrl-Space m then Right did not move m3 to 11D: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter -k Left || return 1
  sleep 0.4
  mux_slots | grep -q '11D:m3' || { echo "Enter did not end moving: $(mux_slots)" >&2; return 1; }
  out_has 'M3-UP' "$BACKMUX_TEST_BIN" screenshot w1D || { echo "screenshot w1D did not reach m3" >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm map1 2>/dev/null || true
  "$BACKMUX_TEST_BIN" end m1 m2 m3 term >/dev/null 2>&1 || true
}

# Bare backmux on a terminal shows panes there (shell when start=shell).
# Inside the terminal, and with no terminal, it prints help.
test_bare_backmux_opens_the_workspace() {
  local out names
  "$BACKMUX_TEST_BIN" config set start shell >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 28 --name bterm -- env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_PARENT SHELL=/bin/sh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send bterm "\"$BACKMUX_TEST_REAL_BIN\"" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait bterm --match '  ≡  ' --timeout 5000 >/dev/null || { echo "bare backmux did not open the terminal" >&2; "$BACKMUX_TEST_BIN" screenshot bterm >&2; return 1; }
  out_has '^  ≡  ⠁⠀ ⠁⠀' "$BACKMUX_TEST_BIN" screenshot bterm || { echo "no bar" >&2; "$BACKMUX_TEST_BIN" screenshot bterm >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot bterm | grep -q 'chat ->'; then echo "bare backmux opened chat over the shell" >&2; "$BACKMUX_TEST_BIN" screenshot bterm >&2; return 1; fi
  # inside it: help, not panes inside a pane
  "$BACKMUX_TEST_BIN" send bterm "\"$BACKMUX_TEST_REAL_BIN\"" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait bterm --match 'FIND HELP' --timeout 5000 >/dev/null || { echo "inside the terminal, bare backmux did not print help" >&2; "$BACKMUX_TEST_BIN" screenshot bterm >&2; return 1; }
  # no terminal: help
  out=$(env -u BACKMUX_ID -u BACKMUX_NAME BACKMUX_TEST_HELP_READER=person "$BACKMUX_TEST_BIN" </dev/null) || return 1
  [[ $out == *"LAUNCH PROGRAMS"* ]] || { echo "with no terminal, bare backmux did not print help" >&2; return 1; }
  names=$("$BACKMUX_TEST_BIN" list | awk 'NR>1{print $NF}' | tr '\n' ' ')
  # shellcheck disable=SC2086
  "$BACKMUX_TEST_BIN" end $names >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" config unset start >/dev/null 2>&1 || true
}

# A running terminal can start a new pane after its executable is replaced.
# The notice fits the executable path when the terminal is wide enough.
test_new_terminal_after_reinstall() {
  local i names bin
  mkdir -p "$TEST_ROOT/inst" && chmod 755 "$TEST_ROOT/inst" || return 1
  bin=$(cd "$TEST_ROOT/inst" && pwd -P) || return 1
  bin="$bin/backmux"
  install -m 755 "$BACKMUX_TEST_REAL_BIN" "$bin" || return 1
  "$BACKMUX_TEST_BIN" detach --size 360 28 --name rterm -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send rterm "\"$bin\" shell --name rs1 /bin/sh" -k Enter || return 1
  wait_call rs1 || return 1
  "$BACKMUX_TEST_BIN" wait rterm --match '  ≡  ' --timeout 5000 >/dev/null || return 1
  # install unlinks the file it replaces: the running shell's file has no name
  # from here on. First a file that is no program, then the build again.
  printf 'not a program\n' >"$TEST_ROOT/junk" && install -m 755 "$TEST_ROOT/junk" "$bin" || return 1
  "$BACKMUX_TEST_BIN" send rterm -k C-Space -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rterm --match "cannot start a terminal: cannot run $bin: Exec format error" --timeout 5000 >/dev/null ||
    { echo "the notice does not say what could not be run, and why" >&2; "$BACKMUX_TEST_BIN" screenshot rterm >&2; return 1; }
  install -m 755 "$BACKMUX_TEST_REAL_BIN" "$bin" || return 1
  "$BACKMUX_TEST_BIN" send rterm -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do out_has ' 11D:' mux_slots && break; sleep 0.1; done
  out_has '^11A:rs1 11D:[a-z0-9_-]' mux_slots || { echo "no new pane once the binary was replaced: $(mux_slots)" >&2; "$BACKMUX_TEST_BIN" screenshot rterm >&2; return 1; }
  names=$(mux_slots | tr ' ' '\n' | sed -n 's/^11D://p')
  "$BACKMUX_TEST_BIN" end "$names" rs1 rterm >/dev/null 2>&1 || true
}

# Tab moves between search and the list. Enter confirms the highlighted agent.
test_chat_picker_assist_and_first_tab() {
  fake_harness gemini || return 1
  "$BACKMUX_TEST_BIN" detach --name g1 -- "$TEST_ROOT/bin/gemini" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name g2 -- "$TEST_ROOT/bin/gemini" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name plainapp -- sh -c 'echo PLAIN-UP; exec cat' >/dev/null || return 1
  start_term term plainapp 110 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Select recipient' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --match 'g2  Gemini CLI' --timeout 5000 >/dev/null || { echo "the agents are not listed" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-s || return 1
  "$BACKMUX_TEST_BIN" wait term --match '[x] Assist' --timeout 5000 >/dev/null || { echo "Ctrl-S did not tick Assist in the picker" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  out_has 'Select recipient' "$BACKMUX_TEST_BIN" screenshot term || { echo "Ctrl-S closed the picker" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Down -k Tab || return 1
  chat_expect_text term 'Tab List' || return 1
  chat_expect_text term '▸ g2  Gemini CLI' || return 1
  "$BACKMUX_TEST_BIN" send term -k Tab || return 1
  chat_expect_text term 'Tab Search' || return 1
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  chat_expect_text term 'chat -> g2 · Gemini CLI' || return 1
  chat_expect_text term '[x] Assist' || return 1
  "$BACKMUX_TEST_BIN" end g1 g2 plainapp term >/dev/null 2>&1 || true
}

# Only a pane the move itself pushed off its saved home goes back: p1, moved
# away on purpose after the save, stays put when p3 passes its saved home.
test_map_move_leaves_a_pane_moved_on_purpose() {
  local i
  for i in 1 2 3; do "$BACKMUX_TEST_BIN" detach --name "p$i" -- sh -c "echo P$i-UP; exec cat" "mark-p$i" >/dev/null || return 1; done
  start_term term p1 120 30 || return 1
  add_pane term mark-p2 || return 1
  add_pane term mark-p3 || return 1
  arrange_panes term p2 w1B p3 w1C || return 1
  "$BACKMUX_TEST_BIN" layout save keep1 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" swap p1 w3A 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term $'\033[1;7A' || return 1
  for i in $(seq 1 30); do mux_slots | grep -q '11A:p3' && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" send term $'\033[1;7C' || return 1
  for i in $(seq 1 30); do [ "$(mux_slots)" = "11A:p2 11B:p3 13A:p1 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:p2 11B:p3 13A:p1 " ] || { echo "a pane moved on purpose was pulled back: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm keep1 2>/dev/null || true
  "$BACKMUX_TEST_BIN" end p1 p2 p3 term >/dev/null 2>&1 || true
}
# Dragging the divider between two panes changes the ratios of the columns
# on each side, in this view (mux_adjust.c): selecting a pane keeps it,
# Ctrl-Space = shows the grid and back, a layout saves it, and two presses
# on the divider even it out again.
test_dragging_a_line_is_kept() {
  local width='import json,sys; print(json.load(sys.stdin)["cols"])' f="$HOME/.config/backmux/layouts/dlk"
  "$BACKMUX_TEST_BIN" config set bar-layout 'L:counters,chat,info,windows,zones;R:records,move,lock,slide,equal,help,stats,clock' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 80 12 --name dl -- /bin/sh >/dev/null || return 1
  start_term dlterm dl 100 30 || return 1
  "$BACKMUX_TEST_BIN" send dlterm -k C-Space -k Enter || return 1
  wait_for_cols() { local i; for i in $(seq 1 50); do [ "$("$BACKMUX_TEST_BIN" screenshot dl --json | python3 -c "$width")" = "$1" ] && return 0; sleep 0.1; done; return 1; }
  wait_for_cols 49 || { echo "two panes did not split the screen in the middle" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dlterm --text $'\033[<0;50;6M\033[<32;60;6M\033[<32;71;6M\033[<0;71;6m' || return 1
  wait_for_cols 70 || { echo "dragging the line did not resize the pane" >&2; "$BACKMUX_TEST_BIN" screenshot dlterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dlterm --text $'\033[1;3D' || return 1 # selecting the other pane keeps it
  sleep 0.3; wait_for_cols 70 || { echo "selecting a pane ended the adjustment" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dlterm -k C-Space -k = || return 1
  wait_for_cols 49 || { echo "Ctrl-Space = did not show the grid" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dlterm -k C-Space -k = || return 1
  wait_for_cols 70 || { echo "Ctrl-Space = again did not show the divider positions" >&2; return 1; }
  local col row
  read -r col row < <(screen_pos dlterm ' =   ? ') || return 1
  "$BACKMUX_TEST_BIN" send dlterm --mouse "click,$((col+1)),$row" || return 1
  "$BACKMUX_TEST_BIN" wait dlterm --match 'Equal splits' --timeout 4000 || return 1
  wait_for_cols 49 || return 1
  "$BACKMUX_TEST_BIN" send dlterm --mouse "click,$((col+1)),$row" || return 1
  "$BACKMUX_TEST_BIN" wait dlterm --match 'Custom splits' --timeout 4000 || return 1
  wait_for_cols 70 || return 1
  "$BACKMUX_TEST_BIN" layout save dlk >/dev/null 2>&1 || return 1
  grep -q '^split 0 0 2 2 cols ' "$f" || { echo "the layout did not save the view's ratios" >&2; cat "$f" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dlterm --text $'\033[<0;71;6M\033[<0;71;6m\033[<0;71;6M\033[<0;71;6m' || return 1
  wait_for_cols 49 || { echo "two presses on the line did not even it out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end dlterm dl >/dev/null 2>&1 || true
}

test_name_bar_and_foreground_program() {
  local b="$BACKMUX_TEST_BIN"
  "$b" -dt --name fgterm --size 120 32 -- "$BACKMUX_TEST_REAL_BIN" shell --name fgsh bash --norc || return 1
  "$b" wait fgterm --match '┥ fgsh ┝' --timeout 5000 || return 1
  "$b" send fgterm -k C-Space -k w || return 1
  "$b" wait fgterm --match ' bash ' --timeout 5000 || return 1
  "$b" send fgsh 'sleep 30' --enter || return 1
  "$b" wait fgterm --regex '┃ +sleep ' --timeout 8000 || return 1
  "$b" screenshot fgterm | head -1 | grep -q '┥ fgsh ┝━*\[x\]━' || return 1
  "$b" send fgsh -k C-c || return 1
  "$b" wait fgterm --regex '┃ +bash ' --timeout 8000 || return 1
  "$b" send fgsh 'exec cat' --enter || return 1
  "$b" wait fgterm --regex '┃ +cat ' --timeout 8000 || return 1
  "$BACKMUX_TEST_BIN" end fgterm fgsh >/dev/null 2>&1 || true
}

# Send SGR mouse events to the divider and check the broker and interface.
test_bash_divider_reflow() {
  local b="$BACKMUX_TEST_BIN" before
  "$b" -dt --name dragview --size 100 24 -- "$BACKMUX_TEST_REAL_BIN" shell --name dragsh bash --norc >/dev/null || return 1
  "$b" wait dragview --match dragsh --timeout 5000 || return 1
  "$b" send dragview -k C-Space -k Enter || return 1
  "$b" wait dragview --regex '[┲┱]' --timeout 5000 || return 1
  "$b" send dragsh 'PS1="dragtest$ "; clear; for i in {01..17}; do echo "$i-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"; done' --enter || return 1
  "$b" wait dragview --match 17-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 --timeout 5000 || return 1
  "$b" wait dragsh --idle 150 --timeout 5000 || return 1
  before=$("$b" screenshot dragsh) || return 1
  "$b" send dragview --text $'\033[<0;50;6M\033[<32;23;6M\033[<0;23;6m' || return 1
  "$b" wait dragview --regex '17-ABCDEFGHIJKLMNOPQRS[│┃]' --timeout 5000 || return 1
  "$b" wait dragsh --regex '^TUVWXYZ0123456789$' --timeout 5000 || return 1
  "$b" send dragview --text $'\033[<0;23;6M\033[<32;16;6M\033[<0;16;6m' || return 1
  "$b" wait dragview --regex '17-ABCDEFGHIJKL[│┃]' --timeout 5000 || return 1
  "$b" send dragview --text $'\033[<0;16;6M\033[<32;50;6M\033[<0;50;6m' || return 1
  "$b" wait dragview --match 01-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 --timeout 5000 || return 1
  "$b" wait dragsh --idle 150 --timeout 5000 || return 1
  [ "$before" = "$("$b" screenshot dragsh)" ] || { "$b" screenshot dragsh >&2; return 1; }
  "$b" send dragsh 'echo in-progress-1234567890ABCDEFGHijklmnopqrstuvwxyz' || return 1
  "$b" wait dragview --match mnopqrstuvwxyz --timeout 5000 || return 1
  "$b" send dragview --text $'\033[<0;50;6M\033[<32;23;6M\033[<0;23;6m' || return 1
  "$b" wait dragview --match 'ress-1234567890ABCDEFG' --timeout 5000 || return 1
  "$b" send dragview --text $'\033[<0;23;6M\033[<32;50;6M\033[<0;50;6m' || return 1
  "$b" wait dragview --match 01-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 --timeout 5000 || return 1
  "$b" send dragsh --enter || return 1
  "$b" wait dragsh --regex '^in-progress-1234567890ABCDEFGHijklmnopqrstuvwxyz$' --timeout 5000 || return 1
  out_has '^17-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789$' "$b" screenshot dragsh || return 1
  "$b" end dragview dragsh >/dev/null 2>&1 || true
}

# A rejected mouse event must not wait for output or mask status 9.
test_send_mouse_off_is_reported() {
  local b="$BACKMUX_TEST_BIN" rc seq err="$TEST_ROOT/mouse.err"
  "$b" -dt --name nomouse -- /bin/sh -c 'stty -echo; echo ready; exec cat' >/dev/null || return 1
  "$b" wait nomouse --match ready --timeout 5000 || return 1
  rc=0
  seq=$("$b" send nomouse --mouse click,3,1 --seq --wait 500 --timeout 100 2>"$err") || rc=$?
  [ "$rc" -eq 9 ] && [[ "$seq" =~ ^[0-9]+$ ]] || { cat "$err" >&2; return 1; }
  grep -q 'mouse reporting off' "$err" || return 1
  if grep -q 'input sent' "$err"; then cat "$err" >&2; return 1; fi
  "$b" screenshot nomouse --json | grep -q '"last_mouse": {"row": 1, "col": 3}' || return 1
  rc=0
  "$b" send nomouse --text delivered --enter --mouse click,3,1 2>"$err" || rc=$?
  [ "$rc" -eq 9 ] || return 1
  "$b" wait nomouse --match delivered --timeout 5000 || return 1
  "$b" end nomouse >/dev/null 2>&1 || true
}

# An arbitrary registry ID and local SVG exercise discovery and the compositor
# without downloading an icon. A 16-row solid square fills 32 Braille columns.
test_registry_watermark() {
  local b="$BACKMUX_TEST_BIN" registry="$TEST_ROOT/wm.json" icon="$TEST_ROOT/wm.svg"
  printf '%s\n' '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><rect width="4" height="4"/></svg>' >"$icon"
  printf '{"agents":[{"id":"test-logo","icon":"file://%s"}]}\n' "$icon" >"$registry"
  printf '%s\n' '#!/bin/sh' 'stty raw -echo' 'printf "\033[2J\033[HREADY\n"' 'exec cat' >"$TEST_ROOT/test-logo"
  chmod +x "$TEST_ROOT/test-logo"
  "$b" -dt --name term --size 80 26 -e "BACKMUX_AGENT_REGISTRY_FILE=$registry" -- \
    "$BACKMUX_TEST_REAL_BIN" shell --name source "$TEST_ROOT/test-logo" || return 1
  "$b" wait term --match READY --timeout 5000 || return 1
  "$b" wait term --match '⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿' --timeout 5000 || { "$b" screenshot term --text >&2; return 1; }
  "$b" send term --text $'\033[13;37HREAD' || return 1
  "$b" wait term --match '⣿READ⣿' --timeout 5000 || return 1
  "$b" screenshot source --text >"$TEST_ROOT/raw.txt" || return 1
  grep -q READ "$TEST_ROOT/raw.txt" && ! grep -q ⣿ "$TEST_ROOT/raw.txt" || return 1
  "$b" resize term 24 8 || return 1
  "$b" wait term --match '⣿⣿⣿⣿⣿⣿⣿⣿' --timeout 5000 || return 1
  "$b" screenshot term --text >"$TEST_ROOT/compact.txt" || return 1
  ! grep -q '⣿⣿⣿⣿⣿⣿⣿⣿⣿' "$TEST_ROOT/compact.txt"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  BACKMUX_TEST_ONLY='^(test_grid_new_terminals|test_shell_is_the_persons_screen|test_chat_agents_only_and_assist|test_bar_counters_launch|test_slide_shows_frames_between|test_places_name_panes_for_every_verb|test_map_moves_and_zones|test_bare_backmux_opens_the_workspace|test_new_terminal_after_reinstall|test_chat_picker_assist_and_first_tab|test_map_move_leaves_a_pane_moved_on_purpose|test_dragging_a_line_is_kept|test_name_bar_and_foreground_program|test_bash_divider_reflow|test_send_mouse_off_is_reported|test_registry_watermark) ' exec bash "$(dirname "$0")/test_backmux.sh" "$@"
fi
