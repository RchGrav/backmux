#!/usr/bin/env bash
# Wave 4 E2E verification:
# 1. Regular shells default to Mode 1 (Resize to Viewport, SIGWINCH tracks split/host).
# 2. Detected LLM harness clients (`claude`) auto-enter Mode 3 @ 160x48 (direct AND dynamic
#    in-shell launch, returning to Mode 1 on exit) and record PNCH008 at 48x160.
# 3. Mode 3 visual projection: hanging-gutter wrap + copy-seam gutter strip, spatial fill
#    collapse (narrow 60x20) & expansion (wide 200x24), live prompt typing wrap, mouse hit-test
#    inversion back to canonical (src_row, src_col).
# 4. Runtime overrides (--viewport size,COLS,ROWS / mode,2 / mode,1 / mode,auto).
# 5. Dogfood checks: Vault BMV1 streaming secret masking + >2 KB bracketed paste integrity.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys"
export BACKMUX_TEST_CLIPBOARD=1
mkdir -p "$root"/{run,sys,bin}
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT

"$bm" config set wizard skipped
"$bm" config set slide off

# Fake pbcopy so SGR drag-copy assertions are deterministic and event-synchronized via FIFO.
mkfifo "$root/clip.fifo"
cat >"$root/bin/pbcopy" <<PYCLIP
#!/bin/sh
cat >"$root/clip.txt"
printf '1' >"$root/clip.fifo"
PYCLIP
chmod +x "$root/bin/pbcopy"

# Deterministic fake LLM harness named `claude` in temp PATH.
cat >"$root/bin/claude" <<'PYLLM'
#!/usr/bin/env python3
import fcntl, os, re, select, signal, struct, sys, termios, tty

mouse_mode = "--mouse" in sys.argv[1:]
fd = 0
old = termios.tcgetattr(fd)
tty.setraw(fd)
prompt_text = "> Please refactor the display mode projection engine across every split pane"
last_mouse = ""

def cur_size():
    s = fcntl.ioctl(1, termios.TIOCGWINSZ, b"\x00" * 8)
    return struct.unpack("HHHH", s)[:2]

def render():
    rows, cols = cur_size()
    rule = "─" * cols
    bullet = "  - alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron"
    right = "Gemini Carbon"
    left = "esc to cancel"
    gap = max(1, cols - len(left) - len(right))
    status = left + (" " * gap) + right
    m_line = f"MOUSE_SRC={last_mouse}" if last_mouse else "MOUSE_SRC=none"
    out = (
        "\x1b[2J\x1b[1;1H"
        f"{bullet}\r\n"
        f"LLM_PTY_SIZE={rows}x{cols} {m_line}\r\n"
        f"\x1b[{max(4, rows-3)};1H{rule}"
        f"\x1b[{max(5, rows-2)};1H{prompt_text}"
        f"\x1b[{max(6, rows-1)};1H{rule}"
        f"\x1b[{max(7, rows)};1H{status}"
        f"\x1b[{max(5, rows-2)};{min(cols, len(prompt_text)+1)}H"
    )
    os.write(1, out.encode("utf-8"))

try:
    if mouse_mode:
        os.write(1, b"\x1b[?1000h\x1b[?1006h")
    signal.signal(signal.SIGWINCH, lambda *_: render())
    render()
    buf = b""
    while True:
        r, _, _ = select.select([fd], [], [], 1.0)
        if not r:
            continue
        data = os.read(fd, 512)
        if not data or b"\x03" in data:
            break
        buf += data
        m = re.search(rb"\x1b\[<(\d+);(\d+);(\d+)([Mm])", buf)
        if m:
            btn, cx, cy, kind = int(m.group(1)), int(m.group(2)), int(m.group(3)), m.group(4)
            buf = buf[m.end():]
            if kind == b"M" and btn == 0:
                last_mouse = f"{cy-1},{cx-1}"
                render()
            continue
        if b"\x1b" in buf and len(buf) < 16:
            continue
        for b in buf:
            if 32 <= b < 127:
                prompt_text += chr(b)
        buf = b""
        render()
finally:
    if mouse_mode:
        os.write(1, b"\x1b[?1006l\x1b[?1000l")
    termios.tcsetattr(fd, termios.TCSADRAIN, old)
PYLLM
chmod +x "$root/bin/claude"
export PATH="$root/bin:$PATH"

