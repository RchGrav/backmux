# tests/test_record_v6.sh - Format 6 fixed screen playback,
# full-compositor recording (with and without ANSI effects overlays),
# and live Format 6 streaming + bidirectional mouse/keyboard backchannel.

STREAM_PROBE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/target/release/examples/stream_probe"
LIBTH_WEB="$(cd "$(dirname "${BASH_SOURCE[0]}")/../crates/libth/web" && pwd)"

test_unbracketed_redrawn_regions_and_reversal() {
  local b="$BACKMUX_TEST_BIN" script="$TEST_ROOT/unbracketed_dual.py"
  cat >"$script" <<'PY'
import sys, time

def draw_frame(top_l, top_r, status):
    out = ["\033[1;1H=== HEADER: Dual Unbracketed Panes (Format 6) ==="]
    for off in range(10):
        row = 2 + off
        li = top_l + off
        ri = top_r + off
        ltxt = f"LEFT-{li:03d}: payload alpha {li * 7:04d}".ljust(28)
        rtxt = f"RGHT-{ri:03d}: payload omega {ri * 11:04d}".ljust(29)
        out.append(f"\033[{row};1H{ltxt}│{rtxt}")
    out.append(f"\033[12;1H──────────────────────────────────────────────────────────")
    out.append(f"\033[13;1HSTATUS: {status.ljust(48)}")
    # Force the two halves through separate 4096-byte broker reads.
    # NUL is ignored by the terminal and changes no visible cell.
    out.insert(6, "\0" * 4096)
    sys.stdout.write("".join(out))
    sys.stdout.flush()

sys.stdout.write("\033[?1049h\033[?1000h\033[2J")
sys.stdout.flush()
time.sleep(0.08)

tl, tr = 0, 0
draw_frame(tl, tr, "init")
time.sleep(0.08)

steps = [
    (1, 0), (1, 1), (2, 1), (1, 2), (2, 2), (1, 2),
    (-2, -1), (-1, -2),
    (2, 1), (2, 2), (1, 2),
]
for dl, dr in steps:
    tl += dl
    tr += dr
    draw_frame(tl, tr, f"tl={tl} tr={tr}")
    time.sleep(0.08)

draw_frame(tl, tr, "DONE")
input()
PY
  "$b" -dt --name dual6 --size 60 16 -- python3 "$script" >/dev/null || return 1
  "$b" wait dual6 --match 'STATUS: DONE' --timeout 8000 >/dev/null || { "$b" screenshot dual6 >&2; return 1; }
  "$b" send dual6 --enter || return 1
  "$b" wait dual6 --exit --timeout 5000 >/dev/null || return 1

  "$b" -dt --name dual6-view --size 60 17 -- "$BACKMUX_TEST_REAL_BIN" manager play dual6 >/dev/null || return 1
  "$b" wait dual6-view --match PAUSED --timeout 5000 >/dev/null || return 1
  "$b" send dual6-view -k End || return 1
  "$b" wait dual6-view --regex 'LEFT-010:.*│RGHT-010:' --timeout 5000 >/dev/null || { "$b" screenshot dual6-view >&2; return 1; }

  # Opening and closing search provides a repaint barrier after the wheel
  # event. Both panels must still show the same frame at either location.
  local col
  for col in 8 40; do
    "$b" send dual6-view --mouse "scroll-up,$col,4" f || return 1
    "$b" wait dual6-view --match Find --timeout 5000 >/dev/null || return 1
    "$b" send dual6-view -k Escape || return 1
    "$b" wait dual6-view --regex 'LEFT-010:.*│RGHT-010:' --timeout 5000 >/dev/null || { "$b" screenshot dual6-view >&2; return 1; }
    out_has 'LEFT-019:.*│RGHT-019:' "$b" screenshot dual6-view || return 1
  done

  out_has 'HEADER: Dual Unbracketed Panes' "$b" screenshot dual6-view || return 1
  out_has 'STATUS: DONE' "$b" screenshot dual6-view || return 1
  "$b" send dual6-view q || return 1
  # Verify the application's actual reversed steps in the exported beats.
  local page="$TEST_ROOT/dual.html"
  "$b" manager export dual6 html "$page" --no-crt || return 1
  node - "$page" "$LIBTH_WEB" <<'JS'
const assert = require('node:assert/strict');
const page = require('./tests/html_page.js')(process.argv[2],process.argv[3],'60x16');
const frames = [];
for(let t=0;t<=page.head.to;t+=1/16) {
    const {f,glyphs} = page.show(t,false);
    const text = Array.from(f.s[f.active][0],id=>glyphs[id] || ' ').join('');
    const match = text.match(/LEFT-(\d+):.{18,25}│RGHT-(\d+):/);
    if(match) frames.push([Number(match[1]),Number(match[2])]);
}
assert(frames.some(([a,b])=>a===8 && b===8), JSON.stringify(frames));
assert(frames.some(([a,b])=>a===5 && b===5), JSON.stringify(frames));
assert.deepEqual(frames.at(-1),[10,10]);
JS
}

