# Sourced by test_backmux.sh. All recipients are local test harnesses.
chat_expect_text() {
  "$BACKMUX_TEST_BIN" wait "$1" --match "$2" --timeout 5000 >/dev/null ||
    { echo "Missing $2 on $1" >&2; "$BACKMUX_TEST_BIN" screenshot "$1" >&2; return 1; }
}

test_chat_recipients() {
  local b="$BACKMUX_TEST_BIN" name
  fake_harness gemini || return 1
  for name in alpha bravo charlie delta; do
    "$b" detach --name "$name" --size 240 24 -- "$TEST_ROOT/bin/gemini" >/dev/null || return 1
  done
  "$b" detach --name plainapp -- sh -c 'echo PLAIN-UP; exec cat' >/dev/null || return 1
  start_term term plainapp 110 30 || return 1
  "$b" send term -k C-Space -k c || return 1
  chat_expect_text term 'Select recipient' || return 1
  "$b" send term --text charlie -k Enter --text draft3 -k Tab --text bravo -k Enter || return 1
  chat_expect_text term 'chat -> bravo' || return 1
  if "$b" screenshot term | grep -F draft3; then return 1; fi
  "$b" send term --text draft2 -k Tab || return 1
  chat_expect_text term '▸ charlie' || return 1
  "$b" send term -k Enter || return 1
  chat_expect_text term '> draft3' || return 1
  "$b" send term -k Tab -k Enter || return 1
  chat_expect_text term '> draft2' || return 1
  "$b" send term -k Escape || return 1
  chat_expect_text term 'Esc Hide' || return 1
  "$b" send term --text alpha --text ' ' --text charlie --text ' ' || return 1
  chat_expect_text term 'To: alpha, charlie' || return 1
  "$b" send term --text bravo -k Right --text '#picker' -k Enter || return 1
  chat_expect_text term '#picker  To: alpha, charlie | Cc: bravo' || return 1
  "$b" send term -k Enter || return 1
  chat_expect_text term 'chat -> #picker' || return 1
  "$b" send term 'change the picker' --enter || return 1
  for name in alpha charlie; do
    chat_expect_text "$name" '[#picker | To: alpha, charlie | Cc: bravo] change the picker' || return 1
    chat_expect_text term "delivered  $name" || return 1
  done
  chat_expect_text bravo 'For context only.' || return 1
  chat_expect_text term 'delivered  bravo' || return 1
  if "$b" screenshot delta | grep -F 'change the picker'; then return 1; fi
  local aid
  aid=$("$b" inspect alpha | sed -n 's/^  "id": "\(.*\)",$/\1/p')
  [ -n "$aid" ] || return 1
  BACKMUX_ID="$aid" "$b" msg --to :user --cc bravo --channel picker "chan-ok" || return 1
  chat_expect_text term 'chan-ok' || return 1
  BACKMUX_ID="$aid" "$b" msg :user "direct response" || return 1
  chat_expect_text term '+1 new' || return 1
  if "$b" screenshot term | grep -F 'direct response'; then return 1; fi
  "$b" send term -k Tab -k Enter || return 1
  chat_expect_text term '> draft2' || return 1
  "$b" send term -k Tab -k Enter || return 1
  chat_expect_text term 'chat -> #picker' || return 1
  "$b" end charlie >/dev/null || return 1
  "$b" send term 'one unavailable' --enter || return 1
  chat_expect_text term 'failed  charlie' || return 1
  chat_expect_text alpha 'one unavailable' || return 1
  "$b" send term -k Escape || return 1
  chat_expect_text term 'Select recipient' || return 1
  "$b" send term --text picker || return 1
  chat_expect_text term 'Delete Remove' || return 1
  "$b" send term -k Delete || return 1
  chat_expect_text term 'Enter Remove  Esc Cancel' || return 1
  "$b" send term -k Escape || return 1
  chat_expect_text term 'Delete Remove' || return 1
  "$b" send term -k Enter --text 'keep-me' -k Tab --text picker -k Delete || return 1
  chat_expect_text term 'Discard history and draft' || return 1
  "$b" send term -k Escape || return 1
  chat_expect_text term 'Delete Remove' || return 1
  "$b" send term -k Enter || return 1
  chat_expect_text term '> keep-me' || return 1
  "$b" send term -k Tab --text picker -k Delete -k Enter || return 1
  chat_expect_text term 'Search:' || return 1
  wait_gone term '#picker' || return 1
  "$b" send term --text bravo -k Delete || return 1
  chat_expect_text term 'Select a channel or group' || return 1
  "$b" send term -k Enter || return 1
  chat_expect_text term '> draft2' || return 1
  "$b" send term -k Tab --text alpha --text ' ' --text delta --text ' ' -k Enter || return 1
  chat_expect_text term 'To: alpha, delta' || return 1
  "$b" send term -k Tab --text delta -k End -k Delete || return 1
  chat_expect_text term 'Enter Remove  Esc Cancel' || return 1
  "$b" send term -k Enter || return 1
  wait_gone term 'alpha, delta' || return 1
  chat_expect_text term 'Search:' || return 1
  "$b" send term -k Escape || return 1
  wait_gone term 'chat ->' || return 1
  "$b" end alpha bravo delta plainapp term >/dev/null 2>&1 || true
}
