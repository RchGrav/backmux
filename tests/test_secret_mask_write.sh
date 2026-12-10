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

# 2. Foreground non-PTY run emits non-prefix text immediately, masks held prefix on resolution (Decision L).
go_fifo="$TMP/fg-go.fifo"
mkfifo "$go_fifo"
python3 - "$BM" "$go_fifo" <<'PY' || fail "foreground non-PTY held prefix failed"
import os, select, subprocess, sys, time
bm, go_fifo = sys.argv[1], sys.argv[2]
script = f"""
import sys
sys.stdout.write("PROMPT:Zq7-p")
sys.stdout.flush()
with open({go_fifo!r}, "r") as f:
    f.read(1)
sys.stdout.write("AFTER\\n")
sys.stdout.flush()
"""
p = subprocess.Popen([bm, "run", "--name", "fg-held", "--secret", "T=tok", "--", "python3", "-c", script],
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE)
buf = b""
deadline = time.time() + 5.0
while b"PROMPT:" not in buf:
    rem = deadline - time.time()
    assert rem > 0, f"foreground non-prefix held back! got: {buf!r}"
    r, _, _ = select.select([p.stdout], [], [], rem)
    if r:
        chunk = os.read(p.stdout.fileno(), 4096)
        assert chunk, f"unexpected EOF before prompt: {buf!r}"
        buf += chunk
assert b"Zq7-p" not in buf, f"held prefix leaked raw to foreground run: {buf!r}"
with open(go_fifo, "w") as f:
    f.write("1")
rest, err = p.communicate(timeout=5)
full = (buf + rest).decode()
assert p.returncode == 0, f"fg-held exited {p.returncode}: {err.decode()}"
assert full == "PROMPT:[secret:tok]\n", f"unexpected fg-held stdout: {full!r}"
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

# 8. Stopped viewer (full pipe + bounded queue overflow) does not stall program or .log,
# and viewer catches up cleanly with no lost or doubled lines.
stall_fifo="$TMP/stall-done.fifo"
mkfifo "$stall_fifo"
python3 - "$BM" "$stall_fifo" <<'PY' || fail "stopped viewer stalled program or lost/doubled lines"
import os, select, subprocess, sys, time
bm, fifo = sys.argv[1], sys.argv[2]
N = 9000
script = f"""
import os, sys
s = os.environ["T"]
for i in range({N}):
    sys.stdout.write(f"line={{i:05d}} pad=xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx {{s if i == 4500 else 'ok'}}\\n")
sys.stdout.flush()
with open({fifo!r}, "w") as f:
    f.write("DONE")
"""
p = subprocess.Popen([bm, "run", "--name", "fg-stall", "--secret", "T=tok", "--", "python3", "-c", script],
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE)
# Do NOT read p.stdout until the child signals DONE on the FIFO (proving zero stall!).
fd = os.open(fifo, os.O_RDONLY | os.O_NONBLOCK)
r, _, _ = select.select([fd], [], [], 10.0)
assert r, "program stalled because viewer was not reading stdout!"
done_msg = os.read(fd, 16)
os.close(fd)
assert done_msg == b"DONE", f"unexpected fifo msg: {done_msg!r}"
out, err = p.communicate(timeout=10)
assert p.returncode == 0, f"fg-stall exited {p.returncode}: {err.decode()}"
lines = out.decode().splitlines()
assert len(lines) == N, f"expected {N} lines, got {len(lines)}"
for i, ln in enumerate(lines):
    assert ln.startswith(f"line={i:05d} "), f"order/duplication error at {i}: {ln!r}"
assert "[secret:tok]" in lines[4500] and "Zq7-pAFTER" not in lines[4500], f"line 4500 not masked: {lines[4500]!r}"
PY
stall_log="$(log_path_of fg-stall)"
if grep -q "$TOK" "$stall_log"; then
  fail "fg-stall raw .log leaked plain secret!"
fi
grep -q 'line=04500 .*\[secret:tok\]' "$stall_log" || fail "fg-stall raw .log missing masked line 4500"