test_compositor_config_and_transient_fx_rule() {
  local b="$BACKMUX_TEST_BIN"
  "$b" config set wizard skipped >/dev/null || return 1
  # Default is unset (off)
  if "$b" config get record-compositor >/dev/null 2>&1; then
    echo "record-compositor should be unset by default" >&2
    return 1
  fi
  # Persisting whole-compositor FX mode must be refused
  if "$b" config set record-compositor fx >/dev/null 2>&1; then
    echo "record-compositor accepted fx for persistence" >&2
    return 1
  fi
  if "$b" config set record-compositor with-fx >/dev/null 2>&1; then
    echo "record-compositor accepted with-fx for persistence" >&2
    return 1
  fi
  "$b" config set record-compositor on >/dev/null || return 1
  [ "$("$b" config get record-compositor)" = "on" ] || return 1
  "$b" config unset record-compositor >/dev/null || return 1

  # Even if someone hand-edits 'record-compositor fx' into ~/.config/backmux/config,
  # relaunching must NOT turn on compositor capture!
  printf 'record-compositor fx\n' >>"$HOME/.config/backmux/config"
  "$b" -dt --name comp-no-persist --size 100 26 -- "$BACKMUX_TEST_REAL_BIN" shell /bin/sh </dev/null >/dev/null || return 1
  "$b" wait comp-no-persist --match 'Records' --timeout 8000 >/dev/null || { "$b" screenshot comp-no-persist >&2; return 1; }
  if ls "$HOME"/.local/state/backmux/compositor-*.th6 >/dev/null 2>&1; then
    echo "hand-edited record-compositor fx started compositor capture across relaunch!" >&2
    return 1
  fi
  # Cycling Ctrl-Space R in session: Off -> GUI (no effects) -> full + effects (session only) -> off
  "$b" send comp-no-persist -k C-Space R || return 1
  "$b" wait comp-no-persist --match 'GUI (no effects)' --timeout 5000 >/dev/null || { "$b" screenshot comp-no-persist >&2; return 1; }
  "$b" send comp-no-persist -k C-Space R || return 1
  "$b" wait comp-no-persist --match 'full + effects (session only)' --timeout 5000 >/dev/null || { "$b" screenshot comp-no-persist >&2; return 1; }
  "$b" end comp-no-persist >/dev/null 2>&1 || true
  "$b" wait comp-no-persist --exit --timeout 5000 >/dev/null 2>&1 || true

  # Remove previous session's .th6 and relaunch: leaving in 'full + effects' must NOT persist!
  rm -f "$HOME"/.local/state/backmux/compositor-*.th6 "$HOME/.config/backmux/config"
  "$b" config set wizard skipped >/dev/null || return 1
  "$b" -dt --name comp-relaunch --size 100 26 -- "$BACKMUX_TEST_REAL_BIN" shell /bin/sh </dev/null >/dev/null || return 1
  "$b" wait comp-relaunch --match 'Records' --timeout 8000 >/dev/null || { "$b" screenshot comp-relaunch >&2; return 1; }
  if ls "$HOME"/.local/state/backmux/compositor-*.th6 >/dev/null 2>&1; then
    echo "whole-compositor FX setting persisted across relaunch!" >&2
    return 1
  fi
  "$b" end comp-relaunch >/dev/null 2>&1 || true
}

