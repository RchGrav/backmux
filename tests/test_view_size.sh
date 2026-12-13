# tests/test_view_size.sh - the view's size (docs/view-redesign.md,
# section 4): the zoom bar (Ctrl-Space Z) sets its width and height, the
# terminal caps them, the bar's size box shows them, Ctrl-Space z zooms the
# active pane, and each view keeps its own divider ratios. Sourced by test_backmux.sh; its helpers (start_term,
# add_pane, mux_slots, wait_mouse) and test_map.sh's (wait_slots,
# screen_pos_last, open_windows_panel) are used here.

# The view's size the terminal reports: "W H" for W by H quads.
mux_viewsize() {
  local f
  for f in "$HOME"/.local/state/backmux/chat/mux.*; do
    [ -f "$f" ] || continue
    case "${f##*/}" in mux.*.*) ;; mux.*) sed -n 's/^viewsize //p' "$f" ;; esac
  done
}

wait_viewsize() {
  local i
  for i in $(seq 1 50); do [ "$(mux_viewsize)" = "$1" ] && return 0; sleep 0.1; done
  echo "the view is $(mux_viewsize) quads, not $1" >&2
  return 1
}

ZOOM_HINT='width  ↑↓ height'

# The zoom bar opened, the keys given pressed in it, and the bar closed.
zoom_keys() {
  local i k
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Z || return 1
  "$BACKMUX_TEST_BIN" wait term --match "$ZOOM_HINT" --timeout 5000 >/dev/null || { echo "Ctrl-Space Z did not open the zoom bar" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  for k in "$@"; do "$BACKMUX_TEST_BIN" send term -k "$k" || return 1; done
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" peek term | grep -qF "$ZOOM_HINT" || return 0; sleep 0.1; done
  echo "Esc did not close the zoom bar" >&2
  return 1
}

# A pane's width, from its process's screen.
pane_cols() {
  "$BACKMUX_TEST_BIN" peek "$1" --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["cols"])'
}

# Four panes: va and vb in window 1, vc and vd in window 2, side by side.
four_panes() {
  local n
  for n in va vb vc vd; do
    "$BACKMUX_TEST_BIN" detach --name "$n" -- sh -c "echo $n-UP; exec cat" "mark-$n" >/dev/null || return 1
  done
  start_term term va 120 30 || return 1
  add_pane term mark-vb w1B || return 1
  add_pane term mark-vc w2A || return 1
  add_pane term mark-vd w2B || return 1
  wait_slots "11A:va 11B:vb 12A:vc 12B:vd " || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 1 || return 1
  wait_mouse term || return 1
  open_windows_panel term 30 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Windows panel' --timeout 5000 >/dev/null
}

# Until the active pane's name bar says ZOOM (1), or no name bar does (0).
wait_zoom() {
  local i
  for i in $(seq 1 50); do
    if "$BACKMUX_TEST_BIN" peek term | grep -q ' ZOOM '; then [ "$1" = 1 ] && return 0; else [ "$1" = 0 ] && return 0; fi
    sleep 0.1
  done
  echo "zoom is not $1" >&2
  "$BACKMUX_TEST_BIN" peek term >&2
  return 1
}

