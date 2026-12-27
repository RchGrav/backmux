# tests/test_record_cells.sh - what the screen recording keeps of each cell
# and each move (src/console/record.c, record_moves.c). Sourced by
# test_backmux.sh, which registers these with run_test. Uses TH6_TEXT and
# recording_of from test_record.sh, and tests/html_screens.py, which reads
# an HTML export with the page's own reader and needs node.

# A wide glyph with its first half overwritten: the screen keeps the second
# half, and the recording stores it as an empty cell, because libth requires a
# wide glyph's halves as a pair (§5.7). A recording that broke the pair
# could not be rebuilt past it: a fresh read of a later moment fell back to
# an earlier commit and showed the screen as it was then.
test_recording_overwritten_wide_glyph() {
  [ -x "$TH6_TEXT" ] || { echo "th6_text is not built (make test builds it)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --size 20 4 --name widepair -- /bin/sh -c '
    printf "\033[?1049h\033[1;2H漢\033[1;1H字"
    sleep 1.2
    printf "\033[2;1HAFTER-OVERLAP"
    sleep 1.2
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait widepair --timeout 8000 >/dev/null 2>&1 || true
  local f t
  f=$(recording_of widepair)
  t=$("$TH6_TEXT" "$f" --when AFTER-OVERLAP) || { echo "the moment after the overlap is not in the recording" >&2; return 1; }
  "$TH6_TEXT" "$f" "$t" >"$TEST_ROOT/widepair.frame" || return 1
  sed -n 2,3p "$TEST_ROOT/widepair.frame" >"$TEST_ROOT/widepair.rows"
  printf '字\nAFTER-OVERLAP\n' | cmp -s - "$TEST_ROOT/widepair.rows" || {
    echo "a fresh read after the overwritten halves shows:" >&2
    cat "$TEST_ROOT/widepair.frame" >&2
    return 1
  }
}

# Stacked combining characters: a cell keeps all eight here (up to 30),
# where it kept two before. The live screenshot (HSNAP3 over the socket), the
# saved screen of the ended process (an HSNAP3 file), and the recording
# (libth's cell text) all show every one, in order.
test_stacked_combining_characters() {
  [ -x "$TH6_TEXT" ] || { echo "th6_text is not built (make test builds it)" >&2; return 1; }
  local want
  want=$(printf 'a\314\200\314\201\314\202\314\203\314\204\314\205\314\206\314\207Z STACKED')
  "$BACKMUX_TEST_BIN" detach --size 30 4 --name stacked -- /bin/sh -c '
    printf "a\314\200\314\201\314\202\314\203\314\204\314\205\314\206\314\207Z STACKED"
    sleep 1.5
  ' >/dev/null || return 1
  local i
  for i in $(seq 1 40); do
    "$BACKMUX_TEST_BIN" screenshot stacked 2>/dev/null | grep -qF "$want" && break
    sleep 0.1
  done
  "$BACKMUX_TEST_BIN" screenshot stacked | grep -qF "$want" || {
    echo "the live screen lost combining characters:" >&2
    "$BACKMUX_TEST_BIN" screenshot stacked | od -c | head >&2
    return 1
  }
  "$BACKMUX_TEST_BIN" wait stacked --timeout 8000 >/dev/null 2>&1 || true
  name_ended_soon stacked || return 1
  "$BACKMUX_TEST_BIN" screenshot stacked | grep -qF "$want" || {
    echo "the saved screen lost combining characters:" >&2
    "$BACKMUX_TEST_BIN" screenshot stacked 2>&1 | od -c | head >&2
    return 1
  }
  local f t
  f=$(recording_of stacked)
  t=$("$TH6_TEXT" "$f" --when STACKED) || { echo "the recording never shows the text" >&2; return 1; }
  "$TH6_TEXT" "$f" "$t" | grep -qF "$want" || {
    echo "the recording lost combining characters:" >&2
    "$TH6_TEXT" "$f" "$t" | od -c | head >&2
    return 1
  }
}

# Every change to a cell of a screen is recorded, in order, however fast it
# comes. On a screen (the program placed the cursor), a spinner writes eight
# steps to one cell at once, inside one beat; the page spreads a beat's
# changes across its time, so each step plays, one after another. A
# recorder that copied the screen on a clock kept the last step. The
# program places the cursor and spins in one write in a single beat stream.
test_recording_keeps_every_spinner_step() {
  command -v node >/dev/null || { skip "node is not installed: the page's reader cannot run"; return; }
  local page="$(actor_dir)/spinner.html" steps spans
  "$BACKMUX_TEST_BIN" detach --size 20 3 --name spinner -- /bin/sh -c '
    sleep 0.3
    printf "\033[1;1Hspin \342\240\213\b\342\240\231\b\342\240\271\b\342\240\270\b\342\240\274\b\342\240\264\b\342\240\246\b\342\240\247"
    sleep 0.5
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait spinner --timeout 8000 >/dev/null 2>&1 || true
  name_ended_soon spinner || return 1
  "$BACKMUX_TEST_BIN" manager export spinner html "$page" >/dev/null || return 1
  spans=$(python3 tests/html_screens.py "$page" spans) || return 1
  [ "$spans" = 'screen 0.000' ] || { echo "the spans begin into their beats at (ms): $spans" >&2; return 1; }
  steps=$(python3 tests/html_screens.py "$page" steps 0 5) || return 1
  [ "$steps" = " ⠋⠙⠹⠸⠼⠴⠦⠧" ] || { echo "the spinner's cell played '$steps'" >&2; return 1; }
}

# Every state of a line of text is recorded, however fast it comes: a
# spinner on a line writes eight steps to one place at once, in one read,
# and each step is a version of the line. The page spreads a beat's
# versions across its time, so each step plays, one after another.
test_recording_keeps_every_spinner_step_on_a_line() {
  command -v node >/dev/null || { skip "node is not installed: the page's reader cannot run"; return; }
  local page="$(actor_dir)/linespin.html" steps
  "$BACKMUX_TEST_BIN" detach --size 20 3 --name linespin -- /bin/sh -c '
    sleep 0.3
    printf "spin \342\240\213\b\342\240\231\b\342\240\271\b\342\240\270\b\342\240\274\b\342\240\264\b\342\240\246\b\342\240\247"
    sleep 0.5
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait linespin --timeout 8000 >/dev/null 2>&1 || true
  name_ended_soon linespin || return 1
  "$BACKMUX_TEST_BIN" manager export linespin html "$page" >/dev/null || return 1
  steps=$(python3 tests/html_screens.py "$page" steps 0 5) || return 1
  [ "$steps" = " ⠋⠙⠹⠸⠼⠴⠦⠧" ] || { echo "the spinner's place on the line played '$steps'" >&2; return 1; }
}

# Pane playback shows each beat's changes across the beat, in the order
# they were made, as the page does: played slowly from the first moment, a
# spinner's eight steps written in one read go by one after another, as
# lines of text and as a screen. Pausing keeps the selected step.
test_pane_playback_shows_a_beat_across_the_beat() {
  local mode name prefix
  for mode in lines screen; do
    name="beat-$mode" prefix=""
    [ "$mode" = screen ] && prefix='\033[1;1H' # cursor addressing: a screen
    "$BACKMUX_TEST_BIN" detach --size 40 8 --name "$name" -- /bin/sh -c "
      printf '${prefix}steps \342\240\213\b\342\240\231\b\342\240\271\b\342\240\270\b\342\240\274\b\342\240\264\b\342\240\246\b\342\240\247\n'
      exec sleep 60
    " >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "$name" --match 'steps ⠧' --timeout 5000 >/dev/null || return 1
    wait_ms "$name" 3500 # include a pause before checking playback
    start_term "$name-view" "$name" 40 8 || return 1
    "$BACKMUX_TEST_BIN" send "$name-view" -k C-Space -k ',' -k End || return 1
    "$BACKMUX_TEST_BIN" wait "$name-view" --match PAUSED --timeout 5000 >/dev/null || return 1
    # The first Right starts at 1/128x. One more doubles the rate
    # to 1/64x so a step remains visible between wait and send.
    "$BACKMUX_TEST_BIN" send "$name-view" -k Home $(printf -- '-k Right %.0s' $(seq 1 2)) || return 1
    "$BACKMUX_TEST_BIN" wait "$name-view" --match 'steps ⠹' --timeout 20000 >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "$name-view" --match 'steps ⠸' --timeout 20000 >/dev/null || {
      echo "$mode: playback did not show the spinner's fourth step" >&2
      "$BACKMUX_TEST_BIN" screenshot "$name-view" >&2
      return 1
    }
    "$BACKMUX_TEST_BIN" send "$name-view" ' ' || return 1
    "$BACKMUX_TEST_BIN" wait "$name-view" --match PAUSED --timeout 5000 >/dev/null || return 1
    "$BACKMUX_TEST_BIN" screenshot "$name-view" | grep -q 'steps ⠸' || {
      echo "$mode: pausing changed the selected step" >&2
      "$BACKMUX_TEST_BIN" screenshot "$name-view" >&2
      return 1
    }
    "$BACKMUX_TEST_BIN" end "$name-view" "$name" >/dev/null 2>&1 || true
  done
}

# A program that clears the screen and draws it again is recorded without
# the empty screen between two pictures: the clear and the drawing after it
# are one change, the cells that differ, and a player shows the change at
# once. Played across each beat, every moment shows one whole picture, never
# rows of two, and every picture plays.
test_page_plays_a_redrawn_screen_without_flicker() {
  command -v node >/dev/null || { skip "node is not installed: the page's reader cannot run"; return; }
  local page="$(actor_dir)/redraw.html" result
  "$BACKMUX_TEST_BIN" detach --size 30 6 --name redraw -- /bin/sh -c '
    sleep 0.3
    for i in 1 2 3 4 5 6 7 8 9; do
      printf "\033[H\033[2J"
      for r in 0 1 2 3; do printf "FRAME %s ROW %s\r\n" $i $r; done
      sleep 0.15
    done
    sleep 0.3
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait redraw --timeout 8000 >/dev/null 2>&1 || true
  name_ended_soon redraw || return 1
  "$BACKMUX_TEST_BIN" manager export redraw html "$page" >/dev/null || return 1
  result=$(node -e '
    const page = require(process.argv[2])(process.argv[1], process.argv[3]);
    const seen = new Set();
    let started = false;
    for (let t = page.head.from; t <= page.head.to; t += 0.00025) {
      const {f, glyphs} = page.show(t, true);
      const rows = [];
      for (let r = 0; r < 4; r++) {
        let s = "";
        for (let c = 0; c < f.cols; c++) s += glyphs[f.s[f.active][0][r * f.cols + c]] || " ";
        rows.push(s.trim());
      }
      const whole = rows.every((s, r) => s === "FRAME " + rows[0][6] + " ROW " + r) && /^[1-9]$/.test(rows[0][6] || "");
      if (whole) { started = true; seen.add(rows[0][6]); }
      else if (started) { console.log("at " + t.toFixed(4) + " s the screen shows " + JSON.stringify(rows)); process.exit(0); }
    }
    console.log("pictures " + [...seen].sort().join(""));
  ' "$page" "$PWD/tests/html_page.js" "$PWD/crates/libth/web") || return 1
  [ "$result" = "pictures 123456789" ] || { echo "$result" >&2; return 1; }
}

# The page reflows ordinary terminal output to the viewer width. At
# 80x25 (tests/html_screens.py), a line of 100 from a terminal 120 wide
# wraps after 80.
test_page_lays_out_lines_of_text() {
  command -v node >/dev/null || { skip "node is not installed: the page's reader cannot run"; return; }
  local page="$(actor_dir)/lines.html" long
  long=$(printf 'w%.0s' $(seq 1 100))
  "$BACKMUX_TEST_BIN" detach --size 120 10 --name lines -- /bin/sh -c "
    sleep 0.3
    echo $long
    echo LINES-END
    sleep 0.5
  " >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lines --timeout 8000 >/dev/null 2>&1 || true
  name_ended_soon lines || return 1
  "$BACKMUX_TEST_BIN" manager export lines html "$page" >/dev/null || return 1
  python3 tests/html_screens.py "$page" last >"$TEST_ROOT/lines.shown" || return 1
  printf '%s\n%s\nLINES-END\n' "${long:0:80}" "${long:80}" | cmp -s - <(grep . "$TEST_ROOT/lines.shown") || {
    echo "the page shows, at 80x25:" >&2
    cat "$TEST_ROOT/lines.shown" >&2
    return 1
  }
  python3 tests/html_screens.py "$page" last 120x30 | grep -qx "$long" || { echo "at 120x30 the line still wraps" >&2; return 1; }
}

# A full-screen program that ends goes back to the lines of text: the
# primary screen the terminal restores is not recorded as part of the
# program's screen, so the page never draws it over the program's last
# frame. Whenever the page shows the screen, it shows part of the frame.
test_page_leaves_a_screen_for_the_lines() {
  command -v node >/dev/null || { skip "node is not installed: the page's reader cannot run"; return; }
  local page="$(actor_dir)/leave.html" bad
  "$BACKMUX_TEST_BIN" detach --size 40 6 --name leave -- /bin/sh -c '
    sleep 0.3
    echo BEFORE-THE-PROGRAM
    sleep 0.3
    printf "\033[?1049h\033[HPROGRAM-FRAME"
    sleep 0.4
    printf "\033[?1049l"
    echo AFTER-THE-PROGRAM
    sleep 0.4
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait leave --timeout 8000 >/dev/null 2>&1 || true
  name_ended_soon leave || return 1
  "$BACKMUX_TEST_BIN" manager export leave html "$page" >/dev/null || return 1
  bad=$(node -e '
    const page = require(process.argv[2])(process.argv[1], process.argv[3]);
    for (let t = page.head.from; t <= page.head.to; t += 0.00025) {
      const {f, glyphs} = page.show(t, true);
      let text = "";
      for (let i = 0; i < f.rows * f.cols; i++) text += glyphs[f.s[f.active][0][i]] || " ";
      const shown = text.trim();
      if (f.active && !"PROGRAM-FRAME".startsWith(shown)) { console.log(t.toFixed(4) + " s: " + shown); break; }
    }' "$page" "$PWD/tests/html_page.js" "$PWD/crates/libth/web") || return 1
  [ -z "$bad" ] || { echo "at $bad the page shows the restored primary screen as the program's screen" >&2; return 1; }
  python3 tests/html_screens.py "$page" last | grep -q AFTER-THE-PROGRAM || { echo "the page does not end on the lines after the program" >&2; return 1; }
}

# Scrolls of every kind are recorded as moves: a scroll region, reverse
# scrolls, inserted and deleted lines, and scrolls on the alternate screen,
# which leave the primary screen as it was. The recording ends on the
# screen the terminal ended on.
test_recording_follows_every_scroll() {
  command -v node >/dev/null || { skip "node is not installed: the page's reader cannot run"; return; }
  local page="$(actor_dir)/scrolls.html"
  "$BACKMUX_TEST_BIN" detach --size 30 20 --name scrolls -- /bin/sh -c '
    seq 1 30
    printf "\033[5;14r\033[14;1H"; for i in $(seq 1 15); do printf "region %d\n" $i; done
    printf "\033[5;1H\033M\033M\033Mreverse"
    printf "\033[8;1H\033[3Linserted\033[11;1H\033[2Mdeleted"
    printf "\033[r\033[?1049h\033[H"; seq 100 140; printf "alternate"; sleep 0.2
    printf "\033[?1049l\033[1;6r\033[6;1H"; for i in $(seq 1 3); do printf "top %d\n" $i; done
    printf "\033[r\033[20;1Hend"
    sleep 0.5
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait scrolls --timeout 8000 >/dev/null 2>&1 || true
  name_ended_soon scrolls || return 1
  "$BACKMUX_TEST_BIN" screenshot scrolls | sed 's/ *$//' >"$TEST_ROOT/scrolls.live" || return 1
  grep -qx 'end' "$TEST_ROOT/scrolls.live" || { echo "the terminal did not end on its last line" >&2; cat "$TEST_ROOT/scrolls.live" >&2; return 1; }
  "$BACKMUX_TEST_BIN" manager export scrolls html "$page" >/dev/null || return 1
  python3 tests/html_screens.py "$page" last 30x20 >"$TEST_ROOT/scrolls.recorded" || return 1
  diff "$TEST_ROOT/scrolls.live" "$TEST_ROOT/scrolls.recorded" >&2 ||
    { echo "the recording's last screen differs from the terminal's" >&2; return 1; }
}

# Immediate exit closes a partial beat. Check each intermediate screen
# through the same JS reader and span mapping as the exported player.
test_v6_ordered_early_exit() {
  command -v node >/dev/null || { skip "node is not installed"; return; }
  local page="$(actor_dir)/ordered.html"
  "$BACKMUX_TEST_BIN" detach --size 32 6 --name ordered -- python3 -c '
import os
os.write(1, b"\033[5;1Habc\033[1;1Hx\033[3;1H" + b"\r".join(bytes([c]) for c in b"|/-\\|/-\\|/-\\"))
' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait ordered --exit --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name ordered-view --size 80 10 -- "$BACKMUX_TEST_REAL_BIN" manager play ordered >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait ordered-view --match PAUSED --timeout 5000 >/dev/null || return 1
  # One press selects 1/128x and keeps each edit visible for a pause.
  "$BACKMUX_TEST_BIN" send ordered-view -k Home -k Right || return 1
  "$BACKMUX_TEST_BIN" wait ordered-view --regex '^ab *$' --timeout 20000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send ordered-view ' ' || return 1
  "$BACKMUX_TEST_BIN" wait ordered-view --match PAUSED --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" screenshot ordered-view | grep -q '^ab *$' || return 1
  "$BACKMUX_TEST_BIN" send ordered-view q || return 1
  "$BACKMUX_TEST_BIN" manager export ordered html "$page" || return 1
  node - "$page" "$LIBTH_WEB" <<'JS'
const page = require('./tests/html_page.js')(process.argv[2], process.argv[3]);
const seen = [];
for (let i=0; i<=1024; i++) {
    const {f, glyphs} = page.show(page.head.from + (page.head.to-page.head.from)*i/1024, i<1024);
    const cell = (r,c=0) => glyphs[f.s[f.active][0][r*f.cols+c]] || ' ';
    const s = [cell(4),cell(4,1),cell(4,2),cell(0),cell(2)].join('').trimEnd();
    if (s && s !== seen.at(-1)) seen.push(s);
}
require('assert').deepStrictEqual(seen,['a','ab','abc','abcx',...[...'|/-\\'.repeat(3)].map(c=>'abcx'+c)]);
JS
}

test_logical_ordered_early_exit() {
  command -v node >/dev/null || { skip "node is not installed"; return; }
  local page="$(actor_dir)/lines.html"
  # Ordinary stdout, one write, no terminal setup or positioning sequences.
  "$BACKMUX_TEST_BIN" detach --size 32 6 --name lines -- python3 -c '
import os
os.write(1, b"abc\rXYZ\bQ\rT" + b"\rT"*32 + b"\n" + b"\r|\r/\r-\r\\"*3)
' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lines --exit --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" manager export lines html "$page" || return 1
  node - "$page" "$LIBTH_WEB" <<'JS' || return 1
const assert = require('assert');
const page = require('./tests/html_page.js')(process.argv[2],process.argv[3]);
assert(page.head.format === 'pinot002' ? page.recording.arch.blocks.length === 1 : page.recording.starts.length === 1);
const want = ['a','ab','abc','Xbc','XYc','XYZ','XYQ','TYQ',
              ...[...'|/-\\'.repeat(3)].map(c => 'TYQ'+c)];
for (const forward of [true,false]) {
    const seen = [];
    for (let j=0; j<=4096; j++) {
        const i = forward ? j : 4096-j;
        const {f,glyphs} = page.show(page.head.from + (page.head.to-page.head.from)*i/4096, i<4096);
        assert(!f.active);
        const cell = pos => glyphs[f.s[f.active][0][pos]] || ' ';
        const text = [0,1,2,f.cols].map(cell).join('').trimEnd();
        if (text && text !== seen.at(-1)) seen.push(text);
    }
    assert.deepStrictEqual(seen, forward ? want : want.slice().reverse());
}
page.show(page.head.to,false);
const rec = page.recording;
let written = 0;
if (page.head.format === 'pinot002') {
    for (const block of rec.arch.blocks) for (const beat of block.map.values())
        for (const op of beat.ops) if (op.pictures)
            written += op.pictures.filter(p=>p.payload.length).length;
} else {
    for (const mark of rec.marks)
        rec.count(mark.pos,op => { if (op < 224 || op === 248) written++; });
}
assert(written > 0 && written <= want.length, 'identical overwrites generated extra writes: '+written);
JS
  "$BACKMUX_TEST_BIN" -dt --name line-view --size 80 10 -- "$BACKMUX_TEST_REAL_BIN" manager play lines >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait line-view --match PAUSED --timeout 5000 >/dev/null || return 1
  # At 1/128x minimum, three presses select 1/32x (~100 ms per edit step).
  "$BACKMUX_TEST_BIN" send line-view -k Home -k Right -k Right -k Right || return 1
  "$BACKMUX_TEST_BIN" wait line-view --regex '^ab *$' --timeout 20000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send line-view ' ' || return 1
  "$BACKMUX_TEST_BIN" wait line-view --match PAUSED --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" screenshot line-view | grep -q '^ab *$' || return 1
  "$BACKMUX_TEST_BIN" send line-view q
}

# The application uses a temporary scroll region above the prompt, then
# restores the margins. The terminal handles the wheel on the primary screen.
test_terminal_owned_prompt_scrollback() {
  local b="$BACKMUX_TEST_BIN"
  cat >"$HOME/scroll-prompt.py" <<'PY'
import os
rows = os.get_terminal_size().lines
output = "\033[2J\033[H\033[1;%dr" % (rows - 1)
output += "\n".join("HISTORY%02d" % i for i in range(rows))
output += "\033[r\033[%d;1HPROMPT-HERE" % rows
os.write(1, output.encode())
input()
PY
  "$b" -dt --size 80 18 --name promptview -- "$BACKMUX_TEST_REAL_BIN" shell --name promptapp bash --norc </dev/null >/dev/null || return 1
  "$b" wait promptview --match promptapp --timeout 5000 || return 1
  "$b" send promptapp 'python3 ~/scroll-prompt.py' --enter || return 1
  "$b" wait promptview --regex '^PROMPT-HERE' --timeout 5000 || return 1
  "$b" send promptview --mouse scroll-up,5,5 || return 1
  "$b" wait promptview --regex '^HISTORY00' --timeout 5000 || { "$b" screenshot promptview; return 1; }
  if out_has '^PROMPT-HERE' "$b" screenshot promptview; then
    "$b" screenshot promptview
    return 1
  fi
  "$b" send promptview --mouse scroll-down,5,5 || return 1
  "$b" wait promptview --regex '^PROMPT-HERE' --timeout 5000 || return 1
  "$b" end promptview promptapp >/dev/null 2>&1 || true
}

# Scrolling three rows leaves the upper part of the primary grid visible.
# Change a visible cell and an offscreen cell without moving the viewport.
test_live_rows_in_scrollback() {
  local b="$BACKMUX_TEST_BIN"
  cat >"$HOME/mixed.py" <<'PY'
import os
rows = os.get_terminal_size().lines
def out(text):
    os.write(1, text.encode())
def step():
    with open(os.path.expanduser('~/step')) as f:
        f.read()
os.mkfifo(os.path.expanduser('~/step'))
out('\033[2J\033[H' + '\n'.join('LINE%02d' % i for i in range(rows + 5)))
out('\033[%d;1HWAITING' % rows)
step()
out('\033[4;1HLATEST\033[%d;1HCHANGED' % rows)
step()
out('\033[1;1HEVICTED\033[%d;1HCHANGED\r\nNEXTROW\033[5;1HUPDATED' % rows)
input()
PY
  "$b" -dt --size 80 18 --name mixview -- "$BACKMUX_TEST_REAL_BIN" shell --name mixapp bash --norc </dev/null >/dev/null || return 1
  "$b" wait mixview --match mixapp --timeout 5000 || return 1
  "$b" send mixapp 'python3 ~/mixed.py' --enter || return 1
  "$b" wait mixview --regex '^WAITING' --timeout 5000 || return 1
  "$b" send mixview --mouse scroll-up,5,5 || return 1
  "$b" wait mixview --regex '^LINE02' --timeout 5000 || return 1
  echo next >"$HOME/step"
  "$b" wait mixapp --regex '^CHANGED' --timeout 5000 || return 1
  "$b" wait mixview --regex '^LATEST' --timeout 3000 || { "$b" screenshot mixview; return 1; }
  out_has '^CHANGED' "$b" screenshot mixview && return 1
  echo next >"$HOME/step"
  "$b" wait mixview --regex '^UPDATED' --timeout 3000 || { "$b" screenshot mixview; return 1; }
  "$b" screenshot mixview | awk '/^LINE02/{a=NR} /^EVICTED/{b=NR} /^LATEST/{c=NR} /^UPDATED/{d=NR}
      END {exit !(a && b==a+3 && c==a+6 && d==a+8)}' || return 1
  "$b" send mixview -k End || return 1
  "$b" wait mixview --regex '^NEXTROW' --timeout 5000 || return 1
  "$b" end mixview mixapp >/dev/null 2>&1 || true
}

test_terminal_viewport_width() {
  local b="$BACKMUX_TEST_BIN" page
  page="$(actor_dir)/tall.html"
  "$b" -dt --size 100 80 --name tall -- python3 -c '
import os
rows = "\n".join(("ROW %03d " % i).ljust(99, "x") for i in range(150))
os.write(1, ("\033[H" + rows).encode())' >/dev/null || return 1
  "$b" wait tall --exit --timeout 5000 >/dev/null || return 1
  "$b" manager export tall html "$page" --no-crt || return 1
  grep -q '"font":"fit"' "$page" || return 1
  if [ -n "${CHROMIUM:-}" ]; then
    node tests/check_html_scrollback.cjs "$page" --terminal || return 1
  fi
}

# The app repaints its bottom eight rows while the terminal owns scrollback.
test_terminal_history_during_redraw() {
  local b="$BACKMUX_TEST_BIN" i
  cat >"$HOME/redraw.py" <<'PY'
import os
rows = os.get_terminal_size().lines
step = os.path.expanduser('~/step')
os.mkfifo(step)
def frame(text):
    os.write(1, ('\033[?2026h' + text + '\033[?2026l').encode())
def line(n):
    return 'LINE%03d scrolling output' % n
frame('\033[2J\033[H' + '\n'.join(line(n) for n in range(rows + 44)))
for i in range(1, 5):
    with open(step) as f:
        f.read()
    frame(''.join('\033[%d;1H%s' % (y + 1, line(y + 44 + i))
                  for y in range(rows - 8, rows)))
with open(step) as f:
    f.read()
frame('\r\nRESUMED')
input()
PY
  "$b" -dt --size 80 18 --name paintview -- "$BACKMUX_TEST_REAL_BIN" shell --name paintapp bash --norc </dev/null >/dev/null || return 1
  "$b" wait paintview --match paintapp --timeout 5000 || return 1
  "$b" send paintapp 'python3 ~/redraw.py' --enter || return 1
  "$b" wait paintview --regex '^LINE059' --timeout 5000 || { "$b" screenshot paintview; return 1; }
  for i in 60 61 62 63; do
    echo next >"$HOME/step"
    "$b" wait paintapp --regex "^LINE0$i" --timeout 5000 || return 1
    if [ "$i" = 60 ]; then
      "$b" wait paintview --regex '^LINE060' --timeout 5000 || return 1
      "$b" send paintview --mouse scroll-up,5,5 || return 1
      "$b" wait paintview --regex '^LINE041' --timeout 3000 || { "$b" screenshot paintview; return 1; }
    fi
    "$b" wait paintview --regex "^LINE0$((i-3))" --timeout 3000 || { "$b" screenshot paintview; return 1; }
    "$b" screenshot paintview | awk '/^LINE041/{a=NR} /^LINE044/{b=NR} END {exit !(a && b==a+3)}' || return 1
  done
  echo next >"$HOME/step"
  "$b" wait paintapp --regex '^RESUMED' --timeout 5000 || return 1
  "$b" send paintview -k End || return 1
  "$b" wait paintview --regex '^RESUMED' --timeout 5000 || return 1
  "$b" end paintview paintapp >/dev/null 2>&1 || true
}