test_compositor_multipane_without_fx_vs_with_fx() {
  local b="$BACKMUX_TEST_BIN" clean_th6 fx_th6
  "$b" config set wizard skipped >/dev/null || return 1
  "$b" config set fx on >/dev/null || return 1

  # Mode B (--record-compositor): Full GUI WITHOUT effects overlay, with 2 split panes scrolling
  # simultaneously while a live pane ripple/storm effect plays on the outer screen!
  rm -f "$HOME"/.local/state/backmux/compositor-*.th6
  "$b" -dt --name comp-clean --size 140 26 -- "$BACKMUX_TEST_REAL_BIN" shell --record-compositor /bin/sh </dev/null >/dev/null || return 1
  "$b" wait comp-clean --match 'Records' --timeout 8000 >/dev/null || { "$b" screenshot comp-clean >&2; return 1; }

  # Open a second split pane (Ctrl-Space Enter) and activate live ripple effect on active pane
  "$b" send comp-clean -k C-Space -k Enter || return 1
  sleep 0.3
  "$b" send comp-clean -k C-Space e --keys "Down Down Down Down Down Down Space" -k Escape || return 1

  # Scroll right pane (30 lines) and left pane (30 lines)
  "$b" send comp-clean 'for i in $(seq 1 30); do printf "RPANE-LINE-%03d\n" "$i"; sleep 0.02; done; printf "%s-%s\n" RPANE DONE' -k Enter || return 1
  "$b" wait comp-clean --match 'RPANE-DONE' --timeout 8000 >/dev/null || return 1
  "$b" send comp-clean -k C-Space -k Left || return 1
  "$b" send comp-clean 'for i in $(seq 1 30); do printf "LPANE-LINE-%03d\n" "$i"; sleep 0.02; done; printf "%s-%s\n" LPANE DONE' -k Enter || return 1
  "$b" wait comp-clean --match 'LPANE-DONE' --timeout 8000 >/dev/null || return 1
  # Let ripple animate for 0.6s while panes stand still: Mode B must NOT record the ripple frames!
  sleep 0.6
  "$b" end comp-clean >/dev/null 2>&1 || return 1
  "$b" wait comp-clean --exit --timeout 5000 >/dev/null 2>&1 || true

  clean_th6=$(ls "$HOME"/.local/state/backmux/compositor-*.th6 | head -n1)
  [ -s "$clean_th6" ] || { echo "missing clean compositor .th6" >&2; return 1; }
  cp "$clean_th6" "$TEST_ROOT/clean.th6"
  rm -f "$HOME"/.local/state/backmux/compositor-*.th6

  # Mode A (--record-compositor-fx): Whole compositor WITH effects overlay (session-only)
  "$b" -dt --name comp-fx --size 140 26 -- "$BACKMUX_TEST_REAL_BIN" shell --record-compositor-fx /bin/sh </dev/null >/dev/null || return 1
  "$b" wait comp-fx --match 'Records' --timeout 8000 >/dev/null || { "$b" screenshot comp-fx >&2; return 1; }
  "$b" send comp-fx -k C-Space e --keys "Down Down Down Down Down Down Space" -k Escape || return 1
  "$b" send comp-fx 'echo FX-OVERLAY-ACTIVE' -k Enter || return 1
  "$b" wait comp-fx --match 'FX-OVERLAY-ACTIVE' --timeout 5000 >/dev/null || return 1
  sleep 0.8
  "$b" end comp-fx >/dev/null 2>&1 || return 1
  "$b" wait comp-fx --exit --timeout 5000 >/dev/null 2>&1 || true

  fx_th6=$(ls "$HOME"/.local/state/backmux/compositor-*.th6 | head -n1)
  [ -s "$fx_th6" ] || { echo "missing fx compositor .th6" >&2; return 1; }
  cp "$fx_th6" "$TEST_ROOT/fx.th6"

  # Verify clean.th6 with reader.js + history.js:
  # 1. Final frame holds full GUI (LPANE-DONE, RPANE-DONE, bottom Records bar)
  # Verify the compositor records the whole grid without inferred pane movement.
  node - "$LIBTH_WEB" "$TEST_ROOT/clean.th6" "$TEST_ROOT/fx.th6" <<'JS' || return 1
const fs = require('fs');
const [webDir, cleanPath, fxPath] = process.argv.slice(2);
const fzstd = require(webDir + '/fzstd.js');
const Recording = require(webDir + '/reader.js')(fzstd.decompress);

function inspectTh6(p) {
    const data = fs.readFileSync(p);
    const storedLen = data.readUInt32LE(16 + 28);
    const chunk = new Uint8Array(data.slice(16, 16 + 32 + storedLen));
    const raw = Buffer.from(fzstd.decompress(data.slice(16 + 32, 16 + 32 + storedLen)));
    const r = new Recording([0], () => chunk);
    r.enter(0, 0);
    const frames = new Set();
    const history = require(webDir + '/history.js')(r);
    for (let beat=0;beat<64;beat++) {
        r.to(beat, 1);
        const text=Array.from(r.f.s[r.f.active][0],id=>r.glyphs[id] || ' ').join('');
        if (text.includes('LPANE-LINE-') && text.includes('RPANE-DONE')) frames.add(text);
    }
    r.to(4000, 1);
    history.select(true);
    if(history.wheel(3,3,1) || history.wheel(3,100,1)) throw Error('compositor acquired wheel history');
    const lines = [];
    const s = r.f.s[r.f.active];
    for (let y = 0; y < r.f.rows; y++) {
        let row = '';
        for (let x = 0; x < r.f.cols; x++) row += r.glyphs[s[0][y * r.f.cols + x]] || ' ';
        lines.push(row.trimEnd());
    }
    return {frames:frames.size,fileSize: data.length, rawSize: raw.length, bm6r: (raw.toString('latin1').match(/BM6R/g) || []).length, text: lines.join('\n')};
}

const clean = inspectTh6(cleanPath);
const fx = inspectTh6(fxPath);
console.log(`compositor benchmark: clean_gui=${clean.fileSize}B (raw=${clean.rawSize}B, BM6R=${clean.bm6r}) | with_fx=${fx.fileSize}B (raw=${fx.rawSize}B)`);
if (!clean.text.includes('LPANE-DONE') || !clean.text.includes('RPANE-DONE') || !clean.text.includes('Records')) {
    console.error('clean GUI recording missing expected compositor GUI elements:\n' + clean.text);
    process.exit(1);
}
if (clean.bm6r !== 0 || fx.bm6r !== 0 || clean.frames < 4) {
    console.error('expected fixed playback and at least four distinct frames with both panes:', clean.frames);
    process.exit(1);
}
if (fx.fileSize <= 100) {
    console.error('fx recording unexpectedly empty:', fx.fileSize);
    process.exit(1);
}
JS
}

