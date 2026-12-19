# tests/test_chat_aside.sh - the chat window steps aside from the pane a click
# or the focus went to, and comes back on a click on it (src/console/chat_window.c,
# mux_chat_click). Sourced by test_backmux.sh; its helpers (start_term,
# add_pane, screen_pos, wait_mouse) are used here.

# Column and row of chat's title once the screen has stopped moving.
chat_title_at() {
  "$BACKMUX_TEST_BIN" wait term --idle 400 --timeout 5000 >/dev/null 2>&1 || true
  screen_pos term 'chat -> '
}

# How wide the window whose title is on ROW is: from its title to its close control.
chat_width() {
  "$BACKMUX_TEST_BIN" screenshot term --json | python3 -c '
import json, sys
line = json.load(sys.stdin)["lines"][int(sys.argv[1])]
a = line.find("chat -> "); b = line.find("\u00d7", a)
print(b - a) if a >= 0 and b > a else sys.exit(1)' "$1"
}

test_chat_steps_aside_and_comes_back() {
  local col0 row0 col1 row1 col2 row2 w0 w1
  "$BACKMUX_TEST_BIN" detach --name ca -- sh -c 'echo CA-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name cb -- sh -c 'echo CB-UP; exec cat' >/dev/null || return 1
  start_term term ca 120 30 || return 1
  add_pane term CB-UP || return 1
  wait_mouse term || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'chat -> ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  read -r col0 row0 < <(chat_title_at) || return 1
  w0=$(chat_width "$row0") || return 1
  # chat starts at the top right, over the right-hand pane
  [ "$col0" -ge 60 ] || { echo "chat did not start over the right-hand pane (column $col0)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # a click in the left pane: the keyboard and the focus go there; the window,
  # already out of that pane's way at the size it starts at, stays
  "$BACKMUX_TEST_BIN" send term --mouse "click,10,26" || return 1
  read -r col1 row1 < <(chat_title_at) || return 1
  [ "$col1 $row1" = "$col0 $row0" ] || { echo "a click in the pane chat does not cover moved it: $col1 $row1, was $col0 $row0" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # the focus moved by keys (Alt-Right) to the pane it covers: it goes
  "$BACKMUX_TEST_BIN" send term --text $'\e[1;3C' || return 1
  read -r col1 row1 < <(chat_title_at) || return 1
  [ "$col1" -lt 59 ] || { echo "the focus moved to the covered pane left chat over it (column $col1)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" screenshot term | grep -qF 'chat -> ' || { echo "stepping aside closed chat" >&2; return 1; }
  w1=$(chat_width "$row1") || return 1
  [ "$w1" -eq "$w0" ] || { echo "stepping aside changed the window's size: $w1 columns, was $w0" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # a click on the window brings it back where it was
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((col1 + 2)),$((row1 + 3))" || return 1
  read -r col2 row2 < <(chat_title_at) || return 1
  [ "$col2 $row2" = "$col0 $row0" ] || { echo "a click on chat did not bring it back: $col2 $row2, was $col0 $row0" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # one click in the pane it covers, now in focus, moves it again
  "$BACKMUX_TEST_BIN" send term --mouse "click,100,26" || return 1
  read -r col1 row1 < <(chat_title_at) || return 1
  [ "$col1" -lt 59 ] || { echo "one click in the covered pane left chat over it (column $col1)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ca cb term >/dev/null 2>&1 || true
}

register_chat_aside_tests() {
  run_test "a click in a pane the chat window covers moves the window to a corner clear of that pane at the size chat starts at, on the first click and without closing it; so does the focus moving there by keys; a click on the window brings it back" test_chat_steps_aside_and_comes_back
}
