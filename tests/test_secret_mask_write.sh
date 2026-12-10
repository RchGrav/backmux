#!/usr/bin/env bash
# Edge-case tests for write-time secret masking:
# - attach replay with held prefix (-di)
# - foreground non-PTY prompt with held prefix (zero holdback)
# - in-place cell-for-cell .screen masking (CJK wide chars, combining marks, colors)
# - soft-wrapped .screen masking
# - .altscreen and OSC title masking
# - --restart with --secret
# - C broker .msgs masking
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_secret_mask_write: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-secret-mw.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$TMP/system"
if [ "$(id -u)" -eq 0 ]; then RECORDS="$BACKMUX_TEST_SYSTEM_STATE_DIR"; else RECORDS="$XDG_STATE_HOME/backmux"; fi

fail() {
  echo "test_secret_mask_write: FAIL: $*" >&2
  exit 1
}

log_path_of() {
  local rec
  rec="$(grep -rl "$1" "$RECORDS" 2>/dev/null | grep '\.json$' | grep -v '/public/' | head -n 1)"
  [ -f "$rec" ] || fail "missing record for $1"
  python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["log_path"])' "$rec"
}

TOK='Zq7-pAFTER'
printf '%s' "$TOK" | "$BM" secret set tok || fail "secret set tok failed"

# 1. Attach replay includes held prefix (-di --secret T=tok).
"$BM" -di --quiet --name replay-held --secret T=tok -- python3 -c '
import sys
sys.stdout.write("before Zq7-p")
sys.stdout.flush()
line = sys.stdin.readline().strip()
sys.stdout.write("AFTER(" + line + ")\n")
sys.stdout.flush()
' >/dev/null
"$BM" wait replay-held --match 'before' --timeout 5000 >/dev/null || fail "wait replay-held failed"
attach_out="$(printf 'hello\n' | "$BM" attach replay-held || true)"
case "$attach_out" in
  *"before Zq7-pAFTER(hello)"*) ;;
  *) fail "attach replay lost held prefix: $attach_out" ;;
esac
"$BM" wait replay-held --exit --timeout 5000 >/dev/null || true

# 2. Foreground non-PTY prompt with held prefix is shown immediately (zero holdback).
go_file="$TMP/fg-go"
python3 - "$BM" "$go_file" <<'PY' || fail "foreground non-PTY held prefix blocked or leaked"
import os, select, subprocess, sys, time
bm, go_file = sys.argv[1], sys.argv[2]
script = f"""
import os, sys, time
sys.stdout.write("PROMPT:Zq7-p")
sys.stdout.flush()
deadline = time.time() + 5.0
while not os.path.exists({go_file!r}):
    assert time.time() < deadline, "timed out waiting for go_file"
    time.sleep(0.02)
sys.stdout.write("AFTER\\n")
sys.stdout.flush()
"""
p = subprocess.Popen([bm, "run", "--name", "fg-held", "--secret", "T=tok", "--", "python3", "-c", script],
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE)
buf = b""
deadline = time.time() + 5.0
while b"PROMPT:Zq7-p" not in buf:
    rem = deadline - time.time()
    assert rem > 0, f"foreground output held back! got so far: {buf!r}"
    r, _, _ = select.select([p.stdout], [], [], rem)
    if r:
        chunk = os.read(p.stdout.fileno(), 4096)
        assert chunk, f"unexpected EOF before prompt: {buf!r}"
        buf += chunk
open(go_file, "w").close()
rest, err = p.communicate(timeout=5)
full = (buf + rest).decode()
assert p.returncode == 0, f"fg-held exited {p.returncode}: {err.decode()}"
assert full == "PROMPT:Zq7-pAFTER\n", f"unexpected fg-held stdout: {full!r}"
PY
fg_log="$(log_path_of fg-held)"
[ "$(cat "$fg_log")" = "PROMPT:[secret:tok]" ] || fail "fg-held raw .log not masked: $(cat "$fg_log")"

