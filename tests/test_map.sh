# tests/test_map.sh - the map (docs/map-spec.md): where new panes go,
# splits, zones, the windows panel and the terminal panel, and each window's H
# or V on screen and in a saved layout. Sourced by test_backmux.sh, which
# registers these with run_test; its helpers (start_term, pick_pane,
# add_pane, mux_slots, wait_gone, screen_pos, wait_mouse) and
# mux_viewport (test_screen.sh) are used here. Why a file of its own: the
# 500-line rule (AGENTS.md).

# The name at a quad, as mux_slots lists it ("11B" -> its pane's name).
slot_name() {
  mux_slots | tr ' ' '\n' | sed -n "s/^$1://p"
}

# Until mux_slots is exactly WANT, within 5 s.
wait_slots() {
  local i
  for i in $(seq 1 50); do [ "$(mux_slots)" = "$1" ] && return 0; sleep 0.1; done
  echo "slots: $(mux_slots) (want $1)" >&2
  return 1
}

# The last line holding TEXT on a terminal's screen, as "COL ROW": the
# windows panel sits at the bottom, under any name bar with the same name.
screen_pos_last() {
  "$BACKMUX_TEST_BIN" peek "$1" --json | python3 -c '
import json, sys
found = None
for row, line in enumerate(json.load(sys.stdin)["lines"]):
    col = line.find(sys.argv[1])
    if col >= 0:
        found = (col, row)
if not found:
    sys.exit(1)
print(*found)' "$2"
}

# The terminal panel's top left corner on a terminal's screen, as "COL ROW":
# the corner under the start of its title bar, which reads "Terminal panel".
zone_panel_pos() {
  "$BACKMUX_TEST_BIN" peek "$1" --json | python3 -c '
import json, sys
lines = json.load(sys.stdin)["lines"]
for row, line in enumerate(lines[:-1]):
    col = line.find("Terminal panel")
    if col > 0 and lines[row + 1][col - 1] in "┌┏":
        print(col - 1, row + 1)
        sys.exit(0)
sys.exit(1)'
}

# Until the terminal panel shows, as zone_panel_pos.
wait_zone_panel() {
  local i
  for i in $(seq 1 50); do zone_panel_pos "$1" && return 0; sleep 0.1; done
  echo "the terminal panel did not open" >&2
  "$BACKMUX_TEST_BIN" peek "$1" >&2
  return 1
}

# Until no line of a terminal's screen matches an extended regex.
wait_gone_re() {
  local i
  for i in $(seq 1 80); do
    "$BACKMUX_TEST_BIN" peek "$1" 2>/dev/null | grep -qE -- "$2" || return 0
    sleep 0.1
  done
  echo "'$2' never left $1's screen" >&2
  "$BACKMUX_TEST_BIN" peek "$1" >&2
  return 1
}

# Zone Z's window W (both 1-9) on the terminal panel with its corner at COL
# ROW: the window's left cell, as "COL ROW".
zone_cell() {
  echo "$(($3 + ($1 - 1) % 3 * 7 + 1 + ($2 - 1) % 3 * 2)) $(($4 + ($1 - 1) / 3 * 4 + 1 + ($2 - 1) / 3))"
}

# The prefix then Enter opens a terminal in the selected window, at its
# first free quad in the order A, D, B, C; with the window full, in the
# next window by number.
test_new_pane_fills_the_window_then_the_next() {
  local i q names
  "$BACKMUX_TEST_BIN" detach --name sp -- sh -c 'echo SP-UP; exec cat' >/dev/null || return 1
  start_term term sp 160 30 || return 1
  for q in 11D 11B 11C 12A; do
    "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
    for i in $(seq 1 50); do [ -n "$(slot_name $q)" ] && break; sleep 0.1; done
    [ -n "$(slot_name $q)" ] || { echo "the next new pane did not open at $q: $(mux_slots)" >&2; return 1; }
  done
  names=$(mux_slots | tr ' ' '\n' | sed -n 's/^1[12][ABCD]://p' | grep -vx sp | tr '\n' ' ')
  # shellcheck disable=SC2086
  "$BACKMUX_TEST_BIN" end sp term $names >/dev/null 2>&1 || true
}

