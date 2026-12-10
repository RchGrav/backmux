# Pipe-capture, live-view overflow, interleaving, and restart masking tests
# (sourced by tests/test_secret_mask_write.sh).

# 12. Deterministic interleaved reads between two pipes (stdout+stderr and bg+restart) never defeat per-pipe masking.
python3 - "$BM" "$TOK" "$TMP" <<'PY' || fail "interleaved-pipe masking failed"
import os, select, signal, subprocess, sys, time
bm, tok, tmp = sys.argv[1], sys.argv[2], sys.argv[3]
def read_until(fd, needle):
    buf, end = b"", time.monotonic() + 5.0
    while needle not in buf:
        rem = end - time.monotonic()
        assert rem > 0, f"timed out waiting for {needle!r}, got {buf!r}"
        if select.select([fd], [], [], rem)[0]:
            c = os.read(fd, 4096)
            assert c, f"EOF before {needle!r}, got {buf!r}"
            buf += c
    return buf
f1, f2 = os.path.join(tmp, "il-1"), os.path.join(tmp, "il-2")
os.mkfifo(f1); os.mkfifo(f2)
py = (f'import sys; sys.stdout.write("A:Zq7-p"); sys.stdout.flush(); open({f1!r}).read(1); '
      f'sys.stderr.write("err-mid\\n"); sys.stderr.flush(); open({f2!r}).read(1); '
      f'sys.stdout.write("AFTER\\n"); sys.stdout.flush()')
p = subprocess.Popen([bm, "run", "--name", "interleave-fds", "--secret", "T=tok", "--", "python3", "-c", py],
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE)
try:
    o1 = read_until(p.stdout.fileno(), b"A:")
    assert b"Zq7-p" not in o1
    open(f1, "w").write("1")
    e1 = read_until(p.stderr.fileno(), b"err-mid\n")
    open(f2, "w").write("1")
    o2, e2 = p.communicate(timeout=5)
    out, err = (o1 + o2).decode(), (e1 + e2).decode()
    assert p.returncode == 0 and out == "A:[secret:tok]\n" and err == "err-mid\n", (p.returncode, out, err)
finally:
    subprocess.run([bm, "end", "interleave-fds"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if p.poll() is None: p.kill(); p.wait()
# Part 2: bg child from run 1 interleaved with run 2 output (with clean timeout/signal teardown).
g1, fl, dn, pidf = [os.path.join(tmp, x) for x in ("il-go", "il-flag", "il-done", "il-bg.pid")]
os.mkfifo(g1); os.mkfifo(dn)
sh = (f'if [ ! -f "{fl}" ]; then touch "{fl}"; '
      f'(printf "bg=Zq7-p"; read x < "{g1}"; printf "AFTER\\n"; exec >&- 2>&-; printf "ok\\n" > "{dn}") & '
      f'echo $! > "{pidf}"; exit 1; fi; printf "run2=ok\\n"; printf "go\\n" > "{g1}"; read d < "{dn}"; exit 0')
try:
    p2 = subprocess.run([bm, "run", "--restart", "on-failure", "--name", "interleave-bg",
                         "--secret", "T=tok", "--", "sh", "-c", sh], capture_output=True, text=True, timeout=8)
    assert p2.returncode == 0 and tok not in p2.stdout and "run2=ok" in p2.stdout, (p2.returncode, p2.stdout, p2.stderr)
finally:
    subprocess.run([bm, "end", "interleave-bg"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if os.path.exists(pidf):
        try: os.kill(int(open(pidf).read().strip()), signal.SIGKILL)
        except OSError: pass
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

# 17. Stream labels preserved for held prefixes; at EOF >=4 bytes mask to [secret:tok], 1-3 bytes stay plain.
python3 - "$BM" <<'PY' || fail "N/Y: stream label or EOF partial-prefix rule was wrong"
import subprocess, sys
bm = sys.argv[1]
for name, code, exp_o, exp_e in [
    ("n-split", 'import sys; sys.stdout.write("Zq7-p"); sys.stdout.flush(); sys.stderr.write("err-msg\\n")', "[secret:tok]", "err-msg\n"),
    ("y-eof4", 'import sys; sys.stdout.write("Zq7-"); sys.stdout.flush(); sys.stderr.write("p")', "[secret:tok]", "p"),
    ("y-eof3", 'import sys; sys.stdout.write("Zq7"); sys.stdout.flush(); sys.stderr.write("e\\n")', "Zq7", "e\n"),
]:
    p = subprocess.run([bm, "run", "--name", name, "--secret", "T=tok", "--", "python3", "-c", code],
                       capture_output=True, text=True, timeout=5)
    assert (p.returncode, p.stdout, p.stderr) == (0, exp_o, exp_e), (name, p.returncode, p.stdout, p.stderr)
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