# 3. In-place cell-for-cell .screen masking preserves CJK wide chars, combining marks, and colors.
"$BM" detach --name screen-cells --secret T=tok -- python3 -c '
import sys
sys.stdout.write("\x1b[31m\u6f22\x1b[32me\u0301\x1b[33mZq7-pAFTER\x1b[34m\u5b57\x1b[0m\n")
sys.stdout.flush()
' >/dev/null
"$BM" wait screen-cells --exit --timeout 5000 >/dev/null || true
cells_log="$(log_path_of screen-cells)"
cells_screen="${cells_log%.log}.screen"
python3 - "$cells_screen" "$TOK" <<'PY' || fail "in-place .screen cell preservation failed"
import struct, sys
data = open(sys.argv[1], "rb").read()
tok = sys.argv[2]
assert data[:8] == b"HSNAP3\x00\x00"
rows, cols = struct.unpack_from("<HH", data, 8)
title_len = struct.unpack_from("<H", data, 39)[0]
pos = 41 + title_len
cells = []
for _ in range(rows * cols):
    ch, width, attrs, flags = struct.unpack_from("<IBBB", data, pos)
    fg = data[pos + 7:pos + 10]
    fg_idx = data[pos + 13]
    mcount = data[pos + 15]
    marks = list(struct.unpack_from(f"<{mcount}I", data, pos + 16)) if mcount else []
    pos += 16 + 4 * mcount
    cells.append((ch, width, attrs, flags, fg, fg_idx, marks))
# Row 0 layout: col 0-1 = 漢 (width 2 + width 0, red idx 1), col 2 = e + U+0301 (green idx 2),
# cols 3..12 = 10 '*' cells (yellow idx 3), col 13-14 = 字 (width 2 + width 0, blue idx 4).
assert cells[0][0] == 0x6f22 and cells[0][1] == 2 and cells[0][5] == 1, f"CJK 漢 damaged: {cells[0]}"
assert cells[1][1] == 0, f"CJK 漢 continuation damaged: {cells[1]}"
assert cells[2][0] == ord("e") and cells[2][6] == [0x0301] and cells[2][5] == 2, f"combining é damaged: {cells[2]}"
for c in range(3, 3 + len(tok)):
    assert cells[c][0] == ord("*") and cells[c][1] == 1 and cells[c][5] == 3, f"secret cell {c} wrong: {cells[c]}"
assert cells[13][0] == 0x5b57 and cells[13][1] == 2 and cells[13][5] == 4, f"CJK 字 damaged: {cells[13]}"
assert cells[14][1] == 0, f"CJK 字 continuation damaged: {cells[14]}"
text = "".join(chr(c[0]) if c[0] else " " for c in cells)
assert tok not in text, "plain secret leaked in .screen"
PY

# 4. Soft-wrapped secret in .screen (--size 12 6).
"$BM" detach --size 12 6 --name screen-wrap --secret T=tok -- python3 -c '
import sys
sys.stdout.write("xxxxZq7-pAFTERyy\n")
sys.stdout.flush()
' >/dev/null
"$BM" wait screen-wrap --exit --timeout 5000 >/dev/null || true
wrap_log="$(log_path_of screen-wrap)"
wrap_screen="${wrap_log%.log}.screen"
python3 - "$wrap_screen" "$TOK" <<'PY' || fail "soft-wrapped .screen masking failed"
import struct, sys
data = open(sys.argv[1], "rb").read()
tok = sys.argv[2]
rows, cols = struct.unpack_from("<HH", data, 8)
title_len = struct.unpack_from("<H", data, 39)[0]
pos = 41 + title_len
cells = []
for _ in range(rows * cols):
    ch, width, attrs, flags = struct.unpack_from("<IBBB", data, pos)
    mcount = data[pos + 15]
    pos += 16 + 4 * mcount
    cells.append((ch, flags))
row0 = "".join(chr(c[0]) if c[0] else " " for c in cells[:cols])
row1 = "".join(chr(c[0]) if c[0] else " " for c in cells[cols:2 * cols])
assert row0 == "xxxx********", f"unexpected row0: {row0!r}"
assert row1.startswith("**yy"), f"unexpected row1: {row1!r}"
assert (cells[cols][1] & 0x10) != 0, "BACKMUX_CELL_WRAPPED lost on row 1 col 0"
PY