# The prefix then T opens the terminal panel, the zone on screen in heavy
# lines, with no numbers. A click on a window shows it, empty or not, and
# the panel stays open. Right goes to zone 2 at once, empty, with no new
# terminal. A digit goes to that zone and opens the windows panel as a
# temporary one: the terminal panel, opened with the prefix, stays. t goes
# back, and the temporary windows panel closes; w opens it again. The
# prefix then T closes the terminal panel.
test_zone_panel_and_an_empty_zone() {
  local i x y zc zr
  "$BACKMUX_TEST_BIN" detach --name zn -- sh -c 'echo ZN-UP; exec cat' >/dev/null || return 1
  start_term term zn 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  wait_mouse term || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k T || return 1
  read -r zc zr < <(wait_zone_panel term) || return 1
  "$BACKMUX_TEST_BIN" wait term --match '┏━━━━━━┱──────┬──────┐' --timeout 5000 >/dev/null || { echo "zone 1 is not in heavy lines" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  read -r x y < <(zone_cell 1 3 "$zc" "$zr")
  "$BACKMUX_TEST_BIN" send term --mouse "click,$x,$y" || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "4 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "4 0" ] || { echo "a click on empty window 3 did not show it: $(mux_viewport)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --match 'No panes here' --timeout 5000 >/dev/null || { echo "empty window 3 does not say it has no panes" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  zone_panel_pos term >/dev/null || { echo "a click closed the terminal panel" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Right || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "6 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "6 0" ] || { echo "Right did not go to zone 2: $(mux_viewport)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --match '┌──────┲━━━━━━┱──────┐' --timeout 5000 >/dev/null || { echo "the terminal panel closed, or zone 2 is not in heavy lines" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ -z "$(slot_name 21A)" ] || { echo "Right gave the empty zone a terminal: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 1 || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "0 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "0 0" ] || { echo "1 in the terminal panel did not go back to zone 1: $(mux_viewport)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --match 'Windows panel' --timeout 5000 >/dev/null || { echo "1 did not open the windows panel" >&2; return 1; }
  out_has 'Terminal panel' "$BACKMUX_TEST_BIN" peek term || { echo "1 closed the terminal panel the prefix opened" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term t || return 1
  wait_gone term 'Windows panel' || { echo "t did not close the temporary windows panel" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term w || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Windows panel' --timeout 5000 >/dev/null || { echo "w did not open the windows panel" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k T || return 1
  wait_gone term 'Terminal panel' || return 1
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Windows panel' || return 1
  "$BACKMUX_TEST_BIN" end zn term "$(slot_name 11B)" >/dev/null 2>&1 || true
}

# The windows panel, from the left braille map on the bar: a pane dragged
# onto a quad moves there, and the panel stays open. Dragged on onto the
# right map, the pane opens the terminal panel beside it. Held over zone 5's
# window 1, the magnifier follows; let go, it stays, and a click on its
# quad A sends the pane there. Then the magnifier goes away.
test_windows_panel_drags_a_pane() {
  local i c r x y info w1c w1r zc zr
  "$BACKMUX_TEST_BIN" detach --name wpone -- sh -c 'echo WPONE-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name wptwo -- sh -c 'echo WPTWO-UP; exec cat' mark-wptwo >/dev/null || return 1
  start_term term wpone 120 30 || return 1
  add_pane term mark-wptwo w2A || return 1
  wait_slots "11A:wpone 12A:wptwo " || return 1
  # The windows panel goes to a window: the bar has no button for each one.
  if "$BACKMUX_TEST_BIN" peek term | tail -1 | grep -q ' w[0-9] '; then echo "the bar has window buttons" >&2; "$BACKMUX_TEST_BIN" peek term | tail -1 >&2; return 1; fi
  wait_mouse term || return 1
  info=$("$BACKMUX_TEST_BIN" peek term | tail -1 | python3 -c 'import sys; print(sys.stdin.read().index(" Info ") + 1)') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((info + 6)),29" || return 1
  # wptwo is not on screen (window 2): its name shows only in the panel
  for i in $(seq 1 30); do screen_pos_last term wptwo >/dev/null && break; sleep 0.1; done
  read -r c r < <(screen_pos_last term wptwo) || { echo "the windows panel did not open" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  read -r w1c w1r < <(screen_pos_last term wpone) || return 1
  [ "$w1r" = "$r" ] && [ "$c" -gt "$w1c" ] || { echo "the windows panel does not show windows 1 and 2 side by side" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # wptwo onto quad B of window 1: 8 columns right of quad A's name. wpone
  # fills window 1, so its name is on its third line, under what it runs
  # and an empty line: quad A's top line is 2 rows up.
  "$BACKMUX_TEST_BIN" send term --mouse "press,$c,$r" --mouse "drag,$((w1c + 8)),$((w1r - 2))" --mouse "release,$((w1c + 8)),$((w1r - 2))" || return 1
  wait_slots "11A:wpone 11B:wptwo " || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # onto the zone map, then zone 5's window 1
  read -r c r < <(screen_pos_last term wptwo) || { echo "the panel closed after a drag" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "press,$c,$r" --mouse "drag,$((info + 9)),29" || return 1
  read -r zc zr < <(wait_zone_panel term) || { echo "dragging onto the zone map did not show the zones" >&2; return 1; }
  read -r x y < <(zone_cell 5 1 "$zc" "$zr")
  "$BACKMUX_TEST_BIN" send term --mouse "drag,$x,$y" --mouse "release,$x,$y" || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '┏━(┷|┻)━━┓' --timeout 5000 >/dev/null || { echo "no magnifier at the pointer" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$(mux_slots)" = "11A:wpone 11B:wptwo " ] || { echo "letting go moved a pane: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((x - 2)),$((y - 1))" || return 1
  wait_slots "11A:wpone 51A:wptwo " || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  wait_gone_re term '┏━(┷|┻)━━┓' || return 1
  out_has 'Windows panel' "$BACKMUX_TEST_BIN" peek term || { echo "the windows panel closed" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end wpone wptwo term >/dev/null 2>&1 || true
}

# The magnifier, for a pane carried from the windows panel into the open
# terminal panel. Over the pane's own window, both quads taken: a click on one
# does nothing, and moving off the magnifier puts it away, the pane where it
# was. A right click on a free quad moves the pane there and the screen
# follows, the pane still active; a left click moves it and the screen
# stays. Both panels stay open.
test_zone_panel_magnifier() {
  local i c r x y zc zr
  "$BACKMUX_TEST_BIN" detach --name ma -- sh -c 'echo MA-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name mb -- sh -c 'echo MB-UP; exec cat' mark-mb >/dev/null || return 1
  start_term term ma 120 30 || return 1
  add_pane term mark-mb w1B || return 1
  wait_slots "11A:ma 11B:mb " || return 1
  wait_mouse term || return 1
  open_windows_panel term 30 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Windows panel' --timeout 5000 >/dev/null || { echo "the windows panel did not open" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k T || return 1
  read -r zc zr < <(wait_zone_panel term) || return 1
  read -r c r < <(screen_pos_last term mb) || return 1
  read -r x y < <(zone_cell 1 1 "$zc" "$zr")
  "$BACKMUX_TEST_BIN" send term --mouse "press,$c,$r" --mouse "drag,$x,$y" --mouse "release,$x,$y" || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '┗━(┯|┳)━━┛' --timeout 5000 >/dev/null || { echo "no magnifier over window 1" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((x - 2)),$((y - 1))" || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  [ "$(mux_slots)" = "11A:ma 11B:mb " ] || { echo "a click on a taken quad moved a pane: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "move,$((x + 6)),$((y + 6))" || return 1
  wait_gone_re term '┗━(┯|┳)━━┛' || return 1
  [ "$(mux_slots)" = "11A:ma 11B:mb " ] || { echo "moving off the magnifier moved a pane: $(mux_slots)" >&2; return 1; }
  # carried to zone 5's window 1: a right click on quad A, and the screen goes there
  read -r x y < <(zone_cell 5 1 "$zc" "$zr")
  "$BACKMUX_TEST_BIN" send term --mouse "press,$c,$r" --mouse "drag,$x,$y" --mouse "release,$x,$y" || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '┏━(┷|┻)━━┓' --timeout 5000 >/dev/null || { echo "no magnifier over zone 5" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((x - 2)),$((y - 1)),3" || return 1
  wait_slots "11A:ma 51A:mb " || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "6 6" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "6 6" ] || { echo "the screen did not follow the pane to zone 5: $(mux_viewport)" >&2; return 1; }
  wait_gone_re term '┏━(┷|┻)━━┓' || return 1
  # a key that is not the panel's goes to the active pane
  "$BACKMUX_TEST_BIN" send term "typed-into-mb" --enter || return 1
  "$BACKMUX_TEST_BIN" wait mb --match 'typed-into-mb' --timeout 5000 >/dev/null || { echo "the pane followed is not the active one" >&2; return 1; }
  # a left click: zone 2's window 1, quad D; the screen stays on zone 5
  for i in $(seq 1 30); do screen_pos_last term mb >/dev/null && break; sleep 0.1; done
  read -r c r < <(screen_pos_last term mb) || return 1
  read -r x y < <(zone_cell 2 1 "$zc" "$zr")
  "$BACKMUX_TEST_BIN" send term --mouse "press,$c,$r" --mouse "drag,$x,$y" --mouse "release,$x,$y" || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '┗━(┯|┳)━━┛' --timeout 5000 >/dev/null || { echo "no magnifier over zone 2" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((x + 1)),$y" || return 1
  wait_slots "11A:ma 21D:mb " || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$(mux_viewport)" = "6 6" ] || { echo "a left click moved the screen: $(mux_viewport)" >&2; return 1; }
  out_has 'Windows panel' "$BACKMUX_TEST_BIN" peek term && zone_panel_pos term >/dev/null || { echo "a panel closed" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ma mb term >/dev/null 2>&1 || true
}

# The map panels are floating windows: both open at once, the terminal panel
# beside the windows panel. A drag on a title bar moves a panel; a click on
# its close control closes it, and it opens again where it was put.
test_map_panels_float() {
  local i c r wc wr
  "$BACKMUX_TEST_BIN" detach --name fa -- sh -c 'echo FA-UP; exec cat' >/dev/null || return 1
  start_term term fa 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  wait_mouse term || return 1
  open_windows_panel term 30 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Windows panel' --timeout 5000 >/dev/null || { echo "the windows panel did not open" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k T || return 1
  read -r c r < <(wait_zone_panel term) || return 1
  read -r wc wr < <(screen_pos_last term 'Windows panel') || { echo "opening the terminal panel closed the windows panel" >&2; return 1; }
  [ "$c" = "$((wc + 49))" ] || { echo "the terminal panel is not beside the windows panel: $c, $wc" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "press,$((c + 3)),$((r - 1))" --mouse "drag,$((c - 7)),$((r - 6))" --mouse "release,$((c - 7)),$((r - 6))" || return 1
  for i in $(seq 1 30); do [ "$(zone_panel_pos term)" = "$((c - 10)) $((r - 5))" ] && break; sleep 0.1; done
  [ "$(zone_panel_pos term)" = "$((c - 10)) $((r - 5))" ] || { echo "a drag on the title bar did not move the panel" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 10)),$((r - 6))" || return 1
  wait_gone term 'Terminal panel' || return 1
  out_has 'Windows panel' "$BACKMUX_TEST_BIN" peek term || { echo "closing the terminal panel closed the windows panel" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k T || return 1
  for i in $(seq 1 30); do [ "$(zone_panel_pos term)" = "$((c - 10)) $((r - 5))" ] && break; sleep 0.1; done
  [ "$(zone_panel_pos term)" = "$((c - 10)) $((r - 5))" ] || { echo "the terminal panel did not open where it was put" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end fa term "$(slot_name 11B)" >/dev/null 2>&1 || true
}

# A window's H or V is saved with the layout ("wide" names the windows set
# to H) and comes back when the layout is loaded.
test_layout_keeps_each_window_setting() {
  local c r f="$HOME/.config/backmux/layouts/hv"
  "$BACKMUX_TEST_BIN" detach --name hva -- sh -c 'echo HVA-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name hvb -- sh -c 'echo HVB-UP; exec cat' mark-hvb >/dev/null || return 1
  start_term term hva 120 30 || return 1
  add_pane term mark-hvb || return 1
  wait_slots "11A:hva 11D:hvb " || return 1
  "$BACKMUX_TEST_BIN" layout save hv >/dev/null 2>&1 || return 1
  ! grep -q '^wide' "$f" || { echo "a V window was saved as H" >&2; cat "$f" >&2; return 1; }
  wait_mouse term || return 1
  read -r c r < <(screen_pos term '[|]') || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait term --match '[-]' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" layout save hv >/dev/null 2>&1 || return 1
  grep -qx 'wide 1' "$f" || { echo "H was not saved for window 1" >&2; cat "$f" >&2; return 1; }
  # back to V on screen; loading the layout brings H back
  read -r c r < <(screen_pos term '[-]') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait term --match '[|]' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" layout load hv >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --match '[-]' --timeout 5000 >/dev/null || { echo "loading the layout did not bring H back" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm hv >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" end hva hvb term >/dev/null 2>&1 || true
}

# A new pane takes the active pane's window's first free quad in the
# order A, D, B, C, and with the window full the next window's, so nine
# terminals opened from 1A fill window 1, then window 2, then 3A and 3D.
# Ctrl-Space z's zoom stays on from pane to pane.
test_map_zone_fills_before_the_next() {
  local n s w names
  "$BACKMUX_TEST_BIN" detach --name z1 -- sh -c 'echo Z1-UP; exec cat' >/dev/null || return 1
  start_term term z1 120 30 || return 1
  # nine more terminals, the keys sent at once: each one is opened in turn
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter -k C-Space -k Enter -k C-Space -k Enter -k C-Space -k Enter \
    -k C-Space -k Enter -k C-Space -k Enter -k C-Space -k Enter -k C-Space -k Enter -k C-Space -k Enter || return 1
  for n in $(seq 1 150); do [ "$(mux_slots | wc -w)" -ge 10 ] && break; sleep 0.1; done
  s=$(mux_slots)
  w=$(printf '%s' "$s" | tr ' ' '\n' | cut -d: -f1 | tr '\n' ' ')
  [ "$w" = "11A 11B 11C 11D 12A 12B 12C 12D 13A 13D " ] || { echo "ten terminals did not fill each window before the next: $w" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek term | grep -q ' ZOOM '; then echo "a new pane was zoomed" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '^─ .*3D ─ ZOOM ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k M-Left || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '^─ .*3A ─ ZOOM ' --timeout 5000 >/dev/null || { echo "Ctrl-Space z's zoom did not stay on" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  names=$(printf '%s' "$s" | tr ' ' '\n' | sed -n 's/^[0-9][0-9][A-D]://p' | tr '\n' ' ')
  # kill, not end: a shell ignores SIGTERM, and end waits 5 s on each of the ten
  # shellcheck disable=SC2086
  "$BACKMUX_TEST_BIN" kill $names term >/dev/null 2>&1 || true
}

# Each window has its own H or V, shown as [|] (V: full-height columns) or
# [-] (H: full-width rows) on the name bar of the window's first pane on
# screen; a click there changes it. Panes at A and D of a V window stand
# side by side; with H one is above the other. The bar has no H/V button.
test_bar_direction_button() {
  local c r
  "$BACKMUX_TEST_BIN" detach --name v1 -- sh -c 'echo V1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name v2 -- sh -c 'echo V2-UP; exec cat' mark-v2 >/dev/null || return 1
  start_term term v1 180 30 || return 1
  add_pane term mark-v2 || return 1
  [ "$(mux_slots)" = "11A:v1 11D:v2 " ] || { echo "the diagonal split is not at 1D: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --match '│' --timeout 5000 >/dev/null || { echo "under V two diagonal panes are not side by side" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has '^─ \[|\] ─ 1A ─.*┤ v1 ├' "$BACKMUX_TEST_BIN" peek term || { echo "v1's name bar does not show [|]" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek term | tail -1 | grep -q ' [VH] '; then echo "the bar still has an H/V button" >&2; return 1; fi
  wait_mouse term || return 1
  read -r c r < <(screen_pos term '[|]') || { echo "no [|]" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
  wait_gone term '│' || { echo "H did not put one pane above the other" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has '^─ \[-\] ─ 1A ─' "$BACKMUX_TEST_BIN" peek term || { echo "the marker does not read [-]" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  check_recording_size || return 1
  "$BACKMUX_TEST_BIN" end v1 v2 term >/dev/null 2>&1 || true
}

# The windows panel's 19 rows, each cut to its 49 columns: the rows that
# end at the panel's bottom border, the last line with └ (or ┗ ┖ ┕, the
# view's corner or edge there).
panel_rows() {
  "$BACKMUX_TEST_BIN" peek "$1" --json | python3 -c '
import json, sys
lines = json.load(sys.stdin)["lines"]
for end in range(len(lines) - 1, 17, -1):
    cols = [i for i in (lines[end].find(c) for c in "└┗┖┕") if i >= 0]
    if cols:
        print("\n".join(x[min(cols):min(cols) + 49] for x in lines[end - 18:end + 1]))
        sys.exit(0)
sys.exit(1)'
}

# A click on the left braille map on the bar (the bar is the last ROWS row).
open_windows_panel() {
  local info
  info=$("$BACKMUX_TEST_BIN" peek "$1" | tail -1 | python3 -c 'import sys; print(sys.stdin.read().index(" Info ") + 1)') || return 1
  "$BACKMUX_TEST_BIN" send "$1" --mouse "click,$((info + 6)),$(($2 - 1))"
}

# Opening the Record Manager closes the map panels, and opening a map
# panel or chat from the bar closes the Record Manager.
test_panels_close_record_manager() {
  local map
  "$BACKMUX_TEST_BIN" detach --name pr -- sh -c 'exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name pr2 -- sh -c 'exec cat' mark-pr2 >/dev/null || return 1
  start_term term pr 120 30 && add_pane term mark-pr2 w1B && wait_mouse term || return 1
  map=$("$BACKMUX_TEST_BIN" peek term | tail -1 | python3 -c 'import sys; print(sys.stdin.read().index(" Info ") + 7)') || return 1
  for target in windows zones chat; do
    "$BACKMUX_TEST_BIN" send term -k C-Space -k r || return 1
    wait_screen term 'Record Manager' || return 1
    case $target in
      windows) "$BACKMUX_TEST_BIN" send term --mouse "click,$map,29" ;;
      zones) "$BACKMUX_TEST_BIN" send term --mouse "click,$((map + 3)),29" ;;
      chat) "$BACKMUX_TEST_BIN" send term -k C-Space -k c ;;
    esac
    wait_gone term 'Record Manager' || { echo "opening $target did not close the Record Manager" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
    case $target in
      windows) wait_screen term 'Windows panel' ;;
      zones) wait_screen term 'Terminal panel' ;;
      chat) true ;;
    esac || return 1
    "$BACKMUX_TEST_BIN" send term -k C-Space -k r || return 1
    wait_screen term 'Record Manager' || return 1
    ! out_has 'Windows panel\|Terminal panel' "$BACKMUX_TEST_BIN" peek term || { echo "the Record Manager left a panel open" >&2; return 1; }
    "$BACKMUX_TEST_BIN" send term -k Escape || return 1
    wait_gone term 'Record Manager' || return 1
  done
  "$BACKMUX_TEST_BIN" end pr pr2 term >/dev/null 2>&1 || true
}

# The windows panel shows a window's [|] or [-] only where H or V decides
# how the window is divided: window 1, panes at A and D, has it; window 2,
# one pane, has none. A click on it still switches it. The view (window 2)
# is a heavy box, and its corners carry the light lines that meet them
# (┲ ┱ ╄), with no double lines; its bottom-right corner is the handle (◢).
test_windows_panel_marks_only_dividing_windows() {
  local i rows c r
  "$BACKMUX_TEST_BIN" detach --name hm1 -- sh -c 'echo HM1-UP; exec cat' >/dev/null || return 1
  for i in 2 3; do "$BACKMUX_TEST_BIN" detach --name "hm$i" -- sh -c "echo HM$i-UP; exec cat" "mark-hm$i" >/dev/null || return 1; done
  start_term term hm1 120 30 || return 1
  add_pane term mark-hm2 || return 1
  add_pane term mark-hm3 w2A || return 1
  wait_slots "11A:hm1 11D:hm2 12A:hm3 " || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 2 || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "2 0" ] && break; sleep 0.1; done
  wait_mouse term || return 1
  open_windows_panel term 30 || return 1
  for i in $(seq 1 30); do rows=$(panel_rows term) && break; sleep 0.1; done
  [ -n "$rows" ] || { echo "the windows panel did not open" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$(grep -o '\[[|-]\]' <<<"$rows" | wc -l)" -eq 1 ] && head -1 <<<"$rows" | grep -q '^┌─\[|\]' ||
    { echo "the panel marks another window than window 1:" >&2; printf '%s\n' "$rows" >&2; return 1; }
  for c in ┲ ┱ ╄ ◢; do grep -q "$c" <<<"$rows" || { echo "the view has no $c corner:" >&2; printf '%s\n' "$rows" >&2; return 1; }; done
  if grep -q '[═║╔╗╚╝╦╩╠╣╬]' <<<"$rows"; then echo "the view is drawn in double lines:" >&2; printf '%s\n' "$rows" >&2; return 1; fi
  read -r c r < <(screen_pos_last term '[|]') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
  for i in $(seq 1 30); do panel_rows term | head -1 | grep -q '^┌─\[-\]' && break; sleep 0.1; done
  panel_rows term | head -1 | grep -q '^┌─\[-\]' || { echo "a click on [|] in the panel did not switch it" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end hm1 hm2 hm3 term >/dev/null 2>&1 || true
}

# The keys cross zone borders: Ctrl-Alt-Right takes a pane from zone 1's
# window 3 into zone 2's window 1 (from 1D: 2C, 2D, 3C, 3D, then zone 2's
# 1C), and the screen follows it. Alt-Left
# goes back onto zone 1's window 3, whole. At the map's edge the keys stop.
test_keys_cross_zones() {
  local i shell
  "$BACKMUX_TEST_BIN" detach --name cza -- sh -c 'echo CZA-UP; exec cat' >/dev/null || return 1
  start_term term cza 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  shell=$(slot_name 11D)
  [ -n "$shell" ] || { echo "Ctrl-Space Enter opened no terminal: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  for i in 1 2 3 4 5; do "$BACKMUX_TEST_BIN" send term $'\033[1;7C' || return 1; sleep 0.2; done
  wait_slots "11A:cza 21C:$shell " || { echo "Ctrl-Alt-Right did not take the pane into zone 2" >&2; return 1; }
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "6 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "6 0" ] || { echo "the screen did not follow the pane into zone 2: $(mux_viewport)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k M-Left || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "4 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "4 0" ] || { echo "Alt-Left did not cross back onto zone 1's window 3: $(mux_viewport)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k M-Up || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'the map ends there' --timeout 5000 >/dev/null || { echo "Alt-Up at the map's edge does not say so" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end cza term "$shell" >/dev/null 2>&1 || true
}

register_map_tests() {
  run_test "a new pane: the selected window's first free quad in the order A, D, B, C, then the next window" test_new_pane_fills_the_window_then_the_next
  run_test "the terminal panel (Ctrl-Space T): a click shows a window, empty or not; Right goes to the zone beside, a digit to that zone and a temporary windows panel; t and w switch" test_zone_panel_and_an_empty_zone
  run_test "the terminal panel's magnifier, for a pane carried from the windows panel: a taken quad does nothing, leaving puts it away, a right click follows, a left click moves" test_zone_panel_magnifier
  run_test "the windows panel: a pane dragged onto a quad moves there; onto the zone map, the magnifier sends it to a quad; the panel stays open; the bar has no window buttons" test_windows_panel_drags_a_pane
  run_test "the windows panel: [|] or [-] only on a window it divides; the view is one heavy box" test_windows_panel_marks_only_dividing_windows
  run_test "the map panels: both open at once, a title bar drags a panel, its close control closes it, and it opens where it was put" test_map_panels_float
  run_test "the keys cross zone borders: Ctrl-Alt-arrows move a pane into the next zone, Alt-arrows go there; the map's edge stops them" test_keys_cross_zones
  run_test "a layout keeps each window's H or V" test_layout_keeps_each_window_setting
  run_test "the map: a new pane fills the active pane's window, A, D, B, C, then the next window; z zoom stays" test_map_zone_fills_before_the_next
  run_test "a window's [|] or [-] switches its panes between columns and rows; recording size" test_bar_direction_button
  run_test "opening a map panel or chat closes the Record Manager, as opening it closes them" test_panels_close_record_manager
}
