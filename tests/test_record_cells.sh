# tests/test_record_cells.sh - what the screen recording keeps of each cell
# (src/console/record.c). Sourced by test_backmux.sh, which registers these
# with run_test. Uses THST_TEXT and recording_of from test_record.sh.

# A wide glyph with its first half overwritten: the screen keeps the second
# half, and the recording stores it as an empty cell, because libth requires a
# wide glyph's halves as a pair (§5.7). A recording that broke the pair
# could not be rebuilt past it: a fresh read of a later moment fell back to
# an earlier commit and showed the screen as it was then.
test_recording_overwritten_wide_glyph() {
  [ -x "$THST_TEXT" ] || { echo "thst_text is not built (make test builds it)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --size 20 4 --name widepair -- /bin/sh -c '
    printf "\033[?1049h\033[1;2H漢\033[1;1H字"
    sleep 1.2
    printf "\033[2;1HAFTER-OVERLAP"
    sleep 1.2
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait widepair --timeout 8000 >/dev/null 2>&1 || true
  local f t
  f=$(recording_of widepair)
  t=$("$THST_TEXT" "$f" --when AFTER-OVERLAP) || { echo "the moment after the overlap is not in the recording" >&2; return 1; }
  "$THST_TEXT" "$f" "$t" >"$TEST_ROOT/widepair.frame" || return 1
  sed -n 2,3p "$TEST_ROOT/widepair.frame" >"$TEST_ROOT/widepair.rows"
  printf '字\nAFTER-OVERLAP\n' | cmp -s - "$TEST_ROOT/widepair.rows" || {
    echo "a fresh read after the overwritten halves shows:" >&2
    cat "$TEST_ROOT/widepair.frame" >&2
    return 1
  }
}

# Stacked combining characters: a cell keeps all eight here (up to 30),
# where it kept two before. The live peek (HSNAP3 over the socket), the
# saved screen of the ended process (an HSNAP3 file), and the recording
# (libth's cell text) all show every one, in order.
test_stacked_combining_characters() {
  [ -x "$THST_TEXT" ] || { echo "thst_text is not built (make test builds it)" >&2; return 1; }
  local want
  want=$(printf 'a\314\200\314\201\314\202\314\203\314\204\314\205\314\206\314\207Z STACKED')
  "$BACKMUX_TEST_BIN" detach --size 30 4 --name stacked -- /bin/sh -c '
    printf "a\314\200\314\201\314\202\314\203\314\204\314\205\314\206\314\207Z STACKED"
    sleep 1.5
  ' >/dev/null || return 1
  local i
  for i in $(seq 1 40); do
    "$BACKMUX_TEST_BIN" peek stacked 2>/dev/null | grep -qF "$want" && break
    sleep 0.1
  done
  "$BACKMUX_TEST_BIN" peek stacked | grep -qF "$want" || {
    echo "the live screen lost combining characters:" >&2
    "$BACKMUX_TEST_BIN" peek stacked | od -c | head >&2
    return 1
  }
  "$BACKMUX_TEST_BIN" wait stacked --timeout 8000 >/dev/null 2>&1 || true
  name_ended_soon stacked || return 1
  "$BACKMUX_TEST_BIN" peek stacked | grep -qF "$want" || {
    echo "the saved screen lost combining characters:" >&2
    "$BACKMUX_TEST_BIN" peek stacked 2>&1 | od -c | head >&2
    return 1
  }
  local f t
  f=$(recording_of stacked)
  t=$("$THST_TEXT" "$f" --when STACKED) || { echo "the recording never shows the text" >&2; return 1; }
  "$THST_TEXT" "$f" "$t" | grep -qF "$want" || {
    echo "the recording lost combining characters:" >&2
    "$THST_TEXT" "$f" "$t" | od -c | head >&2
    return 1
  }
}
