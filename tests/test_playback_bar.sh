# tests/test_playback_bar.sh - the playback bar's progress bar. Sourced by
# test_backmux.sh, which registers these with run_test; its helpers
# (start_term, and wait_ms from test_record.sh) are used here. Why a file
# of its own: the 500-line rule (AGENTS.md) - new tests go in files by area.

# Pane playback of a pane that goes on printing: the recording grows while
# it plays back, but the progress bar keeps the end it opened with, so the
# bar does not move while playback is paused. It used to measure against
# the whole recording so far and jump back each time it read the recording
# again (every 500 ms).
test_playback_bar_keeps_its_end() {
  local before after
  "$BACKMUX_TEST_BIN" detach --size 90 20 --name pg -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pg 'while :; do date +%N; sleep 0.1; done' -k Enter || return 1
  wait_ms pg 4000
  start_term pgterm pg 90 20 || return 1
  "$BACKMUX_TEST_BIN" send pgterm -k C-Space -k ',' && "$BACKMUX_TEST_BIN" wait pgterm --match '◀ 1.00×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pgterm ' ' && "$BACKMUX_TEST_BIN" wait pgterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  before=$("$BACKMUX_TEST_BIN" peek pgterm | tail -1)
  wait_ms pgterm 2500
  after=$("$BACKMUX_TEST_BIN" peek pgterm | tail -1)
  [ "$before" = "$after" ] || { printf 'the paused playback bar moved:\n%s\n%s\n' "$before" "$after" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end pgterm pg >/dev/null 2>&1 || true
}
