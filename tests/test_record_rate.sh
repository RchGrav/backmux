# tests/test_record_rate.sh - how often the screen recording records
# (src/console/record.c, the recording-rate setting). Sourced by
# test_backmux.sh, which registers these with run_test. Uses THST_TEXT and
# recording_of from test_record.sh.

# Runs a program that writes thousands of times a second for 2.5 seconds,
# and prints the most screens its recording holds in one second.
record_rate_of_writer() {
  "$BACKMUX_TEST_BIN" detach --size 20 4 --name "$1" -- /bin/sh -c '
    printf "\033[?1049h"
    ( i=0; while :; do printf "\033[1;1H%d" "$i"; i=$((i + 1)); done ) & writer=$!
    sleep 2.5
    kill "$writer"
    sleep 1.2
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait "$1" --timeout 10000 >/dev/null 2>&1 || true
  "$THST_TEXT" "$(recording_of "$1")" --most-per-second
}

# The recorder keeps its own time: it records at most once per interval, 32
# times a second by default and 16 with recording-rate 16, however often the
# program writes. The lower bounds show that steady output is recorded in
# most intervals; the upper bounds leave a record for scheduling jitter at a
# second's edge.
test_recording_rate() {
  [ -x "$THST_TEXT" ] || { echo "thst_text is not built (make test builds it)" >&2; return 1; }
  local most
  most=$(record_rate_of_writer rate32) || return 1
  [ "$most" -ge 20 ] && [ "$most" -le 33 ] || {
    echo "the default rate recorded $most screens in one second (expected 20 to 33)" >&2
    return 1
  }
  ! "$BACKMUX_TEST_BIN" config set recording-rate 24 2>/dev/null || { echo "recording-rate accepted 24" >&2; return 1; }
  "$BACKMUX_TEST_BIN" config set recording-rate 16 || return 1
  most=$(record_rate_of_writer rate16) || return 1
  "$BACKMUX_TEST_BIN" config unset recording-rate || return 1
  [ "$most" -ge 10 ] && [ "$most" -le 17 ] || {
    echo "recording-rate 16 recorded $most screens in one second (expected 10 to 17)" >&2
    return 1
  }
}
