test_end_a_pane() {
  local b="$BACKMUX_TEST_BIN" c r x shell
  "$b" -dt --name term --size 120 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name ena bash --norc || return 1
  "$b" wait term --match '┥ ena ┝' --timeout 5000 || return 1
  "$b" send ena 'exec cat' --enter || return 1
  "$b" wait ena --match 'exec cat' --timeout 5000 || return 1
  "$b" send term -k C-Space -k Enter || return 1
  "$b" wait term --match '┲' --timeout 5000 || return 1
  shell=$(slot_name 11D)
  [ -n "$shell" ] || return 1
  "$b" wait "$shell" --idle 200 --timeout 3000 || return 1
  "$b" send term -k C-Space -k k || return 1
  wait_slots "11A:ena " || return 1
  "$b" send term -k C-Space -k k || return 1
  wait_slots "" || return 1
  "$b" end term >/dev/null 2>&1 || true

  # With confirm-end enabled, ending a running program shows the confirmation prompt.
  "$b" config set confirm-end on >/dev/null || return 1
  "$b" -dt --name term2 --size 120 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name ena2 bash --norc || return 1
  "$b" wait term2 --match '┥ ena2 ┝' --timeout 5000 || return 1
  "$b" send ena2 'exec cat' --enter || return 1
  "$b" wait ena2 --match 'exec cat' --timeout 5000 || return 1
  "$b" send term2 -k C-Space -k k || return 1
  "$b" wait term2 --match 'Do you want to terminate running' --timeout 5000 || return 1
  "$b" screenshot term2 | grep -q 'cat\.' || return 1
  "$b" send term2 --text $'\033[200~pasted\r\n\033[201~' || return 1
  "$b" send term2 -k Esc || return 1
  wait_gone term2 'Terminate' || return 1
  read -r x r < <(screen_pos term2 '[x]') || return 1
  "$b" send term2 --mouse "click,$x,0" || return 1
  "$b" wait term2 --match 'Terminate' --timeout 5000 || return 1
  "$b" send term2 --mouse "click,$x,0" || return 1
  read -r c r < <(screen_pos term2 Cancel) || return 1
  "$b" send term2 --mouse "click,$c,$r" || return 1
  wait_gone term2 'Terminate' || return 1
  "$b" resize term2 80 24 || return 1
  "$b" send term2 -k C-Space --text '?' || return 1
  "$b" wait term2 --match 'Press a key   Esc to dismiss' --timeout 5000 || return 1
  "$b" send term2 -k Escape || return 1
  wait_gone term2 'Press a key   Esc to dismiss' || return 1
  "$b" send term2 -k C-Space -k k -k Enter || return 1
  wait_slots "" || return 1
  "$b" config unset confirm-end >/dev/null || return 1
  "$b" end term2 >/dev/null 2>&1 || true
}