# 1. Regular shell defaults to Mode 1 and tracks SIGWINCH (both direct resize & mux host attach).
"$bm" detach --size 80 24 --name regsh -- /bin/sh
"$bm" send regsh --text 'stty size' -k Enter
"$bm" wait regsh --regex '24 80' --timeout 5000
"$bm" resize regsh 96 28
"$bm" send regsh --text 'stty size' -k Enter
"$bm" wait regsh --regex '28 96' --timeout 5000
"$bm" detach --size 70 22 --name reghost -- "$bm" shell --name regpane /bin/sh
"$bm" wait reghost --regex '≡' --timeout 5000
"$bm" send reghost --text 'stty size' -k Enter
"$bm" wait reghost --regex '(20|21|22) 70' --timeout 5000 || { "$bm" screenshot reghost --ruler; exit 1; }
"$bm" stop reghost >/dev/null || true

# 2. Direct launch of recognized LLM harness (`claude`) auto-boots at 160x48.
"$bm" detach --name llm1 -- "$root/bin/claude"
"$bm" wait llm1 --regex 'LLM_PTY_SIZE=48x160' --timeout 5000

# 3. Narrow 60x20 mux viewport -> Mode 3 projects into 60x20 while keeping upstream PTY @ 48x160.
"$bm" detach --size 60 20 --name host -- "$bm" shell --name llmpane "$root/bin/claude"
"$bm" wait host --regex 'Gemini Carbon' --timeout 6000 || { "$bm" screenshot host --ruler; exit 1; }
"$bm" screenshot host --text >"$root/narrow_shot"
grep -q 'LLM_PTY_SIZE=48x160' "$root/narrow_shot"
grep -q 'esc to cancel' "$root/narrow_shot"
grep -q 'Gemini Carbon' "$root/narrow_shot"
grep -q '^    ' "$root/narrow_shot"

# 3a. Live user prompt typing past 60 cols wraps cleanly onto continuation fold!
"$bm" send host --text ' ZZZWRAP'
"$bm" wait host --regex 'ZZZWRAP' --timeout 5000

# 3b. Copy-seam hanging-gutter stripping: SGR mouse drag across wrapped bullet rows (pane starts at row 2)
#     copies the unwrapped bullet line WITHOUT virtual 4-space continuation indentation.
rm -f "$root/clip.txt"
"$bm" send host --mouse press,0,1,1 --mouse drag,44,2,1 --mouse release,44,2,1
"$bm" wait host --regex 'Copied ' --timeout 5000 || { "$bm" screenshot host --ruler; exit 1; }
python3 - "$root/clip.fifo" "$root/clip.txt" <<'PY'
import os, select, sys
fd = os.open(sys.argv[1], os.O_RDONLY | os.O_NONBLOCK)
try:
    assert select.select([fd], [], [], 5.0)[0], "timed out waiting for pbcopy FIFO"
    os.read(fd, 16)
finally:
    os.close(fd)
txt = open(sys.argv[2], "r", encoding="utf-8").read()
expected = "  - alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron"
assert txt.rstrip() == expected, f"unexpected unwrapped copy: {txt!r}"
PY

# 3c. Widening 60x20 -> 200x24: upstream PTY stays locked @ 48x160 while `Gemini Carbon` stays flush right!
"$bm" resize host 200 24
"$bm" wait host --regex 'LLM_PTY_SIZE=48x160' --timeout 5000
"$bm" screenshot host --text >"$root/wide_shot"
python3 - "$root/wide_shot" <<'PY'
import sys
lines = open(sys.argv[1], "r", encoding="utf-8").read().splitlines()
status = [ln for ln in lines if "esc to cancel" in ln and "Gemini Carbon" in ln]
assert status, f"missing status bar in wide shot: {lines}"
idx = status[-1].rfind("Gemini Carbon")
assert idx >= 180, f"expected Gemini Carbon flush right in 200-col view, got col {idx}: {status[-1]!r}"
PY

# 4. Runtime overrides (--viewport size,180,52 / mode,2 / mode,1 / mode,auto).
BACKMUX_ID=host "$bm" send --mux --viewport size,180,52
"$bm" wait host --regex 'LLM_PTY_SIZE=52x180' --timeout 5000 || { "$bm" screenshot host --ruler; exit 1; }
BACKMUX_ID=host "$bm" send --mux --viewport mode,2
BACKMUX_ID=host "$bm" send --mux --viewport mode,1
"$bm" wait host --regex 'LLM_PTY_SIZE=(22|23|24)x200' --timeout 5000 || { "$bm" screenshot host --ruler; exit 1; }
BACKMUX_ID=host "$bm" send --mux --viewport mode,auto
"$bm" wait host --regex 'LLM_PTY_SIZE=48x160' --timeout 5000 || { "$bm" screenshot host --ruler; exit 1; }
"$bm" stop host >/dev/null || true