# 9. Background child writing after main program exits gets no SIGPIPE and its output is masked.
bg_go="$TMP/bg-go.fifo"
bg_done="$TMP/bg-done.fifo"
mkfifo "$bg_go" "$bg_done"
"$BM" run -d --name bg-child --secret T=tok -- sh -c "
(read x < \"$bg_go\"; printf 'bg=%s\n' \"\$T\"; exec >&- 2>&-; printf 'ok\n' > \"$bg_done\") &
" >/dev/null
"$BM" wait bg-child --exit --timeout 5000 >/dev/null || fail "bg-child main did not exit"
printf 'go\n' > "$bg_go"
[ "$(cat "$bg_done")" = "ok" ] || fail "bg-child did not finish cleanly"
"$BM" wait bg-child --exit --timeout 5000 >/dev/null || fail "bg-child wait --exit failed"
bg_log="$(log_path_of bg-child)"
grep -q 'bg=\[secret:tok\]' "$bg_log" || fail "bg-child raw .log missing bg=[secret:tok]: $(cat "$bg_log")"
if grep -q "$TOK" "$bg_log"; then fail "bg-child raw .log leaked plain secret!"; fi

# 10. Multi-line secret over PTY (\r\n) is masked on write.
ML_VAL="$(printf '%s\n%s\n%s' '-----BEGIN KEY-----' 'ML-SECRET-LINE-99' '-----END KEY-----')"
printf '%s' "$ML_VAL" | "$BM" secret set mlkey || fail "secret set mlkey failed"
"$BM" detach --name pty-multiline --secret K=mlkey -- sh -c 'printf "%s\n" "$K"' >/dev/null
"$BM" wait pty-multiline --exit --timeout 5000 >/dev/null || true
"$BM" secret rm mlkey || fail "secret rm mlkey failed"
ml_logs="$("$BM" logs pty-multiline)"
case "$ml_logs" in
  *"[secret:mlkey]"*) ;;
  *) fail "multi-line PTY secret not masked on write: $ml_logs" ;;
esac
case "$ml_logs" in
  *"ML-SECRET-LINE-99"*) fail "multi-line PTY secret leaked raw value!" ;;
esac

# 11. Truncated 255-byte OSC title ending in partial secret prefix strips the prefix (fail closed).
"$BM" detach --name title-trunc --secret T=tok -- python3 -c '
import sys
# 250 As + 5-byte prefix "Zq7-p" = 255 bytes; libvterm truncates at 255.
sys.stdout.write("\x1b]0;" + ("A" * 250) + "Zq7-pAFTER\x07hi\n")
sys.stdout.flush()
' >/dev/null
"$BM" wait title-trunc --exit --timeout 5000 >/dev/null || true
tt_log="$(log_path_of title-trunc)"
tt_screen="${tt_log%.log}.screen"
python3 - "$tt_screen" <<'PY' || fail "truncated title leaked unmasked secret prefix!"
import struct, sys
data = open(sys.argv[1], "rb").read()
title_len = struct.unpack_from("<H", data, 39)[0]
title = data[41:41 + title_len].decode("utf-8", errors="replace")
assert "Zq7-p" not in title, f"unmasked secret prefix leaked in truncated title: {title!r}"
assert title == "A" * 250, f"unexpected truncated title: {title!r}"
PY

# 12. Interleaved reads between two pipes (stdout+stderr and bg+restart) never defeat per-pipe masking.
python3 - "$BM" "$TOK" "$TMP" <<'PY' || fail "interleaved-pipe masking failed"
import os, subprocess, sys
bm, tok, tmp = sys.argv[1], sys.argv[2], sys.argv[3]
p = subprocess.run([bm, "run", "--name", "interleave-fds", "--secret", "T=tok", "--", "python3", "-c",
                    'import sys, time; sys.stdout.write("a=Zq7-p"); sys.stdout.flush(); '
                    'sys.stderr.write("err-mid\\n"); sys.stderr.flush(); time.sleep(0.05); '
                    'sys.stdout.write("AFTER\\n"); sys.stdout.flush()'],
                   capture_output=True, text=True, timeout=5)
assert p.returncode == 0 and p.stdout == "a=[secret:tok]\n" and p.stderr == "err-mid\n", (p.returncode, p.stdout, p.stderr)
assert tok not in p.stdout and tok not in p.stderr
# Also verify bg child from run 1 interleaved with run 2 output.
f1, f2, f3 = os.path.join(tmp, "il-go"), os.path.join(tmp, "il-flag"), os.path.join(tmp, "il-done")
os.mkfifo(f1)
os.mkfifo(f3)
script = (f'if [ ! -f "{f2}" ]; then touch "{f2}"; '
          f'(printf "bg=Zq7-p"; read x < "{f1}"; printf "AFTER\\n"; exec >&- 2>&-; printf "ok\\n" > "{f3}") & exit 1; fi; '
          f'printf "run2=ok\\n"; printf "go\\n" > "{f1}"; read d < "{f3}"; exit 0')
p2 = subprocess.run([bm, "run", "--restart", "on-failure",
                     "--name", "interleave-bg", "--secret", "T=tok", "--", "sh", "-c", script],
                    capture_output=True, text=True, timeout=8)