test_compositor_live_stream_and_backchannel() {
  [ -x "$STREAM_PROBE" ] || { echo "stream_probe not built" >&2; return 1; }
  local b="$BACKMUX_TEST_BIN" sock="$HOME/comp.stream.sock"
  "$b" config set wizard skipped >/dev/null || return 1
  "$b" -dt --name comp-stream --size 100 26 -- "$BACKMUX_TEST_REAL_BIN" shell --stream-compositor "$sock" /bin/sh </dev/null >/dev/null || return 1
  "$b" wait comp-stream --match 'Records' --timeout 8000 >/dev/null || { "$b" screenshot comp-stream >&2; return 1; }

  if [ -n "${BACKMUX_TEST_SOCKETS_DENIED:-}" ]; then
    [ ! -e "$sock" ] || { echo "Unexpected compositor socket at $sock" >&2; return 1; }
    "$b" send comp-stream -k C-Space -k r || return 1
    "$b" wait comp-stream --match 'Record Manager' --timeout 8000 || return 1
    "$b" end comp-stream >/dev/null || return 1
    return 0
  fi

  # 1. Connect late-joiner StreamClient and verify full compositor GUI bootstrap + capabilities
  "$STREAM_PROBE" "$sock" --wait 'Records' >"$TEST_ROOT/stream1.txt" || return 1
  grep -q '^# 100x26 ' "$TEST_ROOT/stream1.txt" || { cat "$TEST_ROOT/stream1.txt" >&2; return 1; }

  # 2. Drive the compositor through the Format 6 keyboard backchannel!
  "$STREAM_PROBE" "$sock" --send $'echo STREAM-BACKCHANNEL-KEYS-OK\r' --wait 'STREAM-BACKCHANNEL-KEYS-OK' >"$TEST_ROOT/stream2.txt" || return 1
  grep -q 'STREAM-BACKCHANNEL-KEYS-OK' "$TEST_ROOT/stream2.txt" || return 1

  # 3. Drive the compositor through the Format 6 mouse backchannel: click 'Records' on row 25 (bottom bar) to open Record Manager!
  local rec_col
  rec_col=$(awk '/Records/{print index($0,"Records")+1; exit}' "$TEST_ROOT/stream2.txt")
  [ -n "$rec_col" ] || return 1
  "$STREAM_PROBE" "$sock" --click "$rec_col,25" --wait 'Record Manager' >"$TEST_ROOT/stream3.txt" || { cat "$TEST_ROOT/stream3.txt" >&2; return 1; }
  grep -q 'Record Manager' "$TEST_ROOT/stream3.txt" || return 1

  # The final chunk must reach an attached archive before the end packet.
  python3 - "$sock" "$b" <<'END_STREAM'
import socket, struct, subprocess, sys
with socket.socket(socket.AF_UNIX) as stream:
    stream.settimeout(5)
    stream.connect(sys.argv[1])
    data = stream.makefile("rb")
    def packet():
        header = data.read(12)
        assert len(header) == 12, "stream ended without End"
        magic, tag, flags, size, crc = struct.unpack("<2sBBII", header)
        assert magic == b"T6" and len(data.read(size)) == size
        return tag
    assert (packet(), packet()) == (1, 2)
    subprocess.run([sys.argv[2], "send", "comp-stream", "-k", "Escape", "-k", "C-Space", "x"], check=True)
    tags = []
    while not tags or tags[-1] != 7:
        tags.append(packet())
    assert tags[-2:] == [4, 7], tags
END_STREAM
}

