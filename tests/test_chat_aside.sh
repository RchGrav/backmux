# tests/test_chat_aside.sh - the chat window stays where the user placed it
# across pane clicks and focus changes (never auto-moving or auto-closing).
# Sourced by test_backmux.sh; its helpers (start_term, add_pane, screen_pos,
# wait_mouse) are used here.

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
  local col0 row0 col1 row1 w0 w1
  "$BACKMUX_TEST_BIN" detach --name ca -- sh -c 'echo CA-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name cb -- sh -c 'echo CB-UP; exec cat' >/dev/null || return 1
  start_term term ca 120 30 || return 1
  add_pane term CB-UP || return 1
  wait_mouse term || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'chat -> ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  read -r col0 row0 < <(chat_title_at) || return 1
  w0=$(chat_width "$row0") || return 1
  [ "$col0" -ge 60 ] || { echo "chat did not start over the right-hand pane (column $col0)" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # Clicking the left pane leaves chat in place.
  "$BACKMUX_TEST_BIN" send term --mouse "click,10,26" || return 1
  read -r col1 row1 < <(chat_title_at) || return 1
  [ "$col1 $row1" = "$col0 $row0" ] || { echo "a click in the left pane moved chat: $col1 $row1, was $col0 $row0" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # Moving focus by keys (Alt-Right) to the right pane leaves chat in place and open.
  "$BACKMUX_TEST_BIN" send term --text $'\e[1;3C' || return 1
  read -r col1 row1 < <(chat_title_at) || return 1
  [ "$col1 $row1" = "$col0 $row0" ] || { echo "focus move auto-moved chat: $col1 $row1, was $col0 $row0" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  w1=$(chat_width "$row1") || return 1
  [ "$w1" -eq "$w0" ] || { echo "focus move changed chat width: $w1 columns, was $w0" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # Clicking in the right pane below chat also leaves chat in place.
  "$BACKMUX_TEST_BIN" send term --mouse "click,100,26" || return 1
  read -r col1 row1 < <(chat_title_at) || return 1
  [ "$col1 $row1" = "$col0 $row0" ] || { echo "a click in the right pane auto-moved chat: $col1 $row1, was $col0 $row0" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ca cb term >/dev/null 2>&1 || true
}

register_chat_aside_tests() {
  run_test "chat window stays in place across pane clicks and focus changes without auto-moving or closing" test_chat_steps_aside_and_comes_back
}