# 5. .altscreen and OSC title masking.
"$BM" detach --name screen-alt --secret T=tok -- python3 -c '
import sys
sys.stdout.write("\x1b]0;title-Zq7-pAFTER\x07\x1b[?1049hALT=Zq7-pAFTER\x1b[?1049lMAIN=ok\n")
sys.stdout.flush()
' >/dev/null
"$BM" wait screen-alt --exit --timeout 5000 >/dev/null || true
alt_log="$(log_path_of screen-alt)"
alt_base="${alt_log%.log}"
[ -f "${alt_base}.altscreen" ] || fail "missing .altscreen"
python3 - "${alt_base}.screen" "${alt_base}.altscreen" "$TOK" <<'PY' || fail ".altscreen or title masking failed"
import struct, sys
def parse(path):
    data = open(path, "rb").read()
    rows, cols = struct.unpack_from("<HH", data, 8)
    title_len = struct.unpack_from("<H", data, 39)[0]
    title = data[41:41 + title_len].decode("utf-8", errors="replace")
    pos = 41 + title_len
    chars = []
    for _ in range(rows * cols):
        ch = struct.unpack_from("<I", data, pos)[0]
        mcount = data[pos + 15]
        pos += 16 + 4 * mcount
        chars.append(chr(ch) if ch else " ")
    return title, "".join(chars)
tok = sys.argv[3]
t_main, s_main = parse(sys.argv[1])
t_alt, s_alt = parse(sys.argv[2])
assert t_main == "title-[secret:tok]", f"unmasked .screen title: {t_main!r}"
assert tok not in t_alt and tok not in s_main and tok not in s_alt, "plain secret in screen/altscreen"
assert f"ALT={'*' * len(tok)}" in s_alt, f".altscreen missing masked cells: {s_alt!r}"
PY

# 6. --restart with --secret masks every attempt on disk.
flag_file="$TMP/restart-flag"
"$BM" -d --quiet --restart on-failure --restart-delay 0 --name restart-sec --secret T=tok -- sh -c "
if [ ! -f \"$flag_file\" ]; then
  touch \"$flag_file\"
  printf 'try1=%s\n' \"\$T\"
  exit 1
fi
printf 'try2=%s\n' \"\$T\"
exit 0
" >/dev/null
"$BM" wait restart-sec --exit --timeout 5000 >/dev/null || true
restart_log="$(log_path_of restart-sec)"
grep -q 'try1=\[secret:tok\]' "$restart_log" || fail "restart log missing try1=[secret:tok]: $(cat "$restart_log")"
grep -q 'try2=\[secret:tok\]' "$restart_log" || fail "restart log missing try2=[secret:tok]: $(cat "$restart_log")"
if grep -q "$TOK" "$restart_log"; then
  fail "restart log leaked plain secret!"
fi

# 7. C broker .msgs masks secrets before hex-encoding on disk.
"$BM" detach --name msgs-sec --secret T=tok -- sleep 10 >/dev/null
"$BM" msg msgs-sec "hi $TOK end" >/dev/null || fail "backmux msg failed"
"$BM" kill msgs-sec >/dev/null 2>&1 || true
msgs_log="$(log_path_of msgs-sec)"
msgs_file="${msgs_log%.log}.msgs"
[ -f "$msgs_file" ] || fail "missing .msgs file $msgs_file"
python3 - "$msgs_file" "$TOK" <<'PY' || fail ".msgs leaked plain secret!"
import sys
raw = open(sys.argv[1], "r").read()
tok = sys.argv[2]
assert tok not in raw and tok.encode().hex() not in raw, f"secret leaked in raw .msgs: {raw!r}"
decoded = "".join(bytes.fromhex(line.split()[4]).decode("utf-8", errors="replace") for line in raw.splitlines() if line.strip())
assert "hi [secret:tok] end" in decoded, f"expected masked msg in .msgs, got: {decoded!r}"
assert tok not in decoded, f"plain secret decoded from .msgs: {decoded!r}"
PY

# Remove tok from vault and confirm replay-held's compressed .log was masked on write.
"$BM" secret rm tok || fail "secret rm tok failed"
replay_logs="$("$BM" logs replay-held)"
case "$replay_logs" in
  *"before [secret:tok](hello)"*) ;;
  *) fail "replay-held compressed .log not masked on write: $replay_logs" ;;
esac
case "$replay_logs" in
  *"$TOK"*) fail "replay-held compressed .log leaked plain secret!" ;;
esac

echo "test_secret_mask_write: PASS (replay held-prefix, fg zero-holdback, in-place CJK/combining/color .screen, wrap, .altscreen/title, --restart, .msgs)"