assert p2.returncode == 0 and tok not in p2.stdout and "run2=ok" in p2.stdout, (p2.returncode, p2.stdout, p2.stderr)
PY
il_log="$(log_path_of interleave-bg)"
if grep -qE "($TOK|Zq7-p|AFTER)" "$il_log"; then fail "interleave-bg leaked secret bytes: $(cat "$il_log")"; fi
grep -q '\[secret:tok\]' "$il_log" || fail "interleave-bg missing masked bg secret: $(cat "$il_log")"

# 13. K repro: 60,000 lines with viewer SIGSTOPed mid-stream and SIGCONTed after exit;
# every line appears exactly once in order, END is reached, and zero plain secret appears.
python3 - "$BM" "$TOK" <<'PY' || fail "K repro (60k lines STOP/CONT) failed"
import os, select, signal, subprocess, sys, time
bm, tok = sys.argv[1], sys.argv[2]
N = 60000
p = subprocess.Popen(
    [bm, "run", "--name", "k-repro", "--secret", "S=tok", "--", "python3", "-c",
     f'import os, sys; s=os.environ["S"]; '
     f'sys.stdout.write("".join(f"L{{i:05d}} {{s}}\\n" for i in range(1, {N + 1})) + "END\\n")'],
    stdout=subprocess.PIPE, stderr=subprocess.PIPE)
buf = b""
r, _, _ = select.select([p.stdout], [], [], 5.0)
assert r, "no initial output from k-repro"
buf += os.read(p.stdout.fileno(), 4096)
os.kill(p.pid, signal.SIGSTOP)
# Wait for child to finish while viewer is stopped, then resume viewer.
subprocess.run([bm, "wait", "k-repro", "--exit", "--timeout", "15000"], check=True, stdout=subprocess.DEVNULL)
os.kill(p.pid, signal.SIGCONT)
rest, err = p.communicate(timeout=15)
assert p.returncode == 0, f"k-repro exited {p.returncode}: {err.decode()}"
text = (buf + rest).decode()
assert tok not in text, "plain secret leaked in k-repro output"
lines = text.splitlines()
assert len(lines) == N + 1, f"expected {N + 1} lines, got {len(lines)}"
assert lines[-1] == "END", f"missing END, last line: {lines[-1]!r}"
for i in range(1, N + 1):
    exp = f"L{i:05d} [secret:tok]"
    if lines[i - 1] != exp:
        raise AssertionError(f"mismatch at line {i}: got {lines[i - 1]!r}, expected {exp!r}")
PY

# 14. Held prefix bytes right at live->file switch: zero lost or doubled bytes.
python3 - "$BM" "$TOK" <<'PY' || fail "held-prefix at switch failed"
import os, select, signal, subprocess, sys
bm, tok = sys.argv[1], sys.argv[2]
script = """
import os, sys
s = os.environ["S"]
for i in range(6000):
    sys.stdout.write(f"H{i:04d}=" + s[:5])
    sys.stdout.flush()
    sys.stdout.write(s[5:] + "\\n")
    sys.stdout.flush()
sys.stdout.write("DONE\\n")
"""
p = subprocess.Popen([bm, "run", "--name", "held-switch", "--secret", "S=tok", "--", "python3", "-c", script],
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE)
r, _, _ = select.select([p.stdout], [], [], 5.0)
assert r
buf = os.read(p.stdout.fileno(), 2048)
os.kill(p.pid, signal.SIGSTOP)
subprocess.run([bm, "wait", "held-switch", "--exit", "--timeout", "15000"], check=True, stdout=subprocess.DEVNULL)
os.kill(p.pid, signal.SIGCONT)
rest, err = p.communicate(timeout=15)
assert p.returncode == 0, f"held-switch exited {p.returncode}: {err.decode()}"
lines = (buf + rest).decode().splitlines()
assert len(lines) == 6001 and lines[-1] == "DONE", f"got {len(lines)} lines, last={lines[-1:]}"
for i in range(6000):
    assert lines[i] == f"H{i:04d}=[secret:tok]", f"bad line {i}: {lines[i]!r}"
PY

# 15. J: SIGKILLing the output-capture helper lets viewer fall back to file-watch cleanly.
j_fifo="$TMP/j-go.fifo"
mkfifo "$j_fifo"
python3 - "$BM" "$j_fifo" "$RECORDS" <<'PY' || fail "SIGKILL helper fallback failed"
import json, os, select, signal, subprocess, sys
bm, fifo, records = sys.argv[1], sys.argv[2], sys.argv[3]
script = f'import sys; sys.stdout.write("START\\n"); sys.stdout.flush(); open({fifo!r}).read(1)'
p = subprocess.Popen([bm, "run", "--name", "j-kill", "--secret", "T=tok", "--", "python3", "-c", script],
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE)
assert select.select([p.stdout], [], [], 5.0)[0]
buf = os.read(p.stdout.fileno(), 4096)
assert b"START\n" in buf, f"missing START: {buf!r}"
rec = next(json.load(open(os.path.join(r, fn))) for r, _, fns in os.walk(records)
           if "/public" not in r for fn in fns if fn.endswith(".json") and "j-kill" in open(os.path.join(r, fn)).read())