test_html_export_crt_eras_aspect_and_optional_filter() {
  local b="$BACKMUX_TEST_BIN"
  "$b" detach --name v6-html --size 80 24 -- sh -c 'printf "MAINFRAME-3278-OK\n"; sleep 0.2' >/dev/null || return 1
  "$b" wait v6-html --exit --timeout 8000 >/dev/null || return 1

  "$b" manager export v6-html html "$HOME/era-with-filter.html" \
    --crt --crt-profile ibm-3278 --aspect 4x3 --filter || return 1
  grep -q '"crtProfile":"ibm-3278"' "$HOME/era-with-filter.html" || return 1
  grep -q '"aspect":"4:3"' "$HOME/era-with-filter.html" || return 1
  grep -q 'data-find title=' "$HOME/era-with-filter.html" || return 1

  "$b" manager export v6-html html "$HOME/era-no-filter.html" \
    --crt --crt-profile composite --aspect fit-browser --no-filter || return 1
  grep -q '"crtProfile":"composite"' "$HOME/era-no-filter.html" || return 1
  grep -q '"aspect":"fit-browser"' "$HOME/era-no-filter.html" || return 1
  grep -q '"filter":false' "$HOME/era-no-filter.html" || return 1
  if ! grep -q 'data-find hidden title=' "$HOME/era-no-filter.html"; then
    echo "Search button was not hidden with --no-filter" >&2
    return 1
  fi
  if "$b" manager export v6-html html "$HOME/conflict.html" --filter --no-filter >/dev/null 2>&1; then
    echo "accepted --filter and --no-filter together" >&2
    return 1
  fi
}