# The zoom bar: Right widens the view to 3 by 2, Down makes it 3 by 3, Up
# twice 3 by 1; the bar's size box shows each. Ctrl-Space z zooms the
# active pane and leaves the size as it is; a change of size ends zoom.
test_zoom_bar_and_z() {
  four_panes || return 1
  out_has '^  2x2  \[' "$BACKMUX_TEST_BIN" peek term || { echo "the size box does not show 2x2" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  zoom_keys Right || return 1
  wait_viewsize "3 2" || return 1
  zoom_keys Down || return 1
  wait_viewsize "3 3" || return 1
  zoom_keys Up Up || return 1
  wait_viewsize "3 1" || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '^  3x1  \[' --timeout 5000 >/dev/null || { echo "the size box does not show 3x1" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_zoom 1 && wait_viewsize "3 1" || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_zoom 0 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_zoom 1 || return 1
  zoom_keys Down || return 1
  wait_zoom 0 && wait_viewsize "3 2" || return 1
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

# 2 by 2 shows window 1; 3 by 2 shows half of window 2 as well, each column
# a third of the screen; past what a 120 by 30 terminal has room for (5 by
# 4), the view stays at 5 by 4 and says so.
test_view_size_capped() {
  four_panes || return 1
  [ "$(mux_viewsize)" = "2 2" ] || { echo "the view does not start at 2 by 2: $(mux_viewsize)" >&2; return 1; }
  zoom_keys Right || return 1
  wait_viewsize "3 2" || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$(pane_cols va)/$(pane_cols vb)/$(pane_cols vc)" = 39/39/40 ] || { echo "the 3 columns are not a third each: va $(pane_cols va), vb $(pane_cols vb), vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  zoom_keys Right Right Right Down Down Down Down || return 1
  wait_viewsize "5 4" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'room for 5×4' --timeout 5000 >/dev/null || { echo "no notice that the terminal has no room" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

# Divider positions belong to the view (docs/view-redesign.md, section 8):
# in the 4 by 4 view the divider between vb and vc dragged right makes vc
# narrow; the 2 by 2 view of window 2 keeps its own, even ratios; back in
# the 4 by 4 view vc is narrow again. Ctrl-Space = shows the grid and back;
# a layout keeps the view's ratios, and loading it brings them back.
test_view_weights_in_proportion() {
  local f="$HOME/.config/backmux/layouts/wv"
  four_panes || return 1
  zoom_keys Right Right Down Down || return 1
  wait_viewsize "4 4" || return 1
  [ "$(pane_cols vc)" = 29 ] || { echo "vc is not a quarter of the screen: $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # the divider between vb and vc (column 60) to column 80: each window keeps equal halves
  "$BACKMUX_TEST_BIN" send term --text $'\033[<0;60;4M\033[<32;70;4M\033[<32;80;4M\033[<0;80;4m' || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 19 ] && [ "$(pane_cols vb)" = 39 ] || { echo "the drag did not move the divider: vb $(pane_cols vb), vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout save wv >/dev/null 2>&1 || return 1
  grep -qx 'view 0 0 4 4' "$f" && grep -qx 'split 0 0 4 4 cols 332 332 168 168 rows 250 250 250 250' "$f" || { echo "the layout did not keep the size and the view's ratios" >&2; cat "$f" >&2; return 1; }
  zoom_keys Left Left Up Up || return 1
  wait_viewsize "2 2" || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 2 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)/$(pane_cols vd)" = 59/60 ] || { echo "the 2 by 2 view of window 2 is not even: vc $(pane_cols vc), vd $(pane_cols vd)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 1 || return 1
  zoom_keys Right Right Down Down || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 19 ] || { echo "the 4 by 4 view did not keep its ratios: vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k = || return 1 # the grid
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 29 ] || { echo "Ctrl-Space = did not show the grid: vc $(pane_cols vc)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k = || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 19 ] || { echo "Ctrl-Space = again did not bring the ratios back: vc $(pane_cols vc)" >&2; return 1; }
  # two presses on the divider (now at column 80) even its sides; loading the layout brings the ratios back
  "$BACKMUX_TEST_BIN" send term --text $'\033[<0;80;4M\033[<0;80;4m\033[<0;80;4M\033[<0;80;4m' || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 29 ] || { echo "two presses on the divider did not even it: vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout load wv >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 19 ] || { echo "loading the layout did not bring back the ratios: vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

pane_rows() {
  "$BACKMUX_TEST_BIN" peek "$1" --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["rows"])'
}

# The person's case: in a 3 by 3 view, ga and gb in window 1 and gc at 5A,
# windows 2 and 4 empty. gc has not grown, so it claims the free quads it
# lines up with, as window 5's [|] or [-] says, and its name bar shows that
# control: [|] (V) takes window 2 above it, and the three stand side by
# side, each the full height; [-] (H) takes window 4 beside it, so gc lies
# across the bottom third and window 1 grows into window 2, with ga and gb
# half the width each. A layout keeps window 5's H. Two panes alone in
# window 1 grow over the free quads and fill the screen. With gc at 5B it
# has grown already, so window 1 takes window 4 instead.
test_view_fill() {
  local f="$HOME/.config/backmux/layouts/gap" c r
  mkdir -p "${f%/*}" || return 1
  printf '# Backmux layout 7\nview 0 0 3 3\npane 1A ga\npane 1B gb\npane 5A gc\n' >"$f" && actor_chown "$HOME/.config" || return 1
  "$BACKMUX_TEST_BIN" -dt --size 120 36 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name gsh /bin/sh </dev/null >/dev/null || return 1
  wait_mouse term || return 1
  "$BACKMUX_TEST_BIN" layout load gap >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 39/39/40 ] && [ "$(pane_rows gc)" = 34 ] || { echo "V: not three side by side: ga $(pane_cols ga), gb $(pane_cols gb), gc $(pane_cols gc)x$(pane_rows gc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" peek term | grep -c '\[[|-]\]')" = 1 ] && out_has '\[|\] ─ 5A ─' "$BACKMUX_TEST_BIN" peek term || { echo "the control is not on gc's name bar alone" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  read -r c r < <(screen_pos term '[|]') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 59/60/120 ] && [ "$(pane_rows ga)/$(pane_rows gc)" = 22/11 ] || { echo "H: not two on top and one across: ga $(pane_cols ga)x$(pane_rows ga), gb $(pane_cols gb), gc $(pane_cols gc)x$(pane_rows gc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout save gap >/dev/null 2>&1 && grep -qx 'wide 5' "$f" || { echo "the layout did not keep window 5's H" >&2; cat "$f" >&2; return 1; }
  printf '# Backmux layout 7\nview 0 0 3 3\npane 1A ga\npane 1B gb\n' >"${f}2" && actor_chown "${f}2" || return 1
  "$BACKMUX_TEST_BIN" layout load gap2 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)/$(pane_cols gb)" = 59/60 ] && [ "$(pane_rows ga)" = 34 ] || { echo "window 1 did not fill the screen: ga $(pane_cols ga)x$(pane_rows ga), gb $(pane_cols gb)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  ! out_has 'No panes here' "$BACKMUX_TEST_BIN" peek term || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # gc at 5B, window 5 H: gc grew into 5A in step 1, so window 1 (V) takes
  # window 4 on its turn and gc grows up into window 2. Window 5's H
  # changes nothing there, so only window 1 shows a control: its H would
  # take window 2 first.
  printf '# Backmux layout 7\nview 0 0 3 3\nwide 5\npane 1A ga\npane 1B gb\npane 5B gc\n' >"${f}3" && actor_chown "${f}3" || return 1
  "$BACKMUX_TEST_BIN" layout load gap3 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 39/39/40 ] && [ "$(pane_rows ga)/$(pane_rows gc)" = 34/34 ] || { echo "at 5B: window 1 did not take window 4: ga $(pane_cols ga)x$(pane_rows ga), gc $(pane_cols gc)x$(pane_rows gc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" peek term | grep -c '\[[|-]\]')" = 1 ] && out_has '\[|\] ━ 1A ━' "$BACKMUX_TEST_BIN" peek term || { echo "at 5B: the control is not on window 1 alone" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ga gb gc gsh term >/dev/null 2>&1 || true
}

# The spec's example (docs/view-redesign.md, section 8, rule 1): a 3 by 3
# view with column ratios 500, 250, 250, ga and gb in window 1 and gc at 5A
# set to [-]. gc lies across the bottom, and window 1 stretches over column
# 3, where no pane is: ga and gb keep their ratio of 500 to 250, two thirds
# and one third of the full width. The bottom band has no divider.
test_view_bands() {
  local f="$HOME/.config/backmux/layouts/band" i
  mkdir -p "${f%/*}" || return 1
  printf '# Backmux layout 7\nview 0 0 3 3\nwide 5\nsplit 0 0 3 3 cols 500 250 250 rows 333 333 334\npane 1A ga\npane 1B gb\npane 5A gc\n' >"$f" && actor_chown "$HOME/.config" || return 1
  "$BACKMUX_TEST_BIN" -dt --size 120 36 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name gsh /bin/sh </dev/null >/dev/null || return 1
  wait_mouse term || return 1
  "$BACKMUX_TEST_BIN" layout load band >/dev/null 2>&1 || return 1
  for i in $(seq 1 50); do [ "$(pane_cols ga 2>/dev/null)" = 79 ] && break; sleep 0.1; done
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 79/40/120 ] || { echo "window 1 did not keep its 2 to 1 split over the full width: ga $(pane_cols ga), gb $(pane_cols gb), gc $(pane_cols gc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ga gb gc gsh term >/dev/null 2>&1 || true
}

# The windows panel's keys (docs/view-redesign.md, section 5), with the
# panel opened by four_panes: ? shows them, and the key that puts them
# away leaves the panel open; 2b] cuts vd, 1c[ pastes it at 1C; Esc with a
# cut held cancels it and leaves the panel open;
# Shift+Right widens the view to 3 by 2; 2a Enter moves the view's
# top-left corner to 2A, as close as the zone allows; a drag on the view's
# corner handle sets its size; 1- and 1| set window 1's control.
test_windows_panel_keys() {
  local i
  four_panes || return 1
  out_has '(?) Help ×' "$BACKMUX_TEST_BIN" peek term || { echo "the windows panel's title bar has no (?) Help" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term '?' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Paste the cut pane at the cursor' --timeout 5000 >/dev/null || { echo "? on the windows panel did not show its keys" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek va | grep -qF '?'; then echo "? reached the pane" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Paste the cut pane at the cursor' || return 1
  out_has 'Windows panel' "$BACKMUX_TEST_BIN" peek term || { echo "closing the keys closed the panel" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 2 b ']' 1 c '[' || return 1
  wait_slots "11A:va 11B:vb 11C:vd 12A:vc " || { echo "2b] then 1c[ did not move vd to 1C" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 1 a ']' -k Escape || return 1
  sleep 0.3
  out_has 'Windows panel' "$BACKMUX_TEST_BIN" peek term || { echo "Esc with a cut held closed the panel" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 2 a '[' || return 1
  sleep 0.3
  [ "$(mux_slots)" = "11A:va 11B:vb 11C:vd 12A:vc " ] || { echo "a cancelled cut was pasted: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k S-Right || return 1
  wait_viewsize "3 2" || return 1
  "$BACKMUX_TEST_BIN" send term 2 a -k Enter || return 1
  for i in $(seq 1 50); do [ "$(mux_viewport)" = "2 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "2 0" ] || { echo "2a Enter did not move the view to 2A: $(mux_viewport)" >&2; return 1; }
  # the corner handle: the view's box spans quads 2 to 4 across and 0 to 1
  # down, its corner at panel cell (40, 6); dragged to (48, 9): 4 by 3
  local c r x y
  read -r c r < <(screen_pos_last term 'Windows panel') || return 1
  x=$((c + 40)) y=$((r + 8)) # 1-based: the title is at (c, r) from 0, the body a row under it
  "$BACKMUX_TEST_BIN" send term --text $'\033[<0;'"$x;$y"$'M\033[<32;'"$((x + 4));$((y + 2))"$'M\033[<32;'"$((x + 8));$((y + 3))"$'M\033[<0;'"$((x + 8));$((y + 3))"'m' || return 1
  wait_viewsize "4 3" || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # Move the view one quad left by its upper-left handle.
  read -r c r < <(screen_pos term '▛') || return 1
  x=$((c + 1)) y=$((r + 1))
  "$BACKMUX_TEST_BIN" send term --text "$(printf '\033[<0;%d;%dM\033[<32;%d;%dM\033[<0;%d;%dm' "$x" "$y" "$((x-8))" "$y" "$((x-8))" "$y")" || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 180 --timeout 5000 || return 1
  [ "$(mux_viewport)" = "1 0" ] && [ "$(mux_viewsize)" = "4 3" ] || return 1
  # 1- sets window 1 to [-], and 1| back to [|]: its control shows which
  "$BACKMUX_TEST_BIN" send term 1 '-' || return 1
  "$BACKMUX_TEST_BIN" wait term --match '[-]' --timeout 5000 >/dev/null || { echo "1- did not set window 1 to [-]" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 1 '|' || return 1
  for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" peek term | grep -qF '[-]' || break; sleep 0.1; done
  if "$BACKMUX_TEST_BIN" peek term | grep -qF '[-]'; then echo "1| did not set window 1 to [|]" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" peek term | grep -q 'Windows panel' || break; sleep 0.1; done
  if "$BACKMUX_TEST_BIN" peek term | grep -q 'Windows panel'; then echo "Esc did not close the panel" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

# The windows panel's cursor never covers a pane's name: its corners go on
# blank cells only. A lone pane fills its window, so the program's name sits
# where the cursor's top-right corner falls.
test_windows_panel_cursor_keeps_names() {
  "$BACKMUX_TEST_BIN" detach --name solo -- sh -c 'echo SOLO-UP; exec cat' >/dev/null || return 1
  start_term term solo 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k w || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Windows panel' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex '┃ +(sh|cat) ' --timeout 5000 >/dev/null || { echo "no cursor, or its corners cover the program's name" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end solo term >/dev/null 2>&1 || true
}

register_view_size_tests() {
  run_test "Divider motion, diagonal travel and view resizing follow the pane geometry" test_motion_geometry
  run_test "A pane expands during travel and the departing pane resumes its full width" test_motion_overlap
  run_test "A view keeps independent divider sizes for each combination of window orientations" test_motion_orientations
  run_test "The active pane passes over its neighbor when they swap" test_motion_swap
  run_test "Window dividers preserve the split inside each window across resizes" test_motion_ratios
  run_test "Windows 1 and 5 keep their controls on their own name bars" test_motion_controls
  run_test "the windows panel's keys: the cursor, a label typed, cut and paste, Esc, Shift+arrows, Enter" test_windows_panel_keys
  run_test "the windows panel's cursor marks its quad without covering a pane's name" test_windows_panel_cursor_keeps_names
  run_test "the view's size: the zoom bar's width and height, capped by the terminal" test_view_size_capped
  run_test "the zoom bar sets width and height, the size box shows them; Ctrl-Space z zooms the active pane; a change of size ends zoom" test_zoom_bar_and_z
  run_test "a view other than 2 by 2 is filled by its panes: a pane that has not grown claims free quads by its window's [|] or [-], shown where it matters; windows grow by turns; a layout keeps it" test_view_fill
  run_test "each band of panes has its own dividers: a window that grew keeps its split by the ratios of the columns its panes own" test_view_bands
  run_test "divider ratios belong to the view: a drag in the 4 by 4 view leaves the 2 by 2 view even; = shows the grid; a layout keeps them" test_view_weights_in_proportion
}