# The prefix waits for the next key, however long: the prefix twice is one
# Ctrl-Space for the program; the prefix and anything that is not one of
# backmux's keys is cancelled, both dropped; the prefix then ? shows the
# keys, ? puts them away, and the screen is plain attach again.
test_lead_key_commands_and_cancel() {
  "$BACKMUX_TEST_BIN" config set confirm-end on >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name kp -- sh -c 'stty raw -echo; echo KP-UP; exec cat -v' >/dev/null || return 1
  start_term term kp 100 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space || return 1
  "$BACKMUX_TEST_BIN" wait kp --match '^@' --timeout 5000 >/dev/null || { echo "the prefix twice did not send one" >&2; "$BACKMUX_TEST_BIN" screenshot kp >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space --text k || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Terminate' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send term -k Esc || return 1
  wait_gone term Terminate || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space --text j --text y || return 1
  "$BACKMUX_TEST_BIN" wait kp --match '^@y' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot kp >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space --text v || return 1
  "$BACKMUX_TEST_BIN" wait kp --match '^@y^V' --timeout 5000 || return 1
  if "$BACKMUX_TEST_BIN" screenshot kp | grep -q 'j'; then echo "a cancelled key reached the program" >&2; "$BACKMUX_TEST_BIN" screenshot kp >&2; return 1; fi
  if "$BACKMUX_TEST_BIN" screenshot kp | grep -q '\^@\^@'; then echo "the prefix twice sent two" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k C-Space --text '?' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Press a key   Esc to dismiss' --timeout 5000 >/dev/null || { echo "the prefix then ? showed no keys" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  for label in 'Switch process in pane' 'Toggle the zoom bar' 'Show Help Screen' 'Playback Controls' 'Second press sends Ctrl-Space'; do
    out_has "$label" "$BACKMUX_TEST_BIN" screenshot term || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  done
  if "$BACKMUX_TEST_BIN" screenshot term | grep -q 'Ctrl-P'; then echo "the keys name Ctrl-P" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term --text '?' || return 1
  wait_gone term 'Press a key   Esc to dismiss' || return 1
  # back to plain attach: the compositor's mouse reporting is off again, so
  # no movement is typed into the program
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  out_has '"mouse": "none"' "$BACKMUX_TEST_BIN" screenshot term --json || { echo "mouse reporting left on after the keys went" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot kp | grep -qF '?'; then echo "the key that put the keys away reached the program" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term --text w || return 1
  "$BACKMUX_TEST_BIN" wait kp --match 'w' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot kp >&2; return 1; }
  "$BACKMUX_TEST_BIN" config unset confirm-end >/dev/null || return 1
  "$BACKMUX_TEST_BIN" end kp >/dev/null 2>&1 || true
}

test_modal_shortcuts() {
  local b="$BACKMUX_TEST_BIN" shortcut second
  "$b" -dt --name term --size 100 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name first bash --norc || return 1
  "$b" wait term --match '┥ first ┝' --timeout 5000 || return 1
  "$b" send term -k C-Space --text '?' || return 1
  "$b" wait term --match 'Press a key   Esc to dismiss' --timeout 5000 || return 1
  "$b" wait term --regex '1-9 +Custom Layouts' --timeout 5000 || return 1
  "$b" wait term --regex '0 +Base Layout' --timeout 5000 || return 1
  "$b" send term --text $'\033[I\033[200~x\r\033[201~?' || return 1
  wait_gone term 'Press a key   Esc to dismiss' || return 1
  "$b" send term 'printf "\033[2J\033[H" && echo ACTIVE-$((3+4))' --enter || return 1
  "$b" wait first --match 'ACTIVE-7' --timeout 5000 || return 1

  # A single key from help, either form of the prefix chord, and enhanced
  # terminal key reports must all invoke the same Record Manager.
  for shortcut in '?r' '?[' r $'\022' $'\033[114;5u' $'\033[27;5;114~'; do
    "$b" send term -k C-Space --text "$shortcut" || return 1
    "$b" wait term --match 'Record Manager' --timeout 5000 || return 1
    "$b" send term -k Esc || return 1
    wait_gone term 'Record Manager' || return 1
  done

  "$b" send term -k C-Space --text '?w' || return 1
  "$b" wait term --match 'Window Panel' --timeout 5000 || return 1
  # Focused Help stays open and keeps focus across actions (e.g., = toggle, Enter x2).
  "$b" send term --text '=' || return 1
  "$b" wait term --match 'Press a key   Esc to dismiss' --timeout 5000 || return 1
  "$b" send term --text w || return 1
  wait_gone term 'Window Panel · zone' || return 1
  "$b" send term -k Enter || return 1
  "$b" wait term --match '┲' --timeout 5000 || return 1
  "$b" wait term --match 'Press a key   Esc to dismiss' --timeout 5000 || return 1
  # Clicking outside Help (on the right-hand new shell pane) unfocuses Help without closing it.
  "$b" send term --mouse click,99,2 || return 1
  "$b" wait term --match 'Press Ctrl-Space + key' --timeout 5000 || return 1
  second=$(slot_name 11D)
  [ -n "$second" ] || return 1
  "$b" send term 'echo SHELL-$((4+5))' --enter || return 1
  "$b" wait "$second" --match 'SHELL-9' --timeout 5000 || return 1
  "$b" send term -k C-Space --text $'\033[1;5D' || return 1
  "$b" send term 'echo LEFT-$((9+5))' --enter || return 1
  "$b" wait first --match 'LEFT-14' --timeout 5000 || return 1
  "$b" send term -k C-Space --text '?' -k Escape || return 1
  wait_gone term 'Press Ctrl-Space + key' || return 1
  "$b" send term -k C-Space --text '?' -k Right || return 1
  "$b" send term -k Escape || return 1
  "$b" send term 'echo RIGHT-$((9+6))' --enter || return 1
  "$b" wait "$second" --match 'RIGHT-15' --timeout 5000 || return 1
  "$b" send term -k C-Space --text ']' || return 1
  wait_slots '11A:first ' || return 1
  "$b" send term 'echo STILL-$((6+5))' --enter || return 1
  "$b" wait first --match 'STILL-11' --timeout 5000 || { "$b" screenshot term >&2; "$b" screenshot first >&2; return 1; }
  start_term reconnect "$second" 100 30 || return 1
  "$b" wait reconnect --match 'SHELL-9' --timeout 5000 || return 1

  # Help names the destination layout, including after a saved preference changes.
  local x y
  "$b" resize term 202 85 || return 1
  "$b" send term -k C-Space --text '?' || return 1
  "$b" wait term --match '[Tall]' --timeout 5000 || return 1
  read -r x y < <(screen_pos term '[Tall]') || return 1
  "$b" send term --mouse "click,$((x + 4)),$y" || return 1
  "$b" wait term --match '[Wide]' --timeout 5000 || return 1
  test "$("$b" config get help-layout)" = tall || return 1
  read -r x y < <(screen_pos term '[Wide]') || return 1
  "$b" send term --mouse "click,$x,$y" || return 1
  "$b" wait term --match '[Tall]' --timeout 5000 || return 1
  test "$("$b" config get help-layout)" = wide || return 1
  read -r x y < <(screen_pos term '◇ [×]') || return 1
  test "$y" = 1 || return 1
  "$b" send term --mouse "click,$x,$y" || return 1
  "$b" wait term --match '◈ [×]' --timeout 3000 || return 1
  "$b" send term --mouse "click,$x,$y" || return 1
  "$b" wait term --match '◇ [×]' --timeout 3000 || return 1

  # Keep Help open without keyboard focus. A cursor behind its body must
  # disappear even on a blank cell, then come back outside the window.
  "$b" -dt --name cover --size 202 85 -- "$BACKMUX_TEST_REAL_BIN" shell /bin/sh -c \
    'printf "\033[10;170HUNDER"; read -r x; printf "\033[60;8HEXPOSED"; read -r y' || return 1
  "$b" wait cover --match UNDER --timeout 5000 || return 1
  "$b" send cover -k C-Space '?' || return 1
  "$b" wait cover --match '◇ [×]' --timeout 3000 || return 1
  "$b" send cover --mouse click,4,53 || return 1
  "$b" wait cover --match 'Press Ctrl-Space + key' --timeout 3000 || return 1
  "$b" screenshot cover --json | python3 -c 'import json,sys; assert not json.load(sys.stdin)["cursor"]["visible"]' || return 1
  "$b" send cover -k Enter || return 1
  "$b" wait cover --match EXPOSED --timeout 3000 || return 1
  "$b" screenshot cover --json | python3 -c 'import json,sys; assert json.load(sys.stdin)["cursor"]["visible"]' || return 1
}

test_attach_ctrl_shortcuts() {
  local b="$BACKMUX_TEST_BIN" chord
  "$b" detach --name raw -- sh -c 'stty raw -echo; echo READY; exec cat -v' || return 1
  start_term term raw 80 24 || return 1
  "$b" wait term --match READY --timeout 5000 || return 1
  "$b" send term --text $'\022' || return 1
  "$b" wait raw --match '^R' --timeout 5000 || return 1
  for chord in $'\022' $'\033[114;5u' $'\033[27;5;114~' '?r'; do
    "$b" send term -k C-Space --text "$chord" || return 1
    "$b" wait term --match 'Record Manager' --timeout 5000 || return 1
    "$b" send term -k Esc || return 1
    wait_gone term 'Record Manager' || return 1
  done
  "$b" send term --text $'\033[32;5u?' || return 1
  "$b" wait term --match 'Press a key   Esc to dismiss' --timeout 5000 || return 1
  "$b" send term --text '?' || return 1
  wait_gone term 'Press a key   Esc to dismiss' || return 1
  "$b" send term --text 'ok' || return 1
  "$b" wait raw --match '^Rok' --timeout 5000 || return 1
  "$b" send term -k C-Space --text $'\035' || return 1
  "$b" wait term --exit --timeout 5000 || return 1
  start_term again raw 80 24 || return 1
  "$b" wait again --match '^Rok' --timeout 5000 || return 1
}