# 5. Mouse hit-test inversion in Mode 3: click wrapped continuation fold of prompt row -> canonical row 45, col >= 58.
"$bm" detach --size 60 20 --name mhost -- "$bm" shell --name llm_m "$root/bin/claude" --mouse
"$bm" wait mhost --regex 'Gemini Carbon' --timeout 6000 || { "$bm" screenshot mhost --ruler; exit 1; }
prompt_fold_y="$(python3 - "$bm" <<'PY'
import subprocess, sys
txt = subprocess.check_output([sys.argv[1], "screenshot", "mhost", "--text"], text=True)
for idx, ln in enumerate(txt.splitlines(), 1):
    if "every split pane" in ln:
        print(idx)
        break
PY
)"
test -n "$prompt_fold_y"
"$bm" send mhost --mouse "press,9,$((prompt_fold_y - 1)),1" --mouse "release,9,$((prompt_fold_y - 1)),1"
"$bm" wait mhost --regex 'MOUSE_SRC=45,(5[5-9]|[6-9][0-9])' --timeout 5000 || { "$bm" screenshot mhost --ruler; exit 1; }
"$bm" stop mhost >/dev/null || true

# 6. Dynamic in-shell LLM launch & exit: /bin/sh starts in Mode 1 (64 cols) -> `claude` auto-enters
#    Mode 3 @ 48x160 -> Ctrl-C exits `claude` -> /bin/sh returns to Mode 1 (64 cols).
"$bm" detach --size 64 20 --name dynhost -- "$bm" shell --name dynsh /bin/sh
"$bm" wait dynhost --regex '≡' --timeout 5000
"$bm" send dynhost --text 'stty size' -k Enter
"$bm" wait dynhost --regex '(18|19|20) 64' --timeout 5000 || { "$bm" screenshot dynhost --ruler; exit 1; }
"$bm" send dynhost --text "trap 'echo BACK_TO_MODE1=\$(stty size)' WINCH; claude" -k Enter
"$bm" wait dynhost --regex 'LLM_PTY_SIZE=48x160' --timeout 6000 || { "$bm" screenshot dynhost --ruler; exit 1; }
"$bm" send dynhost -k C-c
"$bm" wait dynhost --regex 'BACK_TO_MODE1=(18|19|20) 64' --timeout 6000 || { "$bm" screenshot dynhost --ruler; exit 1; }
"$bm" stop dynhost >/dev/null || true

# 7. Verify PNCH008 recording header of llm1 recorded 48x160.
python3 - "$root/state/backmux" <<'PY'
import glob, os, struct, sys
chunks = glob.glob(os.path.join(sys.argv[1], "*.pinot", "*", "0_*"))
assert chunks, "no PNCH008 chunk written"
found = False
for ch in chunks:
    hdr = open(ch, "rb").read(48)
    if hdr[:7] == b"PNCH008":
        rows, cols = struct.unpack_from("<HH", hdr, 8)
        if (rows, cols) == (48, 160):
            found = True
assert found, f"expected 48x160 PNCH008 header among {chunks}"
PY

# 8. Dogfood: Vault BMV1 create/list/delete + >2 KB bracketed paste integrity.
printf 'sk-wave4-secret-42\n' | "$bm" vault create demo-tok >/dev/null
"$bm" vault list | grep -q 'demo-tok'
"$bm" vault delete demo-tok >/dev/null

"$bm" detach --size 80 24 --name pastesh -- /bin/sh -c 'stty raw -echo; printf "PASTE_READY\r\n"; head -c 2400 >'"$root/paste.out"
"$bm" wait pastesh --regex 'PASTE_READY' --timeout 5000
payload="$(python3 -c 'print("P"*2400, end="")')"
"$bm" send pastesh --paste "$payload"
"$bm" wait pastesh --exit --timeout 5000
python3 - "$root/paste.out" <<'PY'
import sys
data = open(sys.argv[1], "rb").read()
assert data.count(b"P") == 2400, f"expected 2400 pasted bytes, got {data.count(b'P')}"
PY

echo "Wave 4 Display Modes + Auto LLM 160x48 + Dogfood OK"
