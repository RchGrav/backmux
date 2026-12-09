# tests/test_view_size.sh - the view's size (docs/map-spec.md, section 5):
# the zoom level's slider, on the windows panel and the zoom panel, and its
# keys choose how many quads the screen shows, 1 being zoom; the terminal
# caps it; z goes to the level set last and back; and each zone's column
# weights give the columns in any view their share. Sourced by test_backmux.sh; its
# helpers (start_term, add_pane, mux_slots, wait_mouse) and test_map.sh's
# (wait_slots, screen_pos_last, open_windows_panel) are used here.

# The view's size the workspace reports: N for N by N quads.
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
  echo "the view is $(mux_viewsize) quads across, not $1" >&2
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

# A click on step K (1-6) of the slider on the windows panel's title bar:
# its track starts 29 columns from the panel's left edge.
slider_click() {
  local c r
  read -r c r < <(screen_pos_last term 'Windows panel') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c - 1 + 29 + 3 * ($1 - 1))),$r"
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

# The zoom panel (Ctrl-Space Z): Left steps to 1 by 1, zoom; Right to 3 by
# 3. Ctrl-Space z then goes to 2 by 2 and back to 3 by 3. The windows
# panel's slider is the same setting: at 1 by 1, z goes to 2 by 2 and back
# to zoom, as z did before the slider was moved.
test_zoom_panel_and_z() {
  local i
  four_panes || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Z || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'Zoom {5,}×' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Left || return 1
  wait_zoom 1 || return 1
  "$BACKMUX_TEST_BIN" send term -k Right -k Right || return 1
  wait_zoom 0 && wait_viewsize 3 || return 1
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" peek term | grep -Eq 'Zoom {5,}×' || break; sleep 0.1; done
  if "$BACKMUX_TEST_BIN" peek term | grep -Eq 'Zoom {5,}×'; then echo "Esc did not close the zoom panel" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_viewsize 2 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_viewsize 3 || return 1
  slider_click 1 || return 1
  wait_zoom 1 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_zoom 0 && wait_viewsize 2 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_zoom 1 || return 1
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

# 2 by 2 shows window 1; the slider at 3 shows half of window 2 as well,
# each column a third of the screen; - and + step it; past what a 120 by 30
# terminal has room for (4), the view stays at 4 and says so.
test_view_size_slider() {
  four_panes || return 1
  [ "$(mux_viewsize)" = 2 ] || { echo "the view does not start at 2 by 2: $(mux_viewsize)" >&2; return 1; }
  slider_click 3 || return 1
  wait_viewsize 3 || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$(pane_cols va)/$(pane_cols vb)/$(pane_cols vc)" = 39/40/39 ] || { echo "the 3 columns are not a third each: va $(pane_cols va), vb $(pane_cols vb), vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term - || return 1
  wait_viewsize 2 || return 1
  "$BACKMUX_TEST_BIN" send term + || return 1
  wait_viewsize 3 || return 1
  slider_click 6 || return 1
  wait_viewsize 4 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'room for 4×4' --timeout 5000 >/dev/null || { echo "no notice that the terminal has no room" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

# The person's case: in a 4 by 4 view, vc's column made narrow; shown alone
# in a 2 by 2 view of window 2, vc and vd fill the screen in proportion to
# each other, vc still the narrower. A layout keeps the size and weights.
test_view_weights_in_proportion() {
  local f="$HOME/.config/backmux/layouts/wv"
  four_panes || return 1
  slider_click 4 || return 1
  wait_viewsize 4 || return 1
  [ "$(pane_cols vc)" = 30 ] || { echo "vc is not a quarter of the screen: $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # the line between vb and vc (column 60) to column 80: vc 10 wide, vb 49
  "$BACKMUX_TEST_BIN" send term --text $'\033[<0;60;4M\033[<32;70;4M\033[<32;80;4M\033[<0;80;4m' || return 1
  for i in $(seq 1 50); do [ "$(pane_cols vc)" = 10 ] && break; sleep 0.1; done
  [ "$(pane_cols vc)" = 10 ] && [ "$(pane_cols vb)" = 49 ] || { echo "the drag did not move the line: vb $(pane_cols vb), vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout save wv >/dev/null 2>&1 || return 1
  grep -qx 'view 0 0 4' "$f" && grep -qx 'columns 1000 1772 228 1000 1000 1000' "$f" || { echo "the layout did not keep the size and weights" >&2; cat "$f" >&2; return 1; }
  slider_click 2 || return 1
  wait_viewsize 2 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 2 || return 1
  for i in $(seq 1 50); do [ "$(pane_cols vc)" -lt 40 ] 2>/dev/null && break; sleep 0.1; done
  local c d
  c=$(pane_cols vc) d=$(pane_cols vd)
  [ "$c/$d" = 25/94 ] || { echo "vc and vd are not in proportion: vc $c, vd $d (weights 228 and 1000)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k = || return 1 # even sizes
  for i in $(seq 1 50); do [ "$(pane_cols vc)" = 59 ] && break; sleep 0.1; done
  [ "$(pane_cols vc)" = 59 ] || { echo "Ctrl-Space = did not even them: vc $(pane_cols vc)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout load wv >/dev/null 2>&1 || return 1
  wait_viewsize 4 || return 1
  for i in $(seq 1 50); do [ "$(pane_cols vc)" = 10 ] && break; sleep 0.1; done
  [ "$(pane_cols vc)" = 10 ] || { echo "loading the layout did not bring back the weights: vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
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
  local f="$HOME/.config/backmux/layouts/gap" c r i
  mkdir -p "${f%/*}" || return 1
  printf '# Backmux layout 5\nview 0 0 3\npane 1A ga\npane 1B gb\npane 5A gc\n' >"$f" || return 1
  "$BACKMUX_TEST_BIN" -dt --size 120 36 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name gsh /bin/sh </dev/null >/dev/null || return 1
  wait_mouse term || return 1
  "$BACKMUX_TEST_BIN" layout load gap >/dev/null 2>&1 || return 1
  for i in $(seq 1 50); do [ "$(pane_cols gc 2>/dev/null)" = 39 ] && break; sleep 0.1; done
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 39/40/39 ] && [ "$(pane_rows gc)" = 34 ] || { echo "V: not three side by side: ga $(pane_cols ga), gb $(pane_cols gb), gc $(pane_cols gc)x$(pane_rows gc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" peek term | grep -c '\[[|-]\]')" = 1 ] && out_has '\[|\] ─ 5A ─' "$BACKMUX_TEST_BIN" peek term || { echo "the control is not on gc's name bar alone" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  read -r c r < <(screen_pos term '[|]') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
  for i in $(seq 1 50); do [ "$(pane_cols gc)" = 120 ] && break; sleep 0.1; done
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 59/60/120 ] && [ "$(pane_rows ga)/$(pane_rows gc)" = 21/12 ] || { echo "H: not two on top and one across: ga $(pane_cols ga)x$(pane_rows ga), gb $(pane_cols gb), gc $(pane_cols gc)x$(pane_rows gc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout save gap >/dev/null 2>&1 && grep -qx 'wide 5' "$f" || { echo "the layout did not keep window 5's H" >&2; cat "$f" >&2; return 1; }
  printf '# Backmux layout 5\nview 0 0 3\npane 1A ga\npane 1B gb\n' >"${f}2" || return 1
  "$BACKMUX_TEST_BIN" layout load gap2 >/dev/null 2>&1 || return 1
  for i in $(seq 1 50); do [ "$(pane_cols gb)" = 60 ] && break; sleep 0.1; done
  [ "$(pane_cols ga)/$(pane_cols gb)" = 59/60 ] && [ "$(pane_rows ga)" = 34 ] || { echo "window 1 did not fill the screen: ga $(pane_cols ga)x$(pane_rows ga), gb $(pane_cols gb)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  ! out_has 'No panes here' "$BACKMUX_TEST_BIN" peek term || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # gc at 5B, window 5 H: gc grew into 5A in step 1, so window 1 (V) takes
  # window 4 on its turn and gc grows up into window 2. Window 5's H
  # changes nothing there, so only window 1 shows a control: its H would
  # take window 2 first.
  printf '# Backmux layout 5\nview 0 0 3\nwide 5\npane 1A ga\npane 1B gb\npane 5B gc\n' >"${f}3" || return 1
  "$BACKMUX_TEST_BIN" layout load gap3 >/dev/null 2>&1 || return 1
  for i in $(seq 1 50); do [ "$(pane_rows ga)/$(pane_cols gc)" = 34/39 ] && break; sleep 0.1; done
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 39/40/39 ] && [ "$(pane_rows ga)/$(pane_rows gc)" = 34/34 ] || { echo "at 5B: window 1 did not take window 4: ga $(pane_cols ga)x$(pane_rows ga), gc $(pane_cols gc)x$(pane_rows gc)" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" peek term | grep -c '\[[|-]\]')" = 1 ] && out_has '\[|\] ─ 1A ─' "$BACKMUX_TEST_BIN" peek term || { echo "at 5B: the control is not on window 1 alone" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ga gb gc gsh term >/dev/null 2>&1 || true
}

register_view_size_tests() {
  run_test "the view's size: the windows panel's slider, + and -, capped by the terminal" test_view_size_slider
  run_test "the zoom panel's slider, 1 by 1 to 6 by 6; z goes to the level set last and back to 2 by 2; the windows panel's slider is the same setting" test_zoom_panel_and_z
  run_test "a view past 2 by 2 is filled by its panes: a pane that has not grown claims free quads by its window's [|] or [-], shown where it matters; windows grow by turns; a layout keeps it" test_view_fill
  run_test "column weights: narrow in a 4 by 4 view, in proportion in a 2 by 2 view; = evens them; a layout keeps them" test_view_weights_in_proportion
}
