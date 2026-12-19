# tests/test_links.sh - Ctrl-click on a web address in a pane opens it
# (src/console/mux_url.c, src/platform/open_url.c). The test build opens no
# browser: it writes each address to BACKMUX_TEST_OPENED. Sourced by
# test_backmux.sh, which calls register_link_click_tests.

test_ctrl_click_opens_a_link() {
  local opened="$(actor_dir)/opened" row col line pre i url='https://example.com/sign-in?code=ab&state=x_1'
  export BACKMUX_TEST_OPENED="$opened"
  "$BACKMUX_TEST_BIN" detach --name lk -- sh -c 'stty -echo; echo READY; exec cat' >/dev/null || return 1
  # two panes, so the terminal draws them (one pane is a plain attach, where
  # the person's terminal sees the program and handles its own links); the
  # address wraps in a pane half as wide
  start_term lkterm lk 60 20 || return 1
  "$BACKMUX_TEST_BIN" send lkterm -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" screenshot lkterm | grep -q '│' && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" send lk "see ($url)." --enter || return 1
  "$BACKMUX_TEST_BIN" send lk 'plain words' --enter || return 1
  "$BACKMUX_TEST_BIN" wait lkterm --match 'plain words' --timeout 5000 >/dev/null || return 1
  # Ctrl-click (button 0 with 16) on the row after the one that starts the address
  row=$("$BACKMUX_TEST_BIN" screenshot lkterm | grep -n 'see (http' | head -1 | cut -d: -f1)
  [ -n "$row" ] || { "$BACKMUX_TEST_BIN" screenshot lkterm >&2; return 1; }
  line=$("$BACKMUX_TEST_BIN" screenshot lkterm | sed -n "${row}p")
  pre=${line%%"see ("*}
  col=$(( ${#pre} + 8 ))
  row=$((row + 1))
  "$BACKMUX_TEST_BIN" send lkterm --text $'\033[<16;'"$col"';'"$row"$'M\033[<16;'"$col"';'"$row"'m' || return 1
  for i in $(seq 1 50); do [ -s "$opened" ] && break; sleep 0.1; done
  [ "$(cat "$opened" 2>/dev/null)" = "$url" ] || { echo "opened: '$(cat "$opened" 2>/dev/null)', not $url" >&2; "$BACKMUX_TEST_BIN" screenshot lkterm >&2; return 1; }
  # Ctrl-click on plain words opens nothing
  row=$("$BACKMUX_TEST_BIN" screenshot lkterm | grep -n 'plain words' | head -1 | cut -d: -f1)
  line=$("$BACKMUX_TEST_BIN" screenshot lkterm | sed -n "${row}p")
  pre=${line%%plain*}
  col=$(( ${#pre} + 3 ))
  "$BACKMUX_TEST_BIN" send lkterm --text $'\033[<16;'"$col"';'"$row"$'M\033[<16;'"$col"';'"$row"'m' || return 1
  sleep 0.5
  [ "$(wc -l <"$opened")" -eq 1 ] || { echo "plain words opened something" >&2; cat "$opened" >&2; return 1; }
  # an OSC 8 link opens its address, whatever its text says
  "$BACKMUX_TEST_BIN" send lk --text $'\033]8;;https://example.org/doc?a=1\033\\Click here\033]8;;\033\\ after' --enter || return 1
  "$BACKMUX_TEST_BIN" wait lkterm --match 'Click here after' --timeout 5000 >/dev/null || return 1
  row=$("$BACKMUX_TEST_BIN" screenshot lkterm | grep -n 'Click here after' | head -1 | cut -d: -f1)
  line=$("$BACKMUX_TEST_BIN" screenshot lkterm | sed -n "${row}p")
  pre=${line%%Click*}
  col=$(( ${#pre} + 3 ))
  "$BACKMUX_TEST_BIN" send lkterm --text $'\033[<16;'"$col"';'"$row"$'M\033[<16;'"$col"';'"$row"'m' || return 1
  for i in $(seq 1 50); do [ "$(wc -l <"$opened")" -ge 2 ] && break; sleep 0.1; done
  [ "$(sed -n 2p "$opened")" = 'https://example.org/doc?a=1' ] || { echo "the OSC 8 link opened '$(sed -n 2p "$opened")'" >&2; return 1; }
  # the text after the link is plain
  col=$(( ${#pre} + 13 ))
  "$BACKMUX_TEST_BIN" send lkterm --text $'\033[<16;'"$col"';'"$row"$'M\033[<16;'"$col"';'"$row"'m' || return 1
  sleep 0.5
  [ "$(wc -l <"$opened")" -eq 2 ] || { echo "text after the link opened something" >&2; cat "$opened" >&2; return 1; }
  unset BACKMUX_TEST_OPENED
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

register_link_click_tests() {
  run_test "links: Ctrl-click on a web address in a pane opens it, without the brackets and full stop around it, and an OSC 8 link opens its address" test_ctrl_click_opens_a_link
}
