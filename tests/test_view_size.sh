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
  "$BACKMUX_TEST_BIN" wait term --match "$ZOOM_HINT" --timeout 5000 >/dev/null || { echo "Ctrl-Space Z did not open the zoom bar" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  for k in "$@"; do "$BACKMUX_TEST_BIN" send term -k "$k" || return 1; done
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" screenshot term | grep -qF "$ZOOM_HINT" || return 0; sleep 0.1; done
  echo "Esc did not close the zoom bar" >&2
  return 1
}

# A pane's width, from its process's screen.
pane_cols() {
  "$BACKMUX_TEST_BIN" screenshot "$1" --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["cols"])'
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
  "$BACKMUX_TEST_BIN" wait term --match 'Window Panel' --timeout 5000 >/dev/null
}

test_attach_here_bash() {
  local b="$BACKMUX_TEST_BIN"
  "$b" detach --size 120 30 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name initial /bin/bash --norc >/dev/null || return 1
  wait_slots "11A:initial " || return 1
  "$b" send term 'remember=preserved; printf "\033[2J\033[HREADY\n"' --enter || return 1
  "$b" wait term --regex '^READY' --timeout 5000 >/dev/null || return 1
  "$b" detach --name target -- sh -c 'echo TARGET-UP; exec cat' mark-target >/dev/null || return 1
  pick_pane term mark-target h || return 1
  wait_slots "11A:target " || return 1
  "$b" send initial 'echo "VALUE-$remember"' --enter || return 1
  "$b" wait initial --match VALUE-preserved --timeout 5000 >/dev/null || return 1
  pick_pane term /bin/bash h || return 1
  wait_slots "11A:initial " || return 1
  "$b" wait term --match VALUE-preserved --timeout 5000 >/dev/null || return 1
  pick_pane term mark-target '[' || return 1
  wait_slots "11A:initial 11D:target " || return 1
  pick_pane term /bin/bash h || return 1
  wait_slots "11D:initial " || return 1
  "$b" send target 'still-detached' --enter || return 1
  "$b" wait target --match still-detached --timeout 5000 >/dev/null || return 1
  "$b" end term initial target >/dev/null 2>&1 || true
}

test_attach_here_plain() {
  local b="$BACKMUX_TEST_BIN" n
  for n in original alternate; do
    "$b" detach --name "$n" -- sh -c "echo $n-UP; exec cat" >/dev/null || return 1
  done
  start_term term original 100 24 || return 1
  "$b" send term -k C-Space -k h || return 1
  "$b" wait term --match 'Attach here' --timeout 5000 >/dev/null || return 1
  "$b" send term -k Enter || return 1
  "$b" wait term --match 'alternate-UP' --timeout 5000 >/dev/null || return 1
  "$b" send term 'plain-input' --enter || return 1
  "$b" wait alternate --match 'plain-input' --timeout 5000 >/dev/null || return 1
  "$b" end term original alternate >/dev/null 2>&1 || true
}

test_attach_here() {
  local b="$BACKMUX_TEST_BIN" n
  for n in first second third; do
    "$b" detach --name "$n" -- sh -c "echo $n-UP; exec cat" "mark-$n" >/dev/null || return 1
  done
  start_term term first 120 30 || return 1
  add_pane term mark-second w1B || return 1
  wait_slots "11A:first 11B:second " || return 1
  "$b" send term -k C-Space -k h || return 1
  "$b" wait term --match 'Attach here' --timeout 5000 >/dev/null || return 1
  out_has 'Record Manager.*Attach here' "$b" screenshot term || return 1
  out_has 'Running.*Ended.*Saved.*Layouts.*Remotes' "$b" screenshot term || return 1
  out_has 'Name.*Command.*State' "$b" screenshot term || return 1
  out_has 'mark-third' "$b" screenshot term || { "$b" screenshot term >&2; return 1; }
  "$b" send term -k Escape || return 1
  wait_gone term 'Attach here' && wait_slots "11A:first 11B:second " || return 1
  "$b" send term -k C-Space -k h -k Enter || return 1
  wait_slots "11A:first 11B:third " || return 1
  "$b" send term 'third-focused' --enter || return 1
  "$b" wait third --match 'third-focused' --timeout 5000 >/dev/null || return 1
  "$b" send second 'still-alive' --enter || return 1
  "$b" send term -k C-Space -k h -k Enter || return 1
  wait_slots "11A:first 11B:second " || return 1
  "$b" wait term --match 'still-alive' --timeout 5000 >/dev/null || return 1
  "$b" send term -k C-Space -k h || return 1
  "$b" wait term --match 'Attach here' --timeout 5000 >/dev/null || return 1
  "$b" end third >/dev/null || return 1
  "$b" send term -k Enter || return 1
  "$b" wait term --match 'no longer available' --timeout 5000 >/dev/null || return 1
  wait_slots "11A:first 11B:second " || return 1
  "$b" end term first second third >/dev/null 2>&1 || true
}

