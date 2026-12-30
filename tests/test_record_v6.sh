# tests/test_record_v6.sh - Format 6 fixed screen playback,
# full-compositor recording (with and without ANSI effects overlays),
# and live Format 6 streaming + bidirectional mouse/keyboard backchannel.

if [ -z "${STREAM_PROBE:-}" ]; then
  _sp_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  _sp_pref="${BACKMUX_CARGO_PROFILE:-${CARGO_PROFILE:-}}"
  for _sp_cand in \
    ${_sp_pref:+"$_sp_root/target/$_sp_pref/examples/stream_probe"} \
    "$_sp_root/target/dev-fast/examples/stream_probe" \
    "$_sp_root/target/release/examples/stream_probe" \
    "$_sp_root/target/release-size/release/examples/stream_probe"; do
    if [ -x "$_sp_cand" ]; then
      if [ -z "${STREAM_PROBE:-}" ] || [ "$_sp_cand" -nt "$STREAM_PROBE" ]; then
        STREAM_PROBE="$_sp_cand"
      fi
      [ -z "$_sp_pref" ] || break
    fi
  done
  STREAM_PROBE="${STREAM_PROBE:-$_sp_root/target/release/examples/stream_probe}"
  unset _sp_root _sp_pref _sp_cand
fi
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
  "$b" wait comp-no-persist --match '≡' --timeout 8000 >/dev/null || { "$b" screenshot comp-no-persist >&2; return 1; }
  if grep -Eq '"name":[[:space:]]*"compositor_' "$HOME"/.local/state/backmux/*.history 2>/dev/null; then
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

  # Remove previous session's .pinot and relaunch: leaving in 'full + effects' must NOT persist!
  rm -rf "$HOME"/.local/state/backmux/*.pinot "$HOME"/.local/state/backmux/*.history "$HOME"/.local/state/backmux/*.runs "$HOME/.config/backmux/config"
  "$b" config set wizard skipped >/dev/null || return 1
  "$b" -dt --name comp-relaunch --size 100 26 -- "$BACKMUX_TEST_REAL_BIN" shell /bin/sh </dev/null >/dev/null || return 1
  "$b" wait comp-relaunch --match '≡' --timeout 8000 >/dev/null || { "$b" screenshot comp-relaunch >&2; return 1; }
  if grep -Eq '"name":[[:space:]]*"compositor_' "$HOME"/.local/state/backmux/*.history 2>/dev/null; then
    echo "whole-compositor FX setting persisted across relaunch!" >&2
    return 1
  fi
  "$b" end comp-relaunch >/dev/null 2>&1 || true
}

test_compositor_multipane_without_fx_vs_with_fx() {
  local b="$BACKMUX_TEST_BIN" clean_th6 fx_th6
  # Keep the compositor and this test's path assertions in the same isolated store.
  local -x XDG_STATE_HOME="$HOME/.local/state"
  "$b" config set wizard skipped >/dev/null || return 1
  "$b" config set fx on >/dev/null || return 1

  # Mode B (--record-compositor): Full GUI WITHOUT effects overlay, with 2 split panes scrolling
  # Wait for the display to show live snow before comparing the two capture modes.
  rm -rf "$HOME"/.local/state/backmux/*.pinot "$HOME/.local/state/backmux/compositor-latest.path"
  "$b" -dt --name comp-clean --size 140 26 -- "$BACKMUX_TEST_REAL_BIN" shell --record-compositor /bin/sh </dev/null >/dev/null || return 1
  "$b" wait comp-clean --match '≡' --timeout 8000 >/dev/null || { "$b" screenshot comp-clean >&2; return 1; }

  # Open a second split pane and start the shared environment.
  "$b" send comp-clean -k C-Space -k Enter || return 1
  sleep 0.3
  "$b" send comp-clean -k C-Space e || return 1
  "$b" wait comp-clean --regex 'Weather.*Clear' --timeout 5000 || return 1
  "$b" send comp-clean --keys 'Down Right Right Right Right' || return 1
  "$b" wait comp-clean --match Blizzard --timeout 5000 || return 1
  "$b" send comp-clean -k Enter || return 1
  "$b" wait comp-clean --regex '([⠁⠂⠄⠈⠐⠠⡀⢀].*){4}' --timeout 5000 || return 1

  # Scroll right pane (30 lines) and left pane (30 lines)
  "$b" send comp-clean 'for i in $(seq 1 30); do printf "RPANE-LINE-%03d\n" "$i"; sleep 0.02; done; printf "%s-%s\n" RPANE DONE' -k Enter || return 1
  "$b" wait comp-clean --match 'RPANE-DONE' --timeout 8000 >/dev/null || return 1
  "$b" send comp-clean -k C-Space -k Left || return 1
  "$b" send comp-clean 'for i in $(seq 1 30); do printf "LPANE-LINE-%03d\n" "$i"; sleep 0.02; done; printf "%s-%s\n" LPANE DONE' -k Enter || return 1
  "$b" wait comp-clean --match 'LPANE-DONE' --timeout 8000 >/dev/null || return 1
  # Keep the clean capture active over a quiet interval.
  sleep 0.6
  "$b" end comp-clean >/dev/null 2>&1 || return 1
  "$b" wait comp-clean --exit --timeout 5000 >/dev/null 2>&1 || true

  clean_pinot=$(sed -n '1p' "$HOME/.local/state/backmux/compositor-latest.path")
  [ -d "$clean_pinot" ] && [ -n "$(find "$clean_pinot" -type f -size +0c -print -quit)" ] || { echo "missing clean compositor .pinot" >&2; return 1; }
  cp -r "$clean_pinot" "$TEST_ROOT/clean.pinot"
  rm -rf "$HOME"/.local/state/backmux/*.pinot "$HOME/.local/state/backmux/compositor-latest.path"

  # Mode A (--record-compositor-fx): Whole compositor WITH effects overlay (session-only)
  "$b" -dt --name comp-fx --size 140 26 -- "$BACKMUX_TEST_REAL_BIN" shell --record-compositor-fx /bin/sh </dev/null >/dev/null || return 1
  "$b" wait comp-fx --match '≡' --timeout 8000 >/dev/null || { "$b" screenshot comp-fx >&2; return 1; }
  "$b" send comp-fx -k C-Space e || return 1
  "$b" wait comp-fx --regex 'Weather.*Clear' --timeout 5000 || return 1
  "$b" send comp-fx --keys 'Down Right Right Right Right' || return 1
  "$b" wait comp-fx --match Blizzard --timeout 5000 || return 1
  "$b" send comp-fx -k Enter || return 1
  "$b" wait comp-fx --regex '([⠁⠂⠄⠈⠐⠠⡀⢀].*){4}' --timeout 5000 || return 1
  "$b" send comp-fx 'echo FX-OVERLAY-ACTIVE' -k Enter || return 1
  "$b" wait comp-fx --match 'FX-OVERLAY-ACTIVE' --timeout 5000 >/dev/null || return 1
  sleep 0.8
  "$b" end comp-fx >/dev/null 2>&1 || return 1
  "$b" wait comp-fx --exit --timeout 5000 >/dev/null 2>&1 || true

  fx_pinot=$(sed -n '1p' "$HOME/.local/state/backmux/compositor-latest.path")
  [ -d "$fx_pinot" ] && [ -n "$(find "$fx_pinot" -type f -size +0c -print -quit)" ] || { echo "missing fx compositor .pinot" >&2; return 1; }
  cp -r "$fx_pinot" "$TEST_ROOT/fx.pinot"

  # Verify clean.pinot and fx.pinot are valid PNCH008 directories and contain GUI text via th6_text:
  local th6_text
  th6_text="${TH6_TEXT:-$(dirname "$STREAM_PROBE")/th6_text}"
  python3 - "$TEST_ROOT/clean.pinot" "$TEST_ROOT/fx.pinot" <<'PY' || return 1
import pathlib, sys
for p in map(pathlib.Path, sys.argv[1:]):
    chunks = sorted(f for f in p.iterdir() if f.is_file() and "_" in f.name)
    assert chunks, f"no chunks in {p}"
    for c in chunks:
        assert c.read_bytes()[:7] == b"PNCH008", f"bad magic in {c}"
PY
  "$th6_text" "$TEST_ROOT/clean.pinot" > "$TEST_ROOT/clean.txt" || return 1
  "$th6_text" "$TEST_ROOT/fx.pinot" > "$TEST_ROOT/fx.txt" || return 1
  python3 - "$TEST_ROOT/clean.txt" "$TEST_ROOT/fx.txt" <<'PYFX' || return 1
import pathlib,sys
clean,fx = [pathlib.Path(name).read_text() for name in sys.argv[1:]]
def dots(text):
    return sum("⠁" <= ch <= "⣿" for ch in text)
# Both modes retain the native Braille zone map on the bottom bar.
def workspace(text):
    lines = text.splitlines()
    assert "≡" in lines[-1] and dots(lines[-1]) > 0, "missing zone map"
    return "\n".join(lines[:-1])
clean,fx = workspace(clean),workspace(fx)
assert dots(clean)==0, f"unexpected Braille in clean recording: {dots(clean)}"
assert dots(fx)>0, "no weather in opt-in visual recording"
print(f"Clean recording {dots(clean)} Braille cells, opt-in {dots(fx)}")
PYFX
  grep -q 'LPANE-DONE' "$TEST_ROOT/clean.txt" && grep -q 'RPANE-DONE' "$TEST_ROOT/clean.txt" && grep -q '≡' "$TEST_ROOT/clean.txt" || {
      cat "$TEST_ROOT/clean.txt" >&2; return 1;
  }
}

test_compositor_live_stream_and_backchannel() {
  [ -x "$STREAM_PROBE" ] || { echo "stream_probe not built" >&2; return 1; }
  local b="$BACKMUX_TEST_BIN" sock="$HOME/comp.stream.sock"
  "$b" config set wizard skipped >/dev/null || return 1
  "$b" config set bar-layout 'L:windows,zones;R:records' >/dev/null || return 1
  "$b" -dt --name comp-stream --size 100 26 -- "$BACKMUX_TEST_REAL_BIN" shell --stream-compositor "$sock" /bin/sh </dev/null >/dev/null || return 1
  "$b" wait comp-stream --match '≡' --timeout 8000 >/dev/null || { "$b" screenshot comp-stream >&2; return 1; }

  if [ -n "${BACKMUX_TEST_SOCKETS_DENIED:-}" ]; then
    [ ! -e "$sock" ] || { echo "Unexpected compositor socket at $sock" >&2; return 1; }
    "$b" send comp-stream -k C-Space -k r || return 1
    "$b" wait comp-stream --match 'Record Manager' --timeout 8000 || return 1
    "$b" end comp-stream >/dev/null || return 1
    return 0
  fi

  # 1. Connect late-joiner StreamClient and verify full compositor GUI bootstrap + capabilities
  "$STREAM_PROBE" "$sock" --wait '≡' >"$TEST_ROOT/stream1.txt" || return 1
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

  # Verify PNSTRM02 Welcome + LiveResync + ChildExit(0) on clean detach.
  python3 - "$sock" "$b" <<'END_STREAM'
import socket, subprocess, sys
def read_varint(buf, i):
    val = shift = 0
    while True:
        b = buf[i]; i += 1
        val |= (b & 0x7f) << shift
        if not (b & 0x80):
            return val, i
        shift += 7
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(5)
    s.connect(sys.argv[1])
    s.sendall(b"PNSTRM02\x0a")  # WANT_MOUSE_OVERLAY | WANT_TIMED_FRAMES
    data = bytearray()
    def next_frame():
        while True:
            if len(data) >= 2:
                tag = data[0]
                try:
                    n, off = read_varint(data, 1)
                except IndexError:
                    pass
                else:
                    if len(data) >= off + n:
                        payload = bytes(data[off:off+n])
                        del data[:off+n]
                        return tag, payload
            chunk = s.recv(65536)
            assert chunk, "stream closed without ChildExit"
            data.extend(chunk)
    t0, _ = next_frame()
    t1, _ = next_frame()
    assert (t0, t1) == (0x01, 0x08), (t0, t1)  # DN_WELCOME, DN_TIMED_FRAME
    subprocess.run([sys.argv[2], "send", "comp-stream", "-k", "Escape", "-k", "C-Space", "x"], check=True)
    while True:
        tag, payload = next_frame()
        if tag == 0x05 and payload and payload[0] == 3:  # DnEvent::ChildExit
            break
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