ppid = int(subprocess.check_output(["ps", "-o", "ppid=", "-p", str(rec["pid"])]).strip())
os.kill(ppid, signal.SIGKILL)
with open(fifo, "w") as f:
    f.write("1")
rest, err = p.communicate(timeout=12)
assert buf + rest == b"START\n", f"unexpected viewer output after helper SIGKILL: {(buf + rest)!r}"
PY

# 16. M: --restart --secret with a background child holding stdout open still restarts promptly.
m_flag="$TMP/m-flag"
"$BM" -d --quiet --restart on-failure --restart-delay 0 --name m-restart-bg --secret T=tok -- sh -c "
if [ ! -f \"$m_flag\" ]; then touch \"$m_flag\"; (sleep 5) & printf 'attempt1=%s\n' \"\$T\"; exit 1; fi
printf 'attempt2=%s\n' \"\$T\"; exit 0
" >/dev/null
"$BM" wait m-restart-bg --exit --timeout 3000 >/dev/null || fail "M: --restart --secret blocked on bg child!"
m_log="$(log_path_of m-restart-bg)"
grep -q 'attempt1=\[secret:tok\]' "$m_log" || fail "M: missing attempt1: $(cat "$m_log")"
grep -q 'attempt2=\[secret:tok\]' "$m_log" || fail "M: missing attempt2: $(cat "$m_log")"
if grep -q "$TOK" "$m_log"; then fail "M: raw secret in log!"; fi

# 17. N & Y: --split-output preserves stream labels for held prefix bytes (cross-stream and EOF).
python3 - "$BM" <<'PY' || fail "N/Y: stream label for held prefix was wrong"
import subprocess, sys
bm = sys.argv[1]
p = subprocess.run([bm, "run", "--name", "n-split", "--secret", "T=tok", "--", "python3", "-c",
                    'import sys; sys.stdout.write("Zq7-p"); sys.stdout.flush(); sys.stderr.write("err-msg\\n")'],
                   capture_output=True, text=True, timeout=5)
assert p.returncode == 0 and p.stdout == "Zq7-p" and p.stderr == "err-msg\n", (p.returncode, p.stdout, p.stderr)
p2 = subprocess.run([bm, "run", "--name", "y-eof", "--secret", "T=tok", "--", "python3", "-c",
                     'import sys; sys.stdout.write("Zq7-"); sys.stdout.flush(); sys.stderr.write("p")'],
                    capture_output=True, text=True, timeout=5)
assert p2.returncode == 0 and p2.stdout == "Zq7-" and p2.stderr == "p", (p2.returncode, p2.stdout, p2.stderr)
PY

# 18. Foreground run --restart --secret with bg child returns within bound, shows restart line, and cleans up bg child.
python3 - "$BM" "$TOK" "$TMP" <<'PY' || fail "fg-restart-bg failed"
import os, signal, subprocess, sys
bm, tok, tmp = sys.argv[1], sys.argv[2], sys.argv[3]
flag, pidf = os.path.join(tmp, "fg-m-flag"), os.path.join(tmp, "fg-m-bg.pid")
script = (f'if [ ! -f "{flag}" ]; then touch "{flag}"; sleep 30 & echo $! > "{pidf}"; '
          f'printf "fg1=%s\\n" "$T"; exit 1; fi; printf "fg2=%s\\n" "$T"; exit 0')
try:
    p = subprocess.run([bm, "run", "--restart", "on-failure", "--name", "fg-restart-bg",
                        "--secret", "T=tok", "--", "sh", "-c", script],
                       capture_output=True, text=True, timeout=8)
    assert p.returncode == 0, f"fg-restart-bg exited {p.returncode}: {p.stderr}"
    assert "fg1=[secret:tok]" in p.stdout and "fg2=[secret:tok]" in p.stdout, f"missing masked output: {p.stdout!r}"
    assert tok not in p.stdout and tok not in p.stderr, "fg-restart-bg leaked plain secret!"
    assert "backmux: restarting " in p.stderr, f"missing live restart notice in stderr: {p.stderr!r}"
finally:
    if os.path.exists(pidf):
        try: os.kill(int(open(pidf).read().strip()), signal.SIGTERM)
        except OSError: pass
PY
"$BM" end fg-restart-bg >/dev/null 2>&1 || true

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

echo "test_secret_mask_write: PASS (all 18 write-time masking tests)"