# Until the active pane's name bar says ZOOM (1), or no name bar does (0).
wait_zoom() {
  local i
  for i in $(seq 1 50); do
    if "$BACKMUX_TEST_BIN" screenshot term | grep -q ' ZOOM '; then [ "$1" = 1 ] && return 0; else [ "$1" = 0 ] && return 0; fi
    sleep 0.1
  done
  echo "zoom is not $1" >&2
  "$BACKMUX_TEST_BIN" screenshot term >&2
  return 1
}

# The zoom bar: Right widens the view to 3 by 2, Down makes it 3 by 3, Up
# twice 3 by 1; the bar's size box shows each. Ctrl-Space z zooms the
# active pane and leaves the size as it is; a change of size ends zoom.
test_zoom_bar_and_z() {
  four_panes || return 1
  out_has '^  ≡  ' "$BACKMUX_TEST_BIN" screenshot term || { echo "the Menu button is missing from the bar" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Z || return 1
  "$BACKMUX_TEST_BIN" wait term --match ' 2x2 ' --timeout 5000 >/dev/null || { echo "the zoom bar does not show 2x2" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  zoom_keys Right || return 1
  wait_viewsize "3 2" || return 1
  zoom_keys Down || return 1
  wait_viewsize "3 3" || return 1
  zoom_keys Up Up || return 1
  wait_viewsize "3 1" || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Z || return 1
  "$BACKMUX_TEST_BIN" wait term --match ' 3x1 ' --timeout 5000 >/dev/null || { echo "the zoom bar does not show 3x1" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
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
  wait_viewsize "3 2" || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  [ "$(pane_cols va)/$(pane_cols vb)/$(pane_cols vc)" = 39/39/40 ] || { echo "the 3 columns are not a third each: va $(pane_cols va), vb $(pane_cols vb), vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  zoom_keys Right Right Right Down Down Down Down || return 1
  wait_viewsize "5 4" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'room for 5×4' --timeout 5000 >/dev/null || { echo "no notice that the terminal has no room" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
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
  # four_panes leaves the Window Panel open. Close it before using its toggle below.
  "$BACKMUX_TEST_BIN" send term -k C-Space -k w || return 1
  wait_gone term "Window Panel" || return 1
  zoom_keys Right Right Down Down || return 1
  wait_viewsize "4 4" || return 1
  [ "$(pane_cols vc)" = 29 ] || { echo "vc is not a quarter of the screen: $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # the divider between vb and vc (column 60) to column 80: each window keeps equal halves
  "$BACKMUX_TEST_BIN" send term --text $'\033[<0;60;4M\033[<32;70;4M\033[<32;80;4M\033[<0;80;4m' || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 19 ] && [ "$(pane_cols vb)" = 39 ] || { echo "the drag did not move the divider: vb $(pane_cols vb), vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout save wv >/dev/null 2>&1 || return 1
  grep -qx 'view 0 0 4 4' "$f" && grep -qx 'split 0 0 4 4 cols 332 332 168 168 rows 250 250 250 250' "$f" || { echo "the layout did not keep the size and the view's ratios" >&2; cat "$f" >&2; return 1; }
  zoom_keys Left Left Up Up || return 1
  wait_viewsize "2 2" || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 2 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)/$(pane_cols vd)" = 59/60 ] || { echo "the 2 by 2 view of window 2 is not even: vc $(pane_cols vc), vd $(pane_cols vd)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 1 || return 1
  zoom_keys Right Right Down Down || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 19 ] || { echo "the 4 by 4 view did not keep its ratios: vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k = || return 1 # the grid
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 29 ] || { echo "Ctrl-Space = did not show the grid: vc $(pane_cols vc)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k = || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 19 ] || { echo "Ctrl-Space = again did not bring the ratios back: vc $(pane_cols vc)" >&2; return 1; }
  # two presses on the divider (now at column 80) even its sides; loading the layout brings the ratios back
  "$BACKMUX_TEST_BIN" send term --text $'\033[<0;80;4M\033[<0;80;4m\033[<0;80;4M\033[<0;80;4m' || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 29 ] || { echo "two presses on the divider did not even it: vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout load wv >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols vc)" = 19 ] || { echo "loading the layout did not bring back the ratios: vc $(pane_cols vc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

pane_rows() {
  "$BACKMUX_TEST_BIN" screenshot "$1" --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["rows"])'
}

# Pane 5 chooses which empty neighbor to use. The two processes
# in pane 1 keep equal widths when their pane expands.
test_view_fill() {
  local f="$HOME/.config/backmux/layouts/gap" c r
  mkdir -p "${f%/*}" || return 1
  printf '# Backmux layout 7\nview 0 0 3 3\npane 1A ga\npane 1B gb\npane 5A gc\n' >"$f" && actor_chown "$HOME/.config" || return 1
  "$BACKMUX_TEST_BIN" -dt --size 120 36 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name gsh /bin/sh </dev/null >/dev/null || return 1
  wait_mouse term || return 1
  "$BACKMUX_TEST_BIN" layout load gap >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 39/39/40 ] && [ "$(pane_rows gc)" = 34 ] || { echo "V: not three side by side: ga $(pane_cols ga), gb $(pane_cols gb), gc $(pane_cols gc)x$(pane_rows gc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" screenshot term | grep -c '\[[|-]\]')" = 1 ] && out_has '\[|\] ─ 5A ─' "$BACKMUX_TEST_BIN" screenshot term || { echo "the control is not on gc's name bar alone" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  read -r c r < <(screen_pos term '[|]') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 1)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 59/60/120 ] && [ "$(pane_rows ga)/$(pane_rows gc)" = 22/11 ] || { echo "H: not two on top and one across: ga $(pane_cols ga)x$(pane_rows ga), gb $(pane_cols gb), gc $(pane_cols gc)x$(pane_rows gc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout save gap >/dev/null 2>&1 && grep -qx 'wide 5' "$f" || { echo "the layout did not keep window 5's H" >&2; cat "$f" >&2; return 1; }
  printf '# Backmux layout 7\nview 0 0 3 3\npane 1A ga\npane 1B gb\n' >"${f}2" && actor_chown "${f}2" || return 1
  "$BACKMUX_TEST_BIN" layout load gap2 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)/$(pane_cols gb)" = 59/60 ] && [ "$(pane_rows ga)" = 34 ] || { echo "window 1 did not fill the screen: ga $(pane_cols ga)x$(pane_rows ga), gb $(pane_cols gb)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  ! out_has 'No processes here' "$BACKMUX_TEST_BIN" screenshot term || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # The window clips out the home at 5B, so pane 1 chooses first.
  printf '# Backmux layout 7\nview 0 0 3 3\nwide 5\npane 1A ga\npane 1B gb\npane 5B gc\n' >"${f}3" && actor_chown "${f}3" || return 1
  "$BACKMUX_TEST_BIN" layout load gap3 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 39/39/40 ] && [ "$(pane_rows ga)/$(pane_rows gc)" = 34/34 ] || { echo "at 5B: window 1 did not take window 4: ga $(pane_cols ga)x$(pane_rows ga), gc $(pane_cols gc)x$(pane_rows gc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" screenshot term | grep -c '\[[|-]\]')" = 1 ] && out_has '\[|\] ━ 1A ━' "$BACKMUX_TEST_BIN" screenshot term || { echo "at 5B: the control is not on window 1 alone" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ga gb gc gsh term >/dev/null 2>&1 || true
}

# Dragging the window into empty panes must preserve both internal
# dividers. Check the sizes received by all four shells after each drag.
test_view_four_equal() {
  local b="$BACKMUX_TEST_BIN" d="$HOME/.config/backmux/layouts" c r n x y cols rows
  mkdir -p "$d" || return 1
  printf '# Backmux layout 7\nview 0 0 2 2\npane 1A qa\npane 1B qb\npane 1C qc\npane 1D qd\n' >"$d/four" || return 1
  actor_chown "$HOME/.config" || return 1
  "$b" config set slide off || return 1
  "$b" config set bar-layout 'L:windows,zones;R:records,equal,help' >/dev/null || return 1
  "$b" -dt --size 252 59 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name initial /bin/sh || return 1
  "$b" wait term --match initial --timeout 5000 || return 1
  "$b" layout load four || return 1
  "$b" wait term --match '1D' --timeout 5000 || return 1
  "$b" send term -k C-Space -k = -k C-Space -k w || return 1
  "$b" wait term --match 'Window Panel' --timeout 5000 || return 1
  read -r c r < <(screen_pos_last term 'Window Panel') || return 1
  for n in 2 3 4 5 6; do
    # The panel body begins one column left and one row below its title.
    x=$((c - 1 + 8*n)) y=$((r + 1 + 3*n))
    if [ "$n" -gt 2 ]; then
      "$b" send term --mouse "press,$((x-8)),$((y-3))" --mouse "drag,$x,$y" --mouse "release,$x,$y" || return 1
      wait_mouse term && "$b" wait term --idle 160 --timeout 5000 || return 1
    fi
    cols="$(pane_cols qa)/$(pane_cols qb)/$(pane_cols qc)/$(pane_cols qd)"
    rows="$(pane_rows qa)/$(pane_rows qb)/$(pane_rows qc)/$(pane_rows qd)"
    [ "$cols" = 125/126/125/126 ] && [ "$rows" = 28/28/28/28 ] ||
      { echo "Window ${n}x${n} has widths $cols and heights $rows" >&2; "$b" screenshot term --ruler >&2; return 1; }
  done
  "$b" end term initial qa qb qc qd >/dev/null 2>&1 || true
}

# The three processes in pane 1 must share the expanded rectangle.
# Pane 5 can take the right column or bottom row of panes.
test_view_pane_expansion() {
  local b="$BACKMUX_TEST_BIN" d="$HOME/.config/backmux/layouts" n x y
  mkdir -p "$d" || return 1
  for n in 3 4; do
    printf '# Backmux layout 7\nview 0 0 %d %d\nwide 1\nwide 5\npane 1A ga\npane 1B gb\npane 1D gd\npane 5A ge\n' "$n" "$n" >"$d/expand$n"
  done
  actor_chown "$HOME/.config" || return 1
  "$b" config set slide off || return 1
  "$b" config set bar-layout 'L:windows,zones;R:records,equal,help' >/dev/null || return 1
  "$b" -dt --size 252 59 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name initial /bin/sh || return 1
  "$b" wait term --match initial --timeout 5000 || return 1
  for n in 3 4; do
    "$b" layout load "expand$n" || return 1
    "$b" wait term --match 'ge ' --timeout 5000 || return 1
    "$b" send term -k C-Space -k = || return 1
    "$b" wait term --match 'Equal splits' --timeout 5000 || return 1
    [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gd)/$(pane_cols ge)" = 125/126/252/252 ] || return 1
    ! out_has 'No processes here' "$b" screenshot term || return 1
    "$b" send term --mouse press,125,5 --mouse drag,150,5 --mouse release,150,5 || return 1
    "$b" wait term --regex '^.{150}[│┃]' --timeout 5000 || return 1
    [ "$(pane_cols ga)/$(pane_cols gb)" = 150/101 ] || return 1
    read -r x y < <(screen_pos_last term ' = ') || return 1
    "$b" send term --mouse "click,$((x+1)),$y" || return 1
    "$b" wait term --regex '^.{125}[│┃]' --timeout 5000 || return 1
    [ "$(pane_cols ga)/$(pane_cols gb)" = 125/126 ] || return 1
    "$b" send term --mouse "click,$((x+1)),$y" || return 1
    "$b" wait term --match 'Custom splits' --timeout 5000 || return 1
    [ "$(pane_cols ga)/$(pane_cols gb)" = 150/101 ] || return 1
    "$b" send term --mouse "click,$((x+1)),$y" || return 1
    "$b" wait term --match 'Equal splits' --timeout 5000 || return 1
    "$b" send term -k C-Space -k w || return 1
    "$b" wait term --match 'Window Panel' --timeout 5000 || return 1
    read -r x y < <(screen_pos_last term '[-]') || return 1
    "$b" send term --mouse "click,$((x+1)),$y" || return 1
    "$b" wait term --match '[|]' --timeout 5000 || return 1
    "$b" send term 1 '|' -k Escape || return 1
    wait_gone term 'Window Panel' || return 1
    [ "$(pane_rows ga)/$(pane_rows gb)/$(pane_rows gd)/$(pane_rows ge)" = 57/28/28/57 ] || return 1
    ! out_has 'No processes here' "$b" screenshot term || return 1
  done
  "$b" end term ga gb gd ge initial >/dev/null 2>&1 || true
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
  [ "$(pane_cols ga)/$(pane_cols gb)/$(pane_cols gc)" = 79/40/120 ] || { echo "window 1 did not keep its 2 to 1 split over the full width: ga $(pane_cols ga), gb $(pane_cols gb), gc $(pane_cols gc)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ga gb gc gsh term >/dev/null 2>&1 || true
}

# The Window Panel's keys (docs/view-redesign.md, section 5), with the
# panel opened by four_panes: ? shows them, and the key that puts them
# away leaves the panel open; 2b] cuts vd, 1c[ pastes it at 1C; Esc with a
# cut held cancels it and leaves the panel open;
# Shift+Right widens the view to 3 by 2; 2a Enter moves the view's
# top-left corner to 2A, as close as the zone allows; a drag on the view's
# corner handle sets its size; 1- and 1| set window 1's control.
test_windows_panel_keys() {
  local i
  four_panes || return 1
  out_has '(?) Help  ◇  −  ×' "$BACKMUX_TEST_BIN" screenshot term || { echo "the Window Panel's title bar has no (?) Help" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term '?' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Paste it at the selected subquad' --timeout 5000 >/dev/null || { echo "? on the Window Panel did not show its keys" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot va | grep -qF '?'; then echo "? reached the pane" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Paste it at the selected subquad' || return 1
  out_has 'Window Panel' "$BACKMUX_TEST_BIN" screenshot term || { echo "closing the keys closed the panel" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 2 b ']' 1 c '[' || return 1
  wait_slots "11A:va 11B:vb 11C:vd 12A:vc " || { echo "2b] then 1c[ did not move vd to 1C" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 1 a ']' -k Escape || return 1
  sleep 0.3
  out_has 'Window Panel' "$BACKMUX_TEST_BIN" screenshot term || { echo "Esc with a cut held closed the panel" >&2; return 1; }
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
  read -r c r < <(screen_pos_last term 'Window Panel') || return 1
  x=$((c + 40)) y=$((r + 8)) # 1-based: the title is at (c, r) from 0, the body a row under it
  "$BACKMUX_TEST_BIN" send term --text $'\033[<0;'"$x;$y"$'M\033[<32;'"$((x + 4));$((y + 2))"$'M\033[<32;'"$((x + 8));$((y + 3))"$'M\033[<0;'"$((x + 8));$((y + 3))"'m' || return 1
  wait_viewsize "4 3" || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # Move the window one subquad left by the top center handle.
  read -r c r < <(screen_pos term '███') || return 1
  x=$((c + 1)) y=$((r + 1))
  "$BACKMUX_TEST_BIN" send term --text "$(printf '\033[<0;%d;%dM\033[<32;%d;%dM\033[<0;%d;%dm' "$x" "$y" "$((x-8))" "$y" "$((x-8))" "$y")" || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 180 --timeout 5000 || return 1
  [ "$(mux_viewport)" = "1 0" ] && [ "$(mux_viewsize)" = "4 3" ] || return 1
  # 1- sets window 1 to [-], and 1| back to [|]: its control shows which
  "$BACKMUX_TEST_BIN" send term 1 '-' || return 1
  "$BACKMUX_TEST_BIN" wait term --match '[-]' --timeout 5000 >/dev/null || { echo "1- did not set window 1 to [-]" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 1 '|' || return 1
  for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" screenshot term | grep -qF '[-]' || break; sleep 0.1; done
  if "$BACKMUX_TEST_BIN" screenshot term | grep -qF '[-]'; then echo "1| did not set window 1 to [|]" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" screenshot term | grep -q 'Window Panel' || break; sleep 0.1; done
  if "$BACKMUX_TEST_BIN" screenshot term | grep -q 'Window Panel'; then echo "Esc did not close the panel" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

# The selected subquad keeps the program name and the same green as the other map.
test_windows_panel_cursor_keeps_names() {
  local dir
  "$BACKMUX_TEST_BIN" -dt --name term --size 120 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name solo /bin/sh || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'solo' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k w || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Window Panel' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex '┃ +sh ' --timeout 5000 >/dev/null || { echo "missing program name in the selected subquad" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k t || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  dir=$(actor_dir) || return 1
  # The diagnostic cursor ring can cover a sampled cell in the selected subquad.
  "$BACKMUX_TEST_BIN" screenshot term --image "$dir/maps.png" --scale 1 --no-footer --no-cursor-ring || return 1
  "$BACKMUX_TEST_BIN" screenshot term --json >"$dir/maps.json" || return 1
  python3 - "$dir/maps.png" "$dir/maps.json" <<'PY' || return 1
import json, struct, sys, zlib
screen = json.load(open(sys.argv[2]))
data = open(sys.argv[1], "rb").read()
w, h = struct.unpack(">II", data[16:24])
pos, idat = 8, bytearray()
while pos < len(data):
    n, = struct.unpack_from(">I", data, pos)
    if data[pos + 4:pos + 8] == b"IDAT":
        idat.extend(data[pos + 8:pos + 8 + n])
    pos += n + 12
raw = zlib.decompress(idat)

def color(label, dy, dx=0):
    row, col = next((i, line.index(label)) for i, line in enumerate(screen["lines"]) if label in line)
    # Sample the top of the cell, allowing for the ruler and the PNG Sub filter.
    y = h - (screen["rows"] - row - dy) * 16 + 1
    x = w - (screen["cols"] - col - dx) * 8 + 1
    start = y * (3 * w + 1)
    assert raw[start] == 1
    return tuple(sum(raw[start + 1 + k:start + 1 + 3 * (x + 1):3]) % 256 for k in range(3))

green = color("Terminal zones", 2)
assert green[1] > max(green[0], green[2]), green
for dy in (2, 3):
    assert all(color("Window Panel", dy, dx) == green for dx in range(7)), "Window Panel selection differs"
# The second cell of each button is blank when only 1A is occupied.
assert color("⠁⠀ ⠁⠀", 0, 1) == green == color("⠁⠀ ⠁⠀", 0, 4), "Map buttons differ"
PY
  "$BACKMUX_TEST_BIN" end solo term >/dev/null 2>&1 || true
}

# Coordinates are relative to the top left of the Window Panel grid.
drag_window_handle() {
  local c r x y tx ty got
  read -r c r < <(screen_pos_last term 'Window Panel') || return 1
  x=$((c + $1)) y=$((r + 2 + $2))
  tx=$((x + $3)) ty=$((y + $4))
  "$BACKMUX_TEST_BIN" send term --text "$(printf '\033[<0;%d;%dM\033[<32;%d;%dM\033[<0;%d;%dm' "$x" "$y" "$tx" "$ty" "$tx" "$ty")" || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 150 --timeout 5000 || return 1
  got="$(mux_viewport) $(mux_viewsize)"
  [ "$got" = "$5" ] || { echo "drag from $1,$2 gave x y width height $got, expected $5" >&2; "$BACKMUX_TEST_BIN" screenshot term --ruler >&2; return 1; }
}

test_window_panel_double_click_zoom() {
  local c r zoom
  four_panes || return 1
  for zoom in 1 0; do
    read -r c r < <(screen_pos_last term 'va') || return 1
    "$BACKMUX_TEST_BIN" send term --mouse "click,$c,$r" --mouse "click,$c,$r" || return 1
    wait_zoom "$zoom" && wait_screen term 'Window Panel' || return 1
    ! out_has 'Zoom off' "$BACKMUX_TEST_BIN" screenshot term || return 1
  done
  drag_window_handle 1 0 8 3 '1 1 1 1' || return 1
  out_has '██━███━██' "$BACKMUX_TEST_BIN" screenshot term || return 1
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

test_windows_panel_handles() {
  four_panes || return 1
  # Shrink from the inner cell of the top left pair. Each gap must
  # remain one cell wide at the minimum size.
  drag_window_handle 1 0 8 3 '1 1 1 1' || return 1
  out_has '██━███━██' "$BACKMUX_TEST_BIN" screenshot term || return 1
  # Move from the leftmost cell of the center handle, then resize from
  # the top right, bottom left and bottom right in turn.
  drag_window_handle 11 3 8 3 '2 2 1 1' || return 1
  drag_window_handle 23 6 8 -3 '2 1 2 2' || return 1
  drag_window_handle 17 9 -8 3 '1 1 3 3' || return 1
  drag_window_handle 31 12 -16 -6 '1 1 1 1' || return 1
  drag_window_handle 13 3 -32 -12 '0 0 1 1' || return 1
  "$BACKMUX_TEST_BIN" end va vb vc vd term >/dev/null 2>&1 || true
}

# The window starts at 1D. Pane 2 shows the process from 2A in its
# lower half, but 4B has first choice of the empty area in pane 5.
test_view_clipped_home() {
  local b="$BACKMUX_TEST_BIN" d="$HOME/.config/backmux/layouts" mode top bottom left right
  mkdir -p "$d" || return 1
  printf '# Backmux layout 7\nview 1 1 3 3\npane 1D tuned_lizard\npane 2A urban_bronze\npane 3C ready_hatch\npane 4B quantum_giant\n' >"$d/clip" || return 1
  actor_chown "$HOME/.config" || return 1
  "$b" config set slide off || return 1
  "$b" config set bar-layout 'L:windows,zones;R:records,equal,help' >/dev/null || return 1
  "$b" -dt --size 252 59 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name initial /bin/sh || return 1
  "$b" wait term --match initial --timeout 5000 || return 1
  "$b" layout load clip || return 1
  "$b" wait term --match quantum_giant --timeout 5000 || return 1
  for mode in default equal; do
    if [ "$mode" = equal ]; then
      "$b" send term -k C-Space -k = || return 1
      "$b" wait term --match 'Equal splits' --timeout 5000 || return 1
    fi
    top=$(pane_rows tuned_lizard) || return 1
    bottom=$(pane_rows quantum_giant) || return 1
    left=$(pane_cols tuned_lizard) || return 1
    right=$(pane_cols urban_bronze) || return 1
    [ "$(pane_rows urban_bronze)" = "$top" ] && [ "$(pane_cols quantum_giant)" = 252 ] || return 1
    (( top + bottom == 56 && top >= 18 && top <= 19 )) || return 1
    (( left + right == 251 && left >= 83 && left <= 84 )) || return 1
  done
  "$b" end term initial tuned_lizard urban_bronze ready_hatch quantum_giant >/dev/null 2>&1 || true
}

test_view_worker_stack() {
  local b="$BACKMUX_TEST_BIN" d="$HOME/.config/backmux/layouts" n mode i rows sum low high
  mkdir -p "$d" || return 1
  cp "$(dirname "${BASH_SOURCE[0]}")"/../docs/layouts/team{5,6} "$d/" || return 1
  actor_chown "$HOME/.config" || return 1
  "$b" config set slide off || return 1
  "$b" -dt --size 201 73 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name initial /bin/sh || return 1
  "$b" wait term --match initial --timeout 5000 || return 1
  for n in 5 6; do
    "$b" layout load "team$n" || return 1
    "$b" wait term --match "worker$n" --timeout 5000 || return 1
    for mode in default equal; do
      if [ "$mode" = equal ]; then
        "$b" send term -k C-Space -k = || return 1
        "$b" wait term --match 'Equal splits' --timeout 5000 || return 1
      fi
      [ "$(pane_cols lead)/$(pane_rows lead)" = 100/71 ] || return 1
      sum=0 low=71 high=0
      for ((i=1; i<=n; i++)); do
        [ "$(pane_cols "worker$i")" = 100 ] || return 1
        rows=$(pane_rows "worker$i") || return 1
        sum=$((sum + rows))
        if (( rows < low )); then low=$rows; fi
        if (( rows > high )); then high=$rows; fi
      done
      (( high - low <= 1 && sum + n - 1 == 71 )) || { "$b" screenshot term --ruler >&2; return 1; }
    done
  done
  "$b" end term initial lead worker{1..6} >/dev/null 2>&1 || true
}

register_view_size_tests() {
  run_test "A visible home has priority over a clipped neighbor when panes expand" test_view_clipped_home
  run_test "A full-height lead shares the window with five or six evenly stacked workers" test_view_worker_stack
  run_test "Double-click toggles zoom without a title button and restores drag handles" test_window_panel_double_click_zoom
  run_test "Window Panel moves from the center and resizes from every corner" test_windows_panel_handles
  run_test "Zoom animates without intermediate PTY resizes, cancels cleanly mid-flight, and commits once on settle" test_motion_zoom
  run_test "Resizing the terminal keeps the zoomed pane visible and receiving input" test_zoomed_terminal_resize
  run_test "Switching zones skips the slide in both directions" test_motion_zone
  run_test "Resizing an attached alternate screen preserves each row" test_motion_alt_resize
  run_test "Divider motion, diagonal travel and view resizing follow the pane geometry" test_motion_geometry
  run_test "The incoming pane receives its final size and the hidden pane keeps its last size" test_motion_overlap
  run_test "A view keeps independent divider sizes for each combination of window orientations" test_motion_orientations
  run_test "The active pane passes over its neighbor when they swap" test_motion_swap
  run_test "Window dividers preserve the split inside each window across resizes" test_motion_ratios
  run_test "Windows 1 and 5 keep their controls on their own name bars" test_motion_controls
  run_test "the Window Panel's keys: the cursor, a label typed, cut and paste, Esc, Shift+arrows, Enter" test_windows_panel_keys
  run_test "the Window Panel's cursor marks its subquad without covering a process's name" test_windows_panel_cursor_keeps_names
  run_test "attach here swaps a detached terminal into the active slot and back" test_attach_here
  run_test "attach here can replace a single plain attachment" test_attach_here_plain
  run_test "attach here replaces Bash and brings an already mapped session into the current slot" test_attach_here_bash
  run_test "the view's size: the zoom bar's width and height, capped by the terminal" test_view_size_capped
  run_test "the zoom bar sets width and height, the size box shows them; Ctrl-Space z zooms the active pane; a change of size ends zoom" test_zoom_bar_and_z
  run_test "Four shells in one pane retain equal splits as the window grows from 2x2 to 6x6" test_view_four_equal
  run_test "Panes expand as rectangles and retain equal internal splits in 3x3 and 4x4 windows" test_view_pane_expansion
  run_test "Pane orientation controls expansion when the home is visible" test_view_fill
  run_test "each band of panes has its own dividers: a window that grew keeps its split by the ratios of the columns its panes own" test_view_bands
  run_test "divider ratios belong to the view: a drag in the 4 by 4 view leaves the 2 by 2 view even; = shows the grid; a layout keeps them" test_view_weights_in_proportion
}
