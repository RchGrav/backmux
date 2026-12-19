# tests/test_link_chat.sh - linked machines are one person
# (docs/linked-workspaces.md, section 12, rule 8): one chat name, a message
# to the person on the other machine shows here as new, and one chat window
# that moves to the terminal that opens it, with its unsent text. Sourced
# by test_backmux.sh, which calls register_link_chat_tests; link_setup and
# its helpers come from test_link.sh, wait_screen from test_remote.sh,
# fake_harness and chat_name_on_bar from test_screen.sh.

# What each machine's chat holds, for a failure.
link_chat_said() {
  local f
  for f in "$TEST_ROOT"/there/.local/state/backmux/chat/* "$HOME"/.local/state/backmux/chat/*.log* "$(link_store_here)"/chat-* "$(link_store_there)"/*.person "$(link_store_here)"/*.person; do
    [ -f "$f" ] && { echo "== $f" >&2; head -c 600 "$f" >&2; echo >&2; }
  done
  ls "$TEST_ROOT"/there/.local/state/backmux/inbox/ >&2 2>/dev/null
}

link_chat_steps() {
  local i
  link_there config set wizard skipped >/dev/null 2>&1 || return 1
  link_there config set chat-name groupme >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" config set wizard skipped >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" config set chat-name hereme >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name pcws -- "$BACKMUX_TEST_REAL_BIN" shell --name pcsh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait pcws --match 'hereme' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot pcws >&2; return 1; }
  # an agent there, and a message the person had from it there before:
  # history here, not new
  fake_harness gemini || return 1
  link_there -dt --name agentp -- "$TEST_ROOT/bin/gemini" >/dev/null || return 1
  mkdir -p "$TEST_ROOT/there/.local/state/backmux/chat" || return 1
  echo "$(date +%s) < agentp $(printf OLD-WORDS | od -An -tx1 | tr -d ' \n')" >>"$TEST_ROOT/there/.local/state/backmux/chat/groupme.log"
  actor_chown "$TEST_ROOT/there/.local"
  # the machine that links takes the other machine's chat name
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  for i in $(seq 1 100); do [ "$(chat_name_on_bar pcws)" = groupme ] && break; sleep 0.1; done
  [ "$(chat_name_on_bar pcws)" = groupme ] || { echo "the chat name here is not the other machine's" >&2; "$BACKMUX_TEST_BIN" screenshot pcws >&2; return 1; }
  out_has '^groupme$' "$BACKMUX_TEST_BIN" config get chat-name || { echo "the setting keeps another name" >&2; return 1; }
  out_has '^groupme$' link_there config get chat-name || { echo "the other machine's name changed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pcws -k C-Space c || return 1
  # a message to the person there, where no terminal runs, is new here
  BACKMUX_ID= BACKMUX_NAME= link_there msg groupme TO-THE-PERSON >/dev/null 2>"$TEST_ROOT/tp.err" || { cat "$TEST_ROOT/tp.err" >&2; return 1; }
  wait_screen pcws '1 new' || { link_chat_said; return 1; }
  link_wait_file "$(ls "$(link_store_here)"/chat-*.log)" "$(printf OLD-WORDS | od -An -tx1 | tr -d ' \n')" || return 1
  link_wait_file "$(link_store_here)/there.list" " agentp gemini " || return 1
  wait_screen pcws 'agentp@there  Gemini CLI' || return 1
  if "$BACKMUX_TEST_BIN" screenshot pcws | grep 'agentp@there' | grep -q ' new'; then echo "history from there shows as new" >&2; "$BACKMUX_TEST_BIN" screenshot pcws >&2; return 1; fi
  # chat here, on the agent there, with text not sent yet
  "$BACKMUX_TEST_BIN" send pcws --text agentp -k Enter || return 1
  wait_screen pcws '-> agentp@there' || return 1
  "$BACKMUX_TEST_BIN" send pcws --text UNSENT-WORDS || return 1
  wait_screen pcws 'UNSENT-WORDS' || return 1
  # chat opened there moves there, with the text, on the same conversation
  link_there detach --size 120 30 --name pctws -- "$BACKMUX_TEST_REAL_BIN" shell --name pctsh /bin/sh >/dev/null || return 1
  link_there wait pctws --match 'groupme' --timeout 5000 >/dev/null || { link_there screenshot pctws >&2; return 1; }
  link_there send pctws -k C-Space -k c || return 1
  for i in $(seq 1 100); do out_has 'UNSENT-WORDS' link_there screenshot pctws && break; sleep 0.1; done
  out_has 'UNSENT-WORDS' link_there screenshot pctws || { echo "the unsent text did not move there" >&2; link_there screenshot pctws >&2; "$BACKMUX_TEST_BIN" screenshot pcws >&2; return 1; }
  out_has '-> agentp ' link_there screenshot pctws || { echo "chat there is not on agentp" >&2; link_there screenshot pctws >&2; return 1; }
  wait_gone pcws 'UNSENT-WORDS' || { echo "chat here still shows the text" >&2; return 1; }
  # and back: opened here again, chat leaves there
  "$BACKMUX_TEST_BIN" send pcws -k C-Space -k c || return 1
  for i in $(seq 1 100); do out_has 'UNSENT-WORDS' link_there screenshot pctws || break; sleep 0.1; done
  if out_has 'UNSENT-WORDS' link_there screenshot pctws; then echo "chat there stayed open" >&2; link_there screenshot pctws >&2; return 1; fi
  wait_screen pcws 'UNSENT-WORDS' || return 1
}

test_link_one_person() {
  link_setup || return 1
  local rc=0
  link_chat_steps || rc=$?
  "$BACKMUX_TEST_BIN" kill pcws pcsh >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

# Three machines are one person too: this machine links there, then a
# third machine with a name of its own. It takes the third's name, and
# there, which had this machine's name, follows.
link_chat_three_steps() {
  local third="$TEST_ROOT/third" i
  mkdir -p "$third/bin" && chmod 700 "$third" && ln -s "$BACKMUX_TEST_REAL_BIN" "$third/bin/backmux" && actor_chown "$third" || return 1
  "$BACKMUX_TEST_BIN" remote add third -- env HOME="$third" BACKMUX_TEST_INVOKING_HOME="$third" \
    PATH="$third/bin:/usr/bin:/bin" sh -c >/dev/null || return 1
  link_there config set chat-name groupme >/dev/null 2>&1 || return 1
  BACKMUX_ACTOR_HOME="$third" "$BACKMUX_TEST_BIN" config set chat-name thirdme >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  for i in $(seq 1 100); do out_has '^groupme$' "$BACKMUX_TEST_BIN" config get chat-name 2>/dev/null && break; sleep 0.1; done
  out_has '^groupme$' "$BACKMUX_TEST_BIN" config get chat-name || { echo "this machine did not take there's name" >&2; link_chat_said; return 1; }
  "$BACKMUX_TEST_BIN" remote link third >/dev/null || return 1
  for i in $(seq 1 100); do out_has '^thirdme$' link_there config get chat-name 2>/dev/null && break; sleep 0.1; done
  out_has '^thirdme$' "$BACKMUX_TEST_BIN" config get chat-name || { echo "this machine did not take the third machine's name" >&2; link_chat_said; return 1; }
  out_has '^thirdme$' link_there config get chat-name || { echo "there did not follow the new name" >&2; link_chat_said; return 1; }
  out_has '^thirdme$' env BACKMUX_ACTOR_HOME="$third" "$BACKMUX_TEST_BIN" config get chat-name || { echo "the third machine's name changed" >&2; return 1; }
}

test_link_three_one_person() {
  link_setup || return 1
  local rc=0
  link_chat_three_steps || rc=$?
  "$BACKMUX_TEST_BIN" remote unlink third >/dev/null 2>&1 || true
  BACKMUX_ACTOR_HOME="$TEST_ROOT/third" "$BACKMUX_TEST_BIN" remote unlink here >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

link_acp_steps() {
  local harness="$TEST_ROOT/there/review.py"
  cp "$(dirname "${BASH_SOURCE[0]}")/fake_acp_agent.py" "$harness" || return 1
  actor_chown "$harness"
  link_there acp --serve --name reviewer -- python3 "$harness" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 32 --name desk -- "$BACKMUX_TEST_REAL_BIN" shell /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait desk --match 'Keyboard shortcuts' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send desk -k C-Space c || return 1
  "$BACKMUX_TEST_BIN" wait desk --regex 'reviewer@there +Agent' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send desk reviewer --enter || return 1
  "$BACKMUX_TEST_BIN" wait desk --match 'chat -> reviewer@there' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send desk "from-chat" --enter || return 1
  "$BACKMUX_TEST_BIN" send desk -k Escape -k C-Space r || return 1
  "$BACKMUX_TEST_BIN" wait desk --match 'Running' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send desk '/reviewer' --enter || return 1
  "$BACKMUX_TEST_BIN" wait desk --match 'On there:' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send desk -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait desk --match 'from-chat' --timeout 8000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait desk --match 'idle · controller' --timeout 8000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send desk 'from-interface' --enter || return 1
  "$BACKMUX_TEST_BIN" wait desk --match 'Fake reply to from-interface' --timeout 8000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send desk /exit --enter || return 1
  link_there msg reviewer still-running >/dev/null || return 1
  # The reverse arrangement uses the saved transport for a local broker.
  "$BACKMUX_TEST_BIN" acp --serve --host there --name byhost -- python3 "$harness" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 110 26 --name client -- "$BACKMUX_TEST_REAL_BIN" interface -r byhost >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait client --match 'idle · controller' --timeout 8000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send client 'remote-harness' --enter || return 1
  "$BACKMUX_TEST_BIN" wait client --match 'Fake reply to remote-harness' --timeout 8000 >/dev/null
}

test_link_acp() {
  socket_console_only || return $?
  link_setup || return 1
  local rc=0
  link_acp_steps || rc=$?
  if [ "$rc" != 0 ]; then
    "$BACKMUX_TEST_BIN" screenshot client >&2 || true
    "$BACKMUX_TEST_BIN" screenshot desk >&2 || true
    "$BACKMUX_TEST_BIN" logs byhost >&2 || true
  fi
  link_cleanup
  return "$rc"
}

register_link_chat_tests() {
  run_test "Chat and the Record Manager reach a linked ACP broker and a local broker uses a saved remote transport" test_link_acp
  run_test "linked machines are one person: the machine that links takes the other's chat name; a message to the person there is new here; chat opened on one machine leaves the other, with its unsent text" test_link_one_person
  run_test "three linked machines are one person: the machine that links a third takes its name, and the machine it linked first follows" test_link_three_one_person
}
