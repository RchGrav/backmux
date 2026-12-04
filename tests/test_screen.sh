# tests/test_screen.sh - the compositor's screen: the grid of windows and the
# view over it, new terminals and splits, backmux shell's own screen, chat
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
# closes help. Ctrl-Space 1-9
# shows a window. Ctrl-Space Enter opens your shell as the next pane.
test_grid_new_terminals_and_splits() {
  local i names c r
  for i in 1 2 3 4 5; do "$BACKMUX_TEST_BIN" detach --name "g$i" -- sh -c "echo G$i-UP; exec cat" "mark-g$i" >/dev/null || return 1; done
  start_term term g1 120 30 || return 1
  for i in 2 3 4 5; do pick_pane term "mark-g$i" || return 1; done
  arrange_panes term g2 1B g3 1C g4 1D g5 2A || return 1
  [ "$(mux_slots)" = "11A:g1 11B:g2 11C:g3 11D:g4 12A:g5 " ] || { echo "slots: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 1 || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "0 0" ] && break; sleep 0.1; done
  # g1, Alt-Right to g2, then past the edge: half a window along, g5 fitted
  # to the column in view
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "1 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "1 0" ] || { echo "Alt-Right did not slide half a window: $(mux_viewport)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex '┤ g2 ├.*┤ g5 ├' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term to-g5 --enter || return 1
  "$BACKMUX_TEST_BIN" wait g5 --match 'to-g5' --timeout 5000 >/dev/null || { echo "the pane that came in is not the active one" >&2; return 1; }
  # a click in g4, below g2, selects it
  read -r c r < <(screen_pos term '┤ g4 ├') || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$c,$((r + 2))" || return 1
  "$BACKMUX_TEST_BIN" send term to-g4 --enter || return 1
  "$BACKMUX_TEST_BIN" wait g4 --match 'to-g4' --timeout 5000 >/dev/null || { echo "a click did not select the pane" >&2; return 1; }
  # help shown: a click on g2 closes help and g4 stays active; ? on the bar closes help too
  "$BACKMUX_TEST_BIN" send term -k C-Space --text '?' && "$BACKMUX_TEST_BIN" wait term --match 'click closes' --timeout 5000 >/dev/null || return 1
  read -r c r < <(screen_pos term '┤ g2 ├') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$c,$((r + 2))" && wait_gone term 'click closes' || { echo "a click did not close help" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term still-g4 --enter || return 1
  "$BACKMUX_TEST_BIN" wait g4 --match 'still-g4' --timeout 5000 >/dev/null || { echo "a click that closed help selected a pane" >&2; return 1; }
  read -r c r < <(screen_pos term ' ? ') || { echo "no ? on the bar" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" && "$BACKMUX_TEST_BIN" wait term --match 'click closes' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" && wait_gone term 'click closes' || { echo "? on the bar did not close help" >&2; return 1; }
  # Enter: a new terminal (your shell) at the closest place to the active
  # pane (g4, at 11D) that is not directly beside a pane: 15A, diagonal to it
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do mux_slots | grep -q ' 15A:' && break; sleep 0.1; done
  mux_slots | grep -q ' 15A:' || { echo "no new terminal at 15A: $(mux_slots)" >&2; return 1; }
  names=$(mux_slots | tr ' ' '\n' | sed -n 's/^15A://p')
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
  "$BACKMUX_TEST_BIN" detach --size 120 28 --name sterm -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sterm 'echo BEFORE-LINE' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait sterm --regex '^BEFORE-LINE$' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sterm "\"$BACKMUX_TEST_REAL_BIN\" shell --name sh1 /bin/sh; echo SHELL-LEFT" -k Enter || return 1
  wait_call sh1 || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'chat ->' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek sterm | grep -q 'BEFORE-LINE'; then echo "the shell did not start on a clear screen" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; fi
  out_has '"alt_screen": true' "$BACKMUX_TEST_BIN" peek sterm --json || { echo "the shell is not on the alternate screen" >&2; return 1; }
  out_has '^─ 11A ─.*┤ sh1 ├' "$BACKMUX_TEST_BIN" peek sterm || { echo "no name bar" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  out_has '^ \[[0-9]*\] \[[0-9]*\] \[[0-9]*\] .* Info ' "$BACKMUX_TEST_BIN" peek sterm || { echo "no bar" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  # the keyboard is the shell's
  "$BACKMUX_TEST_BIN" send sterm 'echo TYPED-IN-SHELL' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'TYPED-IN-SHELL' --timeout 5000 >/dev/null || { echo "keys did not reach the shell" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  # Esc puts chat away once it has the keyboard; the name on the bar brings it back
  put_chat_away sterm || return 1
  read -r c r < <(screen_pos sterm "$(chat_name_on_bar sterm)") || { echo "no name on the bar" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm --mouse "click,$((c + 1)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'chat ->' --timeout 5000 >/dev/null || { echo "the name on the bar did not open chat" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm --mouse "click,$((c + 1)),$r" || return 1
  wait_gone sterm 'chat ->' || { echo "the name on the bar did not put chat away" >&2; return 1; }
  # the bar hides and comes back
  "$BACKMUX_TEST_BIN" send sterm -k C-Space -k f || return 1
  wait_gone sterm ' Info ' || { echo "f did not hide the bar" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm -k C-Space -k f || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match ' Info ' --timeout 5000 >/dev/null || return 1
  # the keys, framed
  "$BACKMUX_TEST_BIN" send sterm -k C-Space --text '?' || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'Keys after Ctrl-Space' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  out_has '╭' "$BACKMUX_TEST_BIN" peek sterm || { echo "the keys are not framed" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm -k Escape || return 1
  wait_gone sterm 'Keys after' || return 1
  # exit gives the person's screen back as it was: no pane's last screen printed on it
  "$BACKMUX_TEST_BIN" send sterm 'exit' -k Enter && "$BACKMUX_TEST_BIN" wait sterm --regex '^SHELL-LEFT$' --timeout 8000 >/dev/null || { echo "the shell did not end" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  out_has '^BEFORE-LINE$' "$BACKMUX_TEST_BIN" peek sterm && ! "$BACKMUX_TEST_BIN" peek sterm | grep -q 'TYPED-IN-SHELL' || { echo "the person's screen did not come back as it was" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" end sh1 sterm >/dev/null 2>&1 || true
}

# The person's chat name, as the bar shows it (its first button after the counters).
chat_name_on_bar() {
  "$BACKMUX_TEST_BIN" peek "$1" | tail -1 | sed -n 's/^ \[[0-9]*\] \[[0-9]*\] \[[0-9]*\]  \([a-z0-9_-]*\) .*/\1/p'
}

# Chat lists only agent harnesses: one backmux knows by name, and one the
# person named with --agent - remembered in the config, so it is an agent
# from then on. A plain program is not listed. With Assist ticked, the
# message asks the agent to look at the app on screen with backmux peek and
# to answer with backmux msg.
test_chat_agents_only_and_assist() {
  local me
  fake_harness gemini || return 1
  fake_harness mybot || return 1
  "$BACKMUX_TEST_BIN" detach --name g1 -- "$TEST_ROOT/bin/gemini" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" --agent -dt --name b1 -- "$TEST_ROOT/bin/mybot" >"$TEST_ROOT/agent.out" 2>"$TEST_ROOT/agent.err" || return 1
  grep -q 'mybot is an agent from now on' "$TEST_ROOT/agent.err" || { cat "$TEST_ROOT/agent.err" >&2; return 1; }
  out_has '^mybot$' "$BACKMUX_TEST_BIN" config get agents || { echo "--agent did not remember mybot" >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --name plainapp -- sh -c 'echo PLAIN-UP; exec cat' >/dev/null || return 1
  start_term term plainapp 110 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Select recipient' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex 'b1 +mybot' --timeout 5000 >/dev/null || { echo "the --agent harness is not listed" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has 'g1  gemini' "$BACKMUX_TEST_BIN" peek term || { echo "a known harness is not listed" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek term | grep -q 'plainapp\|  term '; then echo "a program that is no agent is listed" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; fi
  me=$("$BACKMUX_TEST_BIN" peek term | grep -o '[a-z0-9_-]* chat -> ' | head -1 | cut -d' ' -f1)
  "$BACKMUX_TEST_BIN" send term --text g1 -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'chat -> g1 · gemini' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # Assist: Ctrl-S ticks the box; the text goes first, then the request
  "$BACKMUX_TEST_BIN" send term -k C-s || return 1
  "$BACKMUX_TEST_BIN" wait term --match '[x] Assist' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 'the menu is wrong' --enter || return 1
  "$BACKMUX_TEST_BIN" wait g1 --regex "typed:\\[msg from $me; reply: backmux msg $me \"\\.\\.\\.\"\\] the menu is wrong +The user is seeking assistance" --timeout 5000 >/dev/null ||
    { echo "the Assist request did not arrive" >&2; "$BACKMUX_TEST_BIN" peek g1 >&2; return 1; }
  out_has 'backmux peek plainapp --image /tmp/backmux-plainapp.png --cursor-ring' "$BACKMUX_TEST_BIN" logs g1 || { echo "Assist did not name the app on screen" >&2; "$BACKMUX_TEST_BIN" logs g1 >&2; return 1; }
  out_has "backmux msg $me \"Your response\"" "$BACKMUX_TEST_BIN" logs g1 || { echo "Assist did not say how to answer" >&2; return 1; }
  out_has '\[Assist request included\]' "$BACKMUX_TEST_BIN" peek term || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek term | grep -q '\[x\] Assist'; then echo "the box stayed ticked" >&2; return 1; fi
  # an agent that ends leaves chat: its conversation closes to the list, and
  # it is not listed (nor once deleted)
  "$BACKMUX_TEST_BIN" end g1 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Select recipient' --timeout 8000 >/dev/null || { echo "the ended agent's conversation stayed open" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  wait_gone term 'g1  gemini' || { echo "an ended agent is still listed" >&2; return 1; }
  out_has 'b1  mybot' "$BACKMUX_TEST_BIN" peek term || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete g1 >/dev/null 2>&1 || return 1
  sleep 1.2
  if "$BACKMUX_TEST_BIN" peek term | grep -q 'g1'; then echo "a deleted agent shows in chat" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'chat ->' || return 1
  "$BACKMUX_TEST_BIN" end b1 plainapp term >/dev/null 2>&1 || true
}

# The bar's counters open the Record Manager at the first entry of their
# kind: blue the running processes without a terminal (Enter opens a
# server's log in a viewer pane named for it, which leaves no record when
# closed), red the ended processes (r relaunches one, as a pane).
test_bar_counters_launch() {
  local c r line
  "$BACKMUX_TEST_BIN" detach --name base -- sh -c 'echo BASE-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" server -w --name srv -- sh -c 'i=0; while :; do i=$((i+1)); echo "SRV-$i"; sleep 1; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name gone1 -- sh -c 'echo GONE1-RAN; exec cat' mark-gone1 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" end gone1 >/dev/null 2>&1 || return 1
  start_term term base 120 30 || return 1
  # a second pane puts the bar up
  "$BACKMUX_TEST_BIN" detach --name side -- sh -c 'echo SIDE-UP; exec cat' mark-side >/dev/null || return 1
  pick_pane term mark-side || return 1
  "$BACKMUX_TEST_BIN" wait term --match ' Info ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  line=$("$BACKMUX_TEST_BIN" peek term | tail -1)
  # blue: the second counter
  c=$(printf '%s\n' "$line" | python3 -c 'import sys; l=sys.stdin.read(); i=l.index("]"); print(l.index("[", i))')
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),29" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Enter Open output' --timeout 5000 >/dev/null || { echo "the blue counter did not select a process without a terminal" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match '┤ srv-log ├' --timeout 8000 >/dev/null || { echo "the log did not open in a pane" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex 'SRV-[0-9]' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # red: the third counter - r relaunches the ended process, as a pane
  line=$("$BACKMUX_TEST_BIN" peek term | tail -1)
  c=$(printf '%s\n' "$line" | python3 -c 'import sys; l=sys.stdin.read(); i=l.index("]"); j=l.index("]", i + 1); print(l.index("[", j))')
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),29" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Enter Launch' --timeout 5000 >/dev/null || { echo "the red counter did not select an ended process" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  for r in $(seq 1 10); do "$BACKMUX_TEST_BIN" peek term | grep -q 'mark-gone1' && break; "$BACKMUX_TEST_BIN" send term -k Down; sleep 0.1; done
  "$BACKMUX_TEST_BIN" send term r || return 1
  "$BACKMUX_TEST_BIN" wait term --match '┤ gone1 ├' --timeout 8000 >/dev/null || { echo "the ended process did not come back as a pane" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has 'Running .* gone1$' "$BACKMUX_TEST_BIN" list || { echo "gone1 is not running again" >&2; return 1; }
  # the viewer leaves no record once it is closed
  "$BACKMUX_TEST_BIN" end srv-log >/dev/null 2>&1 || true
  for r in $(seq 1 30); do out_has ' srv-log$' "$BACKMUX_TEST_BIN" list all -a || break; sleep 0.1; done
  if out_has ' srv-log$' "$BACKMUX_TEST_BIN" list all -a; then echo "the viewer left a record" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" end base side srv gone1 term >/dev/null 2>&1 || true
}

# The slide: with slide on, the view moving to the next window passes
# through frames between the two (X1 part of the way across), then settles
# where it goes. The test build's slide is slowed so a frame between is seen.
test_slide_shows_frames_between() {
  local i try seen=0 col
  "$BACKMUX_TEST_BIN" config set slide on >/dev/null || return 1
  export BACKMUX_TEST_SLIDE_MS=1200 # long enough to be seen on a busy machine (test builds only)
  "$BACKMUX_TEST_BIN" detach --name l1 -- sh -c 'echo L1-UP; exec cat' >/dev/null || return 1
  start_term term l1 100 20 || { "$BACKMUX_TEST_BIN" logs term 2>&1 | tail -c 600 | cat -v >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --name x1 -- sh -c 'echo X1-UP; exec cat' mark-x1 >/dev/null || return 1
  pick_pane term mark-x1 || return 1
  "$BACKMUX_TEST_BIN" swap x1 2A >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 1 || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "0 0" ] && break; sleep 0.1; done
  for try in 1 2 3; do
    "$BACKMUX_TEST_BIN" send term -k C-Space -k 2 || return 1
    for i in $(seq 1 12); do
      col=$(screen_pos term 'X1-UP' 2>/dev/null | cut -d' ' -f1 || true)
      if [ -n "$col" ] && [ "$col" -gt 0 ]; then seen=1; break; fi
      sleep 0.015
    done
    for i in $(seq 1 30); do [ "$(mux_viewport)" = "2 0" ] && break; sleep 0.1; done
    [ "$seen" -eq 1 ] && break
    "$BACKMUX_TEST_BIN" send term -k C-Space -k 1 || return 1
    sleep 0.4
  done
  [ "$seen" -eq 1 ] || { echo "no frame between the two windows was seen" >&2; return 1; }
  [ "$(mux_viewport)" = "2 0" ] || { echo "the slide did not settle on window 2: $(mux_viewport)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex '^X1-UP' --timeout 3000 >/dev/null || { echo "X1 is not at the left once settled" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end l1 x1 term >/dev/null 2>&1 || true
}

# Layouts: save keeps the base by name; after panes move, load puts them
# back. Loading never ends anything: a pane not in the layout is let go and
# runs on, and an ended member is started again. The bar shows the layout
# with * once panes moved. backmux shell opens with the default layout, its
# own shell joining it.
test_layouts_save_load_default() {
  local i f c r
  for i in 1 2 3; do "$BACKMUX_TEST_BIN" detach --name "y$i" -- sh -c "echo Y$i-UP; exec cat" "mark-y$i" >/dev/null && "$BACKMUX_TEST_BIN" save "y$i" >/dev/null || return 1; done
  start_term term y1 120 30 || return 1
  pick_pane term mark-y2 || return 1
  pick_pane term mark-y3 || return 1
  arrange_panes term y2 1B y3 1C || return 1
  "$BACKMUX_TEST_BIN" layout save work 2>/dev/null || return 1
  f="$HOME/.config/backmux/layouts/work"
  grep -Eq '^session 11A [0-9a-f]{64} y1$' "$f" || { echo "the layout does not hold y1 at 1A" >&2; cat "$f" >&2; return 1; }
  out_has '^ *1 *3 .* work$' "$BACKMUX_TEST_BIN" layout list || return 1
  # the prefix then s saves the screen into the slot, what backmux opens
  # with: no star on the bar until the screen changes again
  "$BACKMUX_TEST_BIN" send term -k C-Space -k s || return 1
  "$BACKMUX_TEST_BIN" wait term --match ' work ' --timeout 5000 >/dev/null || { echo "the bar does not name the layout, unstarred after s" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ -f "$HOME/.config/backmux/slot" ] || { echo "s did not write the slot" >&2; return 1; }
  "$BACKMUX_TEST_BIN" swap y1 y3 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait term --match ' work* ' --timeout 5000 >/dev/null || { echo "no * after panes moved" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # a pane not in the layout, and a member that ends
  "$BACKMUX_TEST_BIN" detach --name extra -- sh -c 'echo EXTRA-UP; exec cat' mark-extra >/dev/null || return 1
  pick_pane term mark-extra || return 1
  "$BACKMUX_TEST_BIN" end y2 >/dev/null 2>&1 || return 1
  for i in $(seq 1 30); do mux_slots | grep -q 'y2' || break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" layout load work 2>/dev/null || { echo "load failed" >&2; return 1; }
  for i in $(seq 1 50); do [ "$(mux_slots)" = "11A:y1 11B:y2 11C:y3 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:y1 11B:y2 11C:y3 " ] || { echo "load did not put the panes back: $(mux_slots)" >&2; return 1; }
  out_has 'Running .* extra$' "$BACKMUX_TEST_BIN" list || { echo "the pane not in the layout stopped" >&2; return 1; }
  out_has 'Running .* y2$' "$BACKMUX_TEST_BIN" list || { echo "the ended member was not started again" >&2; return 1; }
  # the default, and backmux shell opening with it
  "$BACKMUX_TEST_BIN" layout default work 2>/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" layout default)" = work ] || return 1
  "$BACKMUX_TEST_BIN" end term >/dev/null 2>&1 || true
  for i in $(seq 1 30); do [ -z "$(mux_slots)" ] && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name sterm -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 50); do mux_slots | grep -q 'myshell' && break; sleep 0.1; done
  mux_slots | grep -Eq '^11A:y1 11B:y2 11C:y3 12C:myshell $' || { echo "the shell did not open with its layout: $(mux_slots)" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  # Layout on the bar: the Record Manager, at the first layout
  read -r c r < <(screen_pos sterm ' Layout ') || { "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm --mouse "click,$((c + 2)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'Saved layout, opens with backmux shell' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm -k Escape || return 1
  "$BACKMUX_TEST_BIN" layout rm work 2>/dev/null || return 1
  [ ! -e "$f" ] || return 1
  "$BACKMUX_TEST_BIN" end y1 y2 y3 extra myshell sterm >/dev/null 2>&1 || true
}

# A place is a target for every verb: 1B is the process at 1B on the
# terminal showing panes. A place that is also a process's name is refused,
# not guessed; with no terminal showing panes, the word is just a word.
test_places_name_panes_for_every_verb() {
  local rc
  "$BACKMUX_TEST_BIN" detach --name pa -- sh -c 'echo PA-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name pb -- sh -c 'echo PB-UP; exec cat' mark-pb >/dev/null || return 1
  start_term term pa 120 30 || return 1
  pick_pane term mark-pb || return 1
  arrange_panes term pb 1B || return 1
  out_has 'PB-UP' "$BACKMUX_TEST_BIN" peek 1B || { echo "peek 1B did not reach pb" >&2; return 1; }
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg 1b 'to the place' >/dev/null 2>&1 || { echo "msg 1b failed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait pb --match 'to the place' --timeout 5000 >/dev/null || { echo "msg 1b did not reach pb" >&2; return 1; }
  # a process named like a place: refused
  "$BACKMUX_TEST_BIN" detach --name 1a -- sh -c 'exec cat' >/dev/null || return 1
  rc=0; "$BACKMUX_TEST_BIN" info 1a >/dev/null 2>"$TEST_ROOT/amb.err" || rc=$?
  [ "$rc" -eq 6 ] && grep -q "both place 1A (pa)" "$TEST_ROOT/amb.err" || { echo "a place and a name alike were not refused (rc=$rc)" >&2; cat "$TEST_ROOT/amb.err" >&2; return 1; }
  # no terminal showing panes: 1a is the process named 1a
  "$BACKMUX_TEST_BIN" end term >/dev/null 2>&1 || true
  for rc in $(seq 1 30); do [ -z "$(mux_slots)" ] && break; sleep 0.1; done
  out_has '^name: *1a$' "$BACKMUX_TEST_BIN" info 1a || { echo "with no panes shown, 1a is not the process 1a" >&2; "$BACKMUX_TEST_BIN" info 1a >&2; return 1; }
  "$BACKMUX_TEST_BIN" end pa pb 1a >/dev/null 2>&1 || true
}

# The map (docs/map-spec.md): a pane has a home place and is moved a place at
# a time. Ctrl-Alt-arrows move the active pane, and a pane in the way trades
# homes with it. With a saved layout, a pane that was only passed over goes
# back to its saved home when the moving pane leaves it. Arrows with Shift
# held are not Backmux's. Ctrl-Space m moves with plain arrows. An address
# (zone, window, letter) names a pane for every verb.
test_map_moves_and_zones() {
  local i
  for i in 1 2 3; do "$BACKMUX_TEST_BIN" detach --name "m$i" -- sh -c "echo M$i-UP; exec cat" "mark-m$i" >/dev/null || return 1; done
  start_term term m1 120 30 || return 1
  pick_pane term mark-m2 || return 1
  pick_pane term mark-m3 || return 1
  arrange_panes term m2 1B m3 1C || return 1
  [ "$(mux_slots)" = "11A:m1 11B:m2 11C:m3 " ] || { echo "slots: $(mux_slots)" >&2; return 1; }
  # Alt-Right to the right pane, and again at the screen's edge: nothing new
  # lies that way, so the view stays (the pane's own reach is not a reason)
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  sleep 0.4
  [ "$(mux_viewport)" = "0 0" ] || { echo "Alt-Right at the edge of a plain split moved the view: $(mux_viewport)" >&2; return 1; }
  # the Record Manager shows the place of a pane that is already here;
  # Enter selects that pane
  "$BACKMUX_TEST_BIN" send term -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'm1 +Pane 11A' --timeout 5000 >/dev/null || { echo "the Record Manager does not show a pane's place" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  for i in $(seq 1 10); do "$BACKMUX_TEST_BIN" peek term | grep -q 'mark-m1' && break; "$BACKMUX_TEST_BIN" send term -k Down; sleep 0.1; done
  out_has 'Enter Select pane' "$BACKMUX_TEST_BIN" peek term || { echo "the keys do not say Enter selects the pane" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  wait_gone term 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send term to-m1 --enter || return 1
  "$BACKMUX_TEST_BIN" wait m1 --match 'to-m1' --timeout 5000 >/dev/null || { echo "Enter in the Record Manager did not select the pane" >&2; return 1; }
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
  # Ctrl-Space m: plain arrows move the active pane (m3) until Enter; the
  # address names it for a verb
  "$BACKMUX_TEST_BIN" send term -k C-Space -k m -k Right || return 1
  for i in $(seq 1 30); do mux_slots | grep -q '11D:m3' && break; sleep 0.1; done
  mux_slots | grep -q '11D:m3' || { echo "Ctrl-Space m then Right did not move m3 to 11D: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter -k Left || return 1
  sleep 0.4
  mux_slots | grep -q '11D:m3' || { echo "Enter did not end moving: $(mux_slots)" >&2; return 1; }
  out_has 'M3-UP' "$BACKMUX_TEST_BIN" peek 11D || { echo "peek 11D did not reach m3" >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm map1 2>/dev/null || true
  "$BACKMUX_TEST_BIN" end m1 m2 m3 term >/dev/null 2>&1 || true
}

# Bare backmux on a terminal opens the workspace, as backmux shell does:
# typing a mux's name puts you in it. Inside the workspace, and wherever
# there is no terminal, it prints help, so nothing nests and a script or an
# agent still gets help.
test_bare_backmux_opens_the_workspace() {
  local out names
  "$BACKMUX_TEST_BIN" detach --size 120 28 --name bterm -- env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_PARENT SHELL=/bin/sh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send bterm "\"$BACKMUX_TEST_REAL_BIN\"" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait bterm --match 'chat ->' --timeout 5000 >/dev/null || { echo "bare backmux did not open the workspace" >&2; "$BACKMUX_TEST_BIN" peek bterm >&2; return 1; }
  out_has '^ \[[0-9]*\] \[[0-9]*\] \[[0-9]*\] .* Info ' "$BACKMUX_TEST_BIN" peek bterm || { echo "no bar" >&2; "$BACKMUX_TEST_BIN" peek bterm >&2; return 1; }
  put_chat_away bterm || return 1
  # inside it: help, not a workspace in a workspace
  "$BACKMUX_TEST_BIN" send bterm "\"$BACKMUX_TEST_REAL_BIN\"" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait bterm --match 'HELP AND REFERENCE' --timeout 5000 >/dev/null || { echo "inside the workspace, bare backmux did not print help" >&2; "$BACKMUX_TEST_BIN" peek bterm >&2; return 1; }
  # no terminal: help
  out=$(env -u BACKMUX_ID -u BACKMUX_NAME BACKMUX_TEST_HELP_READER=person "$BACKMUX_TEST_BIN" </dev/null) || return 1
  [[ $out == *"LAUNCH PROGRAMS"* ]] || { echo "with no terminal, bare backmux did not print help" >&2; return 1; }
  names=$("$BACKMUX_TEST_BIN" list | awk 'NR>1{print $NF}' | tr '\n' ' ')
  # shellcheck disable=SC2086
  "$BACKMUX_TEST_BIN" end $names >/dev/null 2>&1 || true
}

# A running workspace can start a terminal after its executable is replaced.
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
  put_chat_away rterm || return 1
  # install unlinks the file it replaces: the running shell's file has no name
  # from here on. First a file that is no program, then the build again.
  printf 'not a program\n' >"$TEST_ROOT/junk" && install -m 755 "$TEST_ROOT/junk" "$bin" || return 1
  "$BACKMUX_TEST_BIN" send rterm -k C-Space -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rterm --match "cannot start a terminal: cannot run $bin: Exec format error" --timeout 5000 >/dev/null ||
    { echo "the notice does not say what could not be run, and why" >&2; "$BACKMUX_TEST_BIN" peek rterm >&2; return 1; }
  install -m 755 "$BACKMUX_TEST_REAL_BIN" "$bin" || return 1
  "$BACKMUX_TEST_BIN" send rterm -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do out_has ' 11D:' mux_slots && break; sleep 0.1; done
  out_has '^11A:rs1 11D:[a-z0-9_-]' mux_slots || { echo "no new terminal once the binary was replaced: $(mux_slots)" >&2; "$BACKMUX_TEST_BIN" peek rterm >&2; return 1; }
  names=$(mux_slots | tr ' ' '\n' | sed -n 's/^11D://p')
  "$BACKMUX_TEST_BIN" end "$names" rs1 rterm >/dev/null 2>&1 || true
}

# The recipient picker before a first choice. Ctrl-S ticks the Assist box
# there, as the footer says and as a click on the box does. Tab chooses the
# selected agent, as Enter does: there is no conversation yet to go back to.
# Once there is one, Tab in the picker goes back to it and chooses nothing.
test_chat_picker_assist_and_first_tab() {
  fake_harness gemini || return 1
  "$BACKMUX_TEST_BIN" detach --name g1 -- "$TEST_ROOT/bin/gemini" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name g2 -- "$TEST_ROOT/bin/gemini" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name plainapp -- sh -c 'echo PLAIN-UP; exec cat' >/dev/null || return 1
  start_term term plainapp 110 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Select recipient' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --match 'g2  gemini' --timeout 5000 >/dev/null || { echo "the agents are not listed" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-s || return 1
  "$BACKMUX_TEST_BIN" wait term --match '[x] Assist' --timeout 5000 >/dev/null || { echo "Ctrl-S did not tick Assist in the picker" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has 'Select recipient' "$BACKMUX_TEST_BIN" peek term || { echo "Ctrl-S closed the picker" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # Down to g2, the second listed, then Tab: chosen
  "$BACKMUX_TEST_BIN" send term -k Down || return 1
  "$BACKMUX_TEST_BIN" wait term --match '▸ g2  gemini' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Tab || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'chat -> g2 · gemini' --timeout 5000 >/dev/null || { echo "Tab did not choose the selected agent" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # with a conversation: Tab opens the picker (g1 selected), Tab again goes back to g2
  "$BACKMUX_TEST_BIN" send term -k Tab || return 1
  "$BACKMUX_TEST_BIN" wait term --match '▸ g1  gemini' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Tab || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'chat -> g2 · gemini' --timeout 5000 >/dev/null || { echo "Tab did not go back to the conversation" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end g1 g2 plainapp term >/dev/null 2>&1 || true
}

# Only a pane the move itself pushed off its saved home goes back: p1, moved
# away on purpose after the save, stays put when p3 passes its saved home.
test_map_move_leaves_a_pane_moved_on_purpose() {
  local i
  for i in 1 2 3; do "$BACKMUX_TEST_BIN" detach --name "p$i" -- sh -c "echo P$i-UP; exec cat" "mark-p$i" >/dev/null || return 1; done
  start_term term p1 120 30 || return 1
  pick_pane term mark-p2 || return 1
  pick_pane term mark-p3 || return 1
  arrange_panes term p2 1B p3 1C || return 1
  "$BACKMUX_TEST_BIN" layout save keep1 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" swap p1 13A 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term $'\033[1;7A' || return 1
  for i in $(seq 1 30); do mux_slots | grep -q '11A:p3' && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" send term $'\033[1;7C' || return 1
  for i in $(seq 1 30); do [ "$(mux_slots)" = "11A:p2 11B:p3 13A:p1 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:p2 11B:p3 13A:p1 " ] || { echo "a pane moved on purpose was pulled back: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm keep1 2>/dev/null || true
  "$BACKMUX_TEST_BIN" end p1 p2 p3 term >/dev/null 2>&1 || true
}
# Dragging the line between two panes resizes them for this screen only:
# another pane opening puts the line back in the middle.
test_dragging_a_line_is_not_kept() {
  local width='import json,sys; print(json.load(sys.stdin)["cols"])'
  "$BACKMUX_TEST_BIN" detach --size 80 12 --name dl -- /bin/sh >/dev/null || return 1
  start_term dlterm dl 100 30 || return 1
  "$BACKMUX_TEST_BIN" send dlterm -k C-Space -k Enter || return 1
  wait_for_cols() { local i; for i in $(seq 1 50); do [ "$("$BACKMUX_TEST_BIN" peek dl --json | python3 -c "$width")" = "$1" ] && return 0; sleep 0.1; done; return 1; }
  wait_for_cols 49 || { echo "two panes did not split the screen in the middle" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dlterm --text $'\033[<0;50;6M\033[<32;60;6M\033[<32;71;6M\033[<0;71;6m' || return 1
  wait_for_cols 70 || { echo "dragging the line did not resize the pane" >&2; "$BACKMUX_TEST_BIN" peek dlterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dlterm --text $'\033[1;3C' || return 1 # selecting the other pane keeps it
  sleep 0.3; wait_for_cols 70 || { echo "selecting a pane ended the adjustment" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dlterm --text $'\033[<0;71;6M\033[<0;71;6m\033[<0;71;6M\033[<0;71;6m' || return 1
  wait_for_cols 49 || { echo "two presses on the line did not put it back" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dlterm --text $'\033[<0;50;6M\033[<32;71;6M\033[<0;71;6m' -k C-Space -k q || return 1
  wait_for_cols 49 || { echo "turning a view on did not end the adjustment" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end dlterm dl >/dev/null 2>&1 || true
}
