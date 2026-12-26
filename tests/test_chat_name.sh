# tests/test_chat_name.sh - the person's chat name: renamed at once, by a
# right-click on it on the bar or by backmux config set chat-name; the old
# name still delivers until the terminal ends. Its conversation log keeps
# each message once. Sourced by test_backmux.sh, which calls
# register_chat_name_tests; its helper out_has and chat_name_on_bar
# (test_screen.sh) are used here. Why a file of its own: the 500-line rule
# (AGENTS.md).

# The column of text $2 on terminal $1's bar, its last row. (backmux shell
# opens with chat up, and its title holds the chat name too.)
bar_col() {
  "$BACKMUX_TEST_BIN" screenshot "$1" --json | python3 -c '
import json, sys
col = json.load(sys.stdin)["lines"][-1].find(sys.argv[1])
print(col)
sys.exit(col < 0)' "$2"
}

# A right-click on the chat name types a new one; Enter renames at once, in
# the config too. backmux config set chat-name renames a running terminal
# as well, and a name a process has is refused. Messages to every old name
# arrive until the terminal ends, and then the old names are gone.
test_chat_name_rename() {
  local c i rc
  "$BACKMUX_TEST_BIN" config set wizard skipped >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" config set bar-layout 'L:counters,chat,info,windows,zones;R:records' >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" config set chat-name firstme >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name cterm -- "$BACKMUX_TEST_REAL_BIN" shell --name cshell /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 50); do [ "$(chat_name_on_bar cterm)" = firstme ] && break; sleep 0.1; done
  [ "$(chat_name_on_bar cterm)" = firstme ] || { echo "the chat name is not firstme" >&2; "$BACKMUX_TEST_BIN" screenshot cterm >&2; return 1; }
  # a right-click on it: the name shows as it is, and typing replaces it
  c=$(bar_col cterm ' firstme ') || return 1
  "$BACKMUX_TEST_BIN" send cterm --mouse "click,$((c + 2)),29,3" || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send cterm --text newme -k Enter || return 1
  for i in $(seq 1 50); do [ "$(chat_name_on_bar cterm)" = newme ] && break; sleep 0.1; done
  [ "$(chat_name_on_bar cterm)" = newme ] || { echo "a right-click and Enter did not rename the chat name" >&2; "$BACKMUX_TEST_BIN" screenshot cterm >&2; return 1; }
  out_has '^newme$' "$BACKMUX_TEST_BIN" config get chat-name || { echo "the config does not keep the new name" >&2; return 1; }
  # the command line renames the running terminal too
  "$BACKMUX_TEST_BIN" config set chat-name thirdme 2>"$TEST_ROOT/rename.err" || { cat "$TEST_ROOT/rename.err" >&2; return 1; }
  grep -q 'from newme to thirdme' "$TEST_ROOT/rename.err" || { cat "$TEST_ROOT/rename.err" >&2; return 1; }
  for i in $(seq 1 50); do [ "$(chat_name_on_bar cterm)" = thirdme ] && break; sleep 0.1; done
  [ "$(chat_name_on_bar cterm)" = thirdme ] || { echo "the terminal did not follow config set chat-name" >&2; "$BACKMUX_TEST_BIN" screenshot cterm >&2; return 1; }
  # a process's name is refused, and nothing changes
  rc=0; "$BACKMUX_TEST_BIN" config set chat-name cshell >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 11 ] || { echo "a process's name was not refused: exit $rc" >&2; return 1; }
  out_has '^thirdme$' "$BACKMUX_TEST_BIN" config get chat-name || return 1
  "$BACKMUX_TEST_BIN" send cterm -k C-Space c || return 1
  "$BACKMUX_TEST_BIN" wait cterm --match 'thirdme chat' --timeout 5000 >/dev/null || { echo "chat's title kept the old name" >&2; "$BACKMUX_TEST_BIN" screenshot cterm >&2; return 1; }
  # messages to both old names and the new one arrive: three new in chat
  for i in firstme newme thirdme; do
    BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg "$i" "to $i" >/dev/null 2>&1 || { echo "a message to $i was not delivered" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" wait cterm --match '3 new' --timeout 5000 >/dev/null || { echo "messages to the old names did not arrive" >&2; "$BACKMUX_TEST_BIN" screenshot cterm >&2; return 1; }
  # the terminal ends: the old names go with it, the current one stays
  "$BACKMUX_TEST_BIN" send cterm -k Escape || return 1
  "$BACKMUX_TEST_BIN" send cterm 'exit' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait cterm --match 'No terminals are attached here' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send cterm -k C-Space x || return 1
  for i in $(seq 1 50); do [ ! -e "$HOME/.local/state/backmux/inbox/firstme.who" ] && break; sleep 0.1; done
  rc=0; BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg firstme "late" >/dev/null 2>&1 || rc=$?
  [ "$rc" -ne 0 ] || { echo "the old name still took messages after the terminal ended" >&2; return 1; }
  rc=0; BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg newme "late" >/dev/null 2>&1 || rc=$?
  [ "$rc" -ne 0 ] || { echo "the second old name still took messages after the terminal ended" >&2; return 1; }
  [ -e "$HOME/.local/state/backmux/inbox/thirdme.who" ] || { echo "the current chat name went too" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end cshell cterm >/dev/null 2>&1 || true
}

# Two terminals both show a message to the person, and the conversation
# log keeps it once, whichever terminal reads it first.
test_chat_log_once() {
  local hex i n=0 log="$HOME/.local/state/backmux/chat/onceme.log"
  "$BACKMUX_TEST_BIN" config set bar-layout 'L:counters,chat,info,windows,zones;R:records' >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" config set chat-name onceme >/dev/null 2>&1 || return 1
  for i in 1 2; do
    "$BACKMUX_TEST_BIN" -dt --size 120 30 --name "lw$i" -- "$BACKMUX_TEST_REAL_BIN" shell --name "lsh$i" /bin/sh </dev/null >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "lw$i" --match 'onceme' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot "lw$i" >&2; return 1; }
  done
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg onceme "said-once" >/dev/null 2>&1 || return 1
  hex=$(printf 'said-once' | od -An -tx1 | tr -d ' \n')
  for i in $(seq 1 50); do n=$(grep -c "$hex" "$log" 2>/dev/null) || n=0; [ "$n" -ge 1 ] && break; sleep 0.1; done
  sleep 1 # both terminals look at the inbox several times a second
  n=$(grep -c "$hex" "$log") || n=0
  [ "$n" = 1 ] || { echo "the conversation log keeps the message $n times" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end lsh1 lsh2 lw1 lw2 >/dev/null 2>&1 || true
}

# While the chat name is renamed, chat/<name>.active is missing for a
# moment (the rename moves it after the name): chat stays up. Only a file
# naming another terminal puts it away.
test_chat_stays_up_without_active() {
  local act="$HOME/.local/state/backmux/chat/upme.active"
  "$BACKMUX_TEST_BIN" config set wizard skipped >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" config set bar-layout 'L:counters,chat,info,windows,zones;R:records' >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" config set chat-name upme >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name uw -- "$BACKMUX_TEST_REAL_BIN" shell --name ush /bin/sh </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait uw --match 'upme' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send uw -k C-Space c || return 1
  "$BACKMUX_TEST_BIN" wait uw --match 'upme chat' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot uw >&2; return 1; }
  [ -s "$act" ] || { echo "chat is up, and $act names no one" >&2; return 1; }
  mv "$act" "$act.away" || return 1
  sleep 1 # the terminal looks four times a second
  "$BACKMUX_TEST_BIN" screenshot uw | grep -q 'upme chat' || { echo "chat went away while the file was missing" >&2; "$BACKMUX_TEST_BIN" screenshot uw >&2; return 1; }
  # a file naming another terminal puts it away
  echo 1 >"$act" || return 1
  for _ in $(seq 1 50); do "$BACKMUX_TEST_BIN" screenshot uw | grep -q 'upme chat' || break; sleep 0.1; done
  if "$BACKMUX_TEST_BIN" screenshot uw | grep -q 'upme chat'; then echo "chat stayed up when another terminal had it" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" end ush uw >/dev/null 2>&1 || true
}

register_chat_name_tests() {
  run_test "the chat name renames at once; old names deliver until the terminal ends" test_chat_name_rename
  run_test "two terminals show a message to the person; the conversation log keeps it once" test_chat_log_once
  run_test "chat stays up while its active file is missing; a file naming another terminal puts it away" test_chat_stays_up_without_active
}
