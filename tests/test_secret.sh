#!/usr/bin/env bash
# Exercise the vault commands and process output masking.
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_secret: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi

if [ "${1:-}" != --managed ]; then
  TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-secret-test.XXXXXX")"
  trap 'rm -rf "$TMP"' EXIT
  export HOME="$TMP"
  export XDG_STATE_HOME="$TMP/.local/state"
  export XDG_CONFIG_HOME="$TMP/.config"
  # As root, launches record their processes in the system store, kept here in
  # TMP; its public/ entries hold no recipe, so the checks below skip them.
  export BACKMUX_TEST_SYSTEM_STATE_DIR="$TMP/system"
  export BACKMUX_VAULT_TEST_ROOT="$TMP"
  # A claimed session, a recognized executable name and a managed shell are
  # each insufficient. Ordinary process launches still work in this store.
  printf 'temporary-fixture' | "$BM" vault create external
  for reader in person agent; do
    page="$(BACKMUX_TEST_HELP_READER="$reader" "$BM" help vault)"
    [[ "$page" != *--secret* && "$page" != *"Verify the sender"* ]]
  done
  page="$("$BM" help --full vault)"
  [[ "$page" != *--secret* && "$page" != *"Verify the sender"* ]]
  printf '#!/bin/sh\n"$@"\n' >"$TMP/codex"
  chmod +x "$TMP/codex"
  if BACKMUX_ID=123456abcdef BACKMUX_ROLE=operator "$TMP/codex" "$BM" run --secret KEY=external -- true >"$TMP/out" 2>&1; then exit 1; fi
  grep -q 'Only Backmux agents' "$TMP/out"
  if "$BM" run -- "$BM" run --secret KEY=external -- true >"$TMP/out" 2>&1; then exit 1; fi
  grep -q 'Only Backmux agents' "$TMP/out"
  if "$BM" acp --serve --secret KEY=external -- true >"$TMP/out" 2>&1; then exit 1; fi
  grep -q 'Only Backmux agents' "$TMP/out"
  "$BM" run -- true
  "$BM" vault delete external
  python3 -B "$ROOT/tests/vault_agent.py" "$BM" "test_secret.sh"
  if "$BM" recall secret-recall-test >"$TMP/out" 2>&1; then exit 1; fi
  grep -q 'Only Backmux agents' "$TMP/out"
  if "$BM" start secret-create-test >"$TMP/out" 2>&1; then exit 1; fi
  grep -q 'Only Backmux agents' "$TMP/out"
  exit 0
fi
[ "${BACKMUX_VAULT_TEST_ROOT:-}" = "$HOME" ] || exit 2
TMP=$HOME
if [ "$(id -u)" -eq 0 ]; then RECORDS="$BACKMUX_TEST_SYSTEM_STATE_DIR"; else RECORDS="$XDG_STATE_HOME/backmux"; fi

fail() {
  echo "test_secret: FAIL: $*" >&2
  exit 1
}

python3 "$ROOT/tests/test_secret_tty.py" "$BM"

# 1. Help page renders cleanly.
"$BM" vault --help >/dev/null || fail "vault --help failed"

# 2. Reject secret value passed on argv.
if "$BM" vault create mykey supersecret 2>/dev/null; then
  fail "vault create accepted value on argv"
fi

# 3. Empty vault lists nothing.
out="$("$BM" vault list)"
[ -z "$out" ] || fail "expected empty ls, got: $out"

# 4. Set secrets via stdin (with and without trailing newline).
printf 'sk-live-12345\n' | "$BM" vault create zebra-key || fail "vault create zebra-key failed"
printf 'tok_abc=999&x=1' | "$BM" vault create alpha-token || fail "vault create alpha-token failed"

# 5. Vault file exists with mode 0600.
vault="$XDG_STATE_HOME/backmux/vault"
[ -f "$vault" ] || fail "vault file missing at $vault"
mode="$(stat -c '%a' "$vault" 2>/dev/null || stat -f '%Lp' "$vault")"
[ "$mode" = "600" ] || fail "expected vault mode 600, got $mode"

# 6. ls prints sorted names and never values.
ls_out="$("$BM" vault list)"
expected_ls="$(printf 'alpha-token\nzebra-key')"
[ "$ls_out" = "$expected_ls" ] || fail "unexpected ls output: $ls_out"
case "$ls_out" in
  *sk-live-12345*|*tok_abc*) fail "vault list leaked a value" ;;
esac

# 7. Neither command exposes a raw value.
for cmd in vault secret; do
  if "$BM" "$cmd" get zebra-key >"$TMP/result" 2>/dev/null; then
    fail "$cmd get should not exist"
  fi
  [ ! -s "$TMP/result" ] || fail "$cmd get printed a value"
done

# 8. Failed writes preserve the encrypted file. Only update can replace a key.
cp "$vault" "$TMP/before"
if printf 'duplicate' | "$BM" vault create zebra-key 2>/dev/null; then fail "duplicate create"; fi
if printf 'absent' | "$BM" vault update unknown 2>/dev/null; then fail "update absent"; fi
if printf '' | "$BM" vault update zebra-key 2>/dev/null; then fail "empty update"; fi
cmp "$vault" "$TMP/before"
printf 'updated-secret-value\n' | "$BM" vault update zebra-key || fail "vault update failed"
if cmp -s "$vault" "$TMP/before"; then fail "unchanged vault"; fi

# 9. Delete removes the name.
"$BM" vault delete zebra-key || fail "vault delete failed"
[ "$("$BM" vault list)" = "alpha-token" ] || fail "unexpected names after delete"
if "$BM" vault delete zebra-key >/dev/null 2>&1; then fail "deleted missing key"; fi

# 10. --secret ENV=NAME injects decrypted secret into child while record stores only reference,
# and foreground run output + raw <id>.log on disk are masked on write.
printf 'super-secret-launch-val-999' | "$BM" vault create demo || fail "vault create demo failed"
launch_file="$TMP/launch-secret.out"
launch_out="$("$BM" run --name secret-launch-test --secret MY_API_KEY=demo -- sh -c "printf '%s' \"\$MY_API_KEY\" > \"$launch_file\"; printf '%s' \"\$MY_API_KEY\"")"
[ "$(cat "$launch_file")" = "super-secret-launch-val-999" ] || fail "expected decrypted secret in child, got: $(cat "$launch_file")"
[ "$launch_out" = "[secret:demo]" ] || fail "expected masked run output '[secret:demo]', got: $launch_out"
rec_file="$(grep -rl 'secret-launch-test' "$RECORDS" 2>/dev/null | grep '\.json$' | grep -v '/public/' | head -n 1)"
[ -f "$rec_file" ] || fail "missing process record json"
grep -q 'MY_API_KEY=demo' "$rec_file" || fail "record missing secret reference MY_API_KEY=demo"
if grep -q 'super-secret-launch-val-999' "$rec_file"; then
  fail "record leaked raw secret value!"
fi
rec_log="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["log_path"])' "$rec_file")"
[ "$(cat "$rec_log")" = "[secret:demo]" ] || fail "raw .log not masked on write: $(cat "$rec_log")"

# 11. backmux logs and backmux screenshot mask active vault secrets as [secret:NAME].
logs_out="$("$BM" logs secret-launch-test)"
[ "$logs_out" = "[secret:demo]" ] || fail "expected masked logs '[secret:demo]', got: $logs_out"
case "$logs_out" in
  *super-secret-launch-val-999*) fail "backmux logs leaked raw secret!" ;;
esac

"$BM" detach --name secret-screenshot-test --secret MY_API_KEY=demo -- sh -c 'printf "TOKEN=%s\n" "$MY_API_KEY"; sleep 5' >/dev/null
"$BM" wait secret-screenshot-test --match 'TOKEN=' --timeout 5000 >/dev/null || true
peek_out="$("$BM" screenshot secret-screenshot-test)"
"$BM" kill secret-screenshot-test >/dev/null 2>&1 || true
case "$peek_out" in
  *"TOKEN=[secret:demo]"*) ;;
  *) fail "expected masked screenshot 'TOKEN=[secret:demo]', got: $peek_out" ;;
esac
case "$peek_out" in
  *super-secret-launch-val-999*) fail "backmux screenshot leaked raw secret!" ;;
esac

# 12. backmux recall preserves recipe.secrets and injects the decrypted secret again.
recall_file="$TMP/recalled.out"
"$BM" run --name secret-recall-test --secret MY_API_KEY=demo -- sh -c "printf '%s' \"\$MY_API_KEY\" > \"$recall_file\"" >/dev/null
[ "$(cat "$recall_file")" = "super-secret-launch-val-999" ] || fail "initial run did not receive secret"
rm -f "$recall_file"
"$BM" recall secret-recall-test >/dev/null || fail "recall secret-recall-test failed"
"$BM" wait secret-recall-test --exit --timeout 5000 >/dev/null || true
[ "$(cat "$recall_file")" = "super-secret-launch-val-999" ] || fail "recalled run did not receive secret"
recall_rec="$(grep -rl 'secret-recall-test' "$RECORDS" 2>/dev/null | grep '\.json$' | grep -v '/public/' | head -n 1)"
[ -f "$recall_rec" ] || fail "missing recalled process record"
grep -q 'MY_API_KEY=demo' "$recall_rec" || fail "recalled record lost MY_API_KEY=demo"
if grep -q 'super-secret-launch-val-999' "$recall_rec"; then
  fail "recalled record leaked raw secret value!"
fi

# 13. Narrow-pane soft-wrapped secret in backmux screenshot is masked as [secret:demo].
"$BM" detach --size 16 6 --name secret-wrap-test --secret MY_API_KEY=demo -- sh -c 'printf "%s\n" "$MY_API_KEY"; sleep 5' >/dev/null
"$BM" wait secret-wrap-test --idle 200 --timeout 5000 >/dev/null || true
wrap_out="$("$BM" screenshot secret-wrap-test)"
"$BM" kill secret-wrap-test >/dev/null 2>&1 || true
case "$wrap_out" in
  *"[secret:demo]"*) ;;
  *) fail "expected wrapped secret to mask as [secret:demo], got: $wrap_out" ;;
esac
case "$wrap_out" in
  *super-secret-la*|*launch-val-999*) fail "narrow-pane screenshot leaked wrapped secret!" ;;
esac

# 14. backmux create --secret ... + backmux start retains secret reference and injects decrypted value.
create_file="$TMP/created.out"
"$BM" create --name secret-create-test --secret MY_API_KEY=demo -- sh -c "printf '%s' \"\$MY_API_KEY\" > \"$create_file\"" >/dev/null || fail "create --secret failed"
create_rec="$(grep -rl 'secret-create-test' "$RECORDS" 2>/dev/null | grep '\.json$' | grep -v '/public/' | head -n 1)"
[ -f "$create_rec" ] || fail "missing created process record"
grep -q 'MY_API_KEY=demo' "$create_rec" || fail "created record missing MY_API_KEY=demo"
"$BM" start secret-create-test >/dev/null || fail "start secret-create-test failed"
"$BM" wait secret-create-test --exit --timeout 5000 >/dev/null || true
[ "$(cat "$create_file")" = "super-secret-launch-val-999" ] || fail "started created process did not receive secret"

# 15. Bare `backmux mcp` hides `vault` and refuses `vault` calls and `--secret` arguments.
python3 - "$BM" <<'PY' || fail "bare backmux mcp exposed secret or allowed --secret"
import json, subprocess, sys

calls = [
    {"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                                                 "clientInfo": {"name": "test_secret", "version": "1"}}},
    {"method": "notifications/initialized"},
    {"id": 2, "method": "tools/list"},
    {"id": 3, "method": "tools/call", "params": {"name": "vault", "arguments": {"argv": ["get", "demo"]}}},
    {"id": 4, "method": "tools/call", "params": {"name": "run", "arguments": {"argv": ["--secret", "K=demo", "--", "sh", "-c", "printf %s \"$K\""]}}},
    {"id": 5, "method": "tools/call", "params": {"name": "run", "arguments": {"argv": ["--secret=K=demo", "--", "sh", "-c", "printf %s \"$K\""]}}},
]
payload = "".join(json.dumps(dict(jsonrpc="2.0", **c)) + "\n" for c in calls)
proc = subprocess.run([sys.argv[1], "mcp"], input=payload.encode(), capture_output=True, timeout=30)
assert proc.returncode == 0, f"mcp exited {proc.returncode}: {proc.stderr.decode(errors='replace')}"
raw_out = proc.stdout.decode()
raw_err = proc.stderr.decode(errors="replace")
assert "super-secret-launch-val-999" not in raw_out, "secret value leaked to mcp stdout"
assert "super-secret-launch-val-999" not in raw_err, "secret value leaked to mcp stderr"
answers = {m["id"]: m for m in map(json.loads, raw_out.splitlines())}
assert answers[1]["result"]["serverInfo"]["name"] == "backmux"
names = [t["name"] for t in answers[2]["result"]["tools"]]
assert "secret" not in names and "vault" not in names, f"secret tool listed in tools/list: {names}"
assert answers[3]["error"]["code"] == -32602, f"secret tool call not refused: {answers[3]}"
assert answers[4]["error"]["code"] == -32602, f"--secret arg not refused: {answers[4]}"
assert answers[5]["error"]["code"] == -32602, f"--secret= arg not refused: {answers[5]}"
PY

# 16. F3: Write-time masking on <id>.log (single-write and chunk-split) for non-PTY run,
# detached non-PTY (-d), and PTY detach (<id>.log + <id>.screen).
f3_val='f3-top-secret-value-987654321'
printf '%s' "$f3_val" | "$BM" vault create f3key || fail "vault create f3key failed"

f3_run_fifo="$TMP/f3-run.fifo"
mkfifo "$f3_run_fifo"
python3 - "$BM" "$f3_run_fifo" <<'PY' || fail "f3-run-test failed"
import os, select, subprocess, sys, time
bm, fifo = sys.argv[1], sys.argv[2]
script = f"""
import os, sys
s = os.environ["F3"]
sys.stdout.write("single=" + s + "\\n")
half = len(s) // 2
sys.stdout.write("split=" + s[:half])
sys.stdout.flush()
with open({fifo!r}, "r") as f:
    f.read(1)
sys.stdout.write(s[half:] + "\\n")
sys.stdout.flush()
"""
p = subprocess.Popen([bm, "run", "--name", "f3-run-test", "--secret", "F3=f3key", "--", "python3", "-c", script],
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE)
buf = b""
deadline = time.time() + 5.0
while b"split=" not in buf:
    r, _, _ = select.select([p.stdout], [], [], max(0.0, deadline - time.time()))
    assert r, f"timed out waiting for split= marker: {buf!r}"
    chunk = os.read(p.stdout.fileno(), 4096)
    assert chunk, f"unexpected EOF: {buf!r}"
    buf += chunk
with open(fifo, "w") as f:
    f.write("1")
rest, err = p.communicate(timeout=5)
assert p.returncode == 0, f"f3-run-test exited {p.returncode}: {err.decode()}"
PY

f3_rec="$(grep -rl 'f3-run-test' "$RECORDS" 2>/dev/null | grep '\.json$' | grep -v '/public/' | head -n 1)"
[ -f "$f3_rec" ] || fail "missing f3-run-test record"
f3_log="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["log_path"])' "$f3_rec")"
f3_output="${f3_log%.log}.output"
[ -f "$f3_log" ] || fail "missing raw log $f3_log"
grep -q 'single=\[secret:f3key\]' "$f3_log" || fail "raw .log missing single=[secret:f3key]: $(cat "$f3_log")"
grep -q 'split=\[secret:f3key\]' "$f3_log" || fail "raw .log missing split=[secret:f3key]: $(cat "$f3_log")"
if grep -q "$f3_val" "$f3_log"; then
  fail "raw .log leaked plain secret value!"
fi
if [ -f "$f3_output" ] && grep -aq "$f3_val" "$f3_output"; then
  fail "raw .output leaked plain secret value!"
fi

# Detached non-PTY (-d --secret) must also mask raw <id>.log on disk.
"$BM" -d --quiet --name f3-det-test --secret F3=f3key -- sh -c 'printf "det=%s\n" "$F3"' >/dev/null
"$BM" wait f3-det-test --exit --timeout 5000 >/dev/null || true
f3_det_rec="$(grep -rl 'f3-det-test' "$RECORDS" 2>/dev/null | grep '\.json$' | grep -v '/public/' | head -n 1)"
[ -f "$f3_det_rec" ] || fail "missing f3-det-test record"
f3_det_log="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["log_path"])' "$f3_det_rec")"
[ -f "$f3_det_log" ] || fail "missing raw detached log $f3_det_log"
grep -q 'det=\[secret:f3key\]' "$f3_det_log" || fail "raw detached .log missing det=[secret:f3key]: $(cat "$f3_det_log")"
if grep -q "$f3_val" "$f3_det_log"; then
  fail "raw detached .log leaked plain secret value!"
fi

# PTY detach: both compressed <id>.log and HSNAP3 <id>.screen must be masked on disk.
f3_pty_fifo="$TMP/f3-pty.fifo"
mkfifo "$f3_pty_fifo"
"$BM" detach --name f3-pty-test --secret F3=f3key -- python3 -c "
import os, sys
s = os.environ['F3']
sys.stdout.write('pty=' + s + '\n')
half = len(s) // 2
sys.stdout.write('ptysplit=' + s[:half])
sys.stdout.flush()
with open('$f3_pty_fifo', 'r') as f:
    f.read(1)
sys.stdout.write(s[half:] + '\n')
sys.stdout.flush()
" >/dev/null
"$BM" wait f3-pty-test --match 'ptysplit=' --timeout 5000 >/dev/null || fail "wait f3-pty-test failed"
printf '1' > "$f3_pty_fifo"
"$BM" wait f3-pty-test --exit --timeout 5000 >/dev/null || true
f3_pty_rec="$(grep -rl 'f3-pty-test' "$RECORDS" 2>/dev/null | grep '\.json$' | grep -v '/public/' | head -n 1)"
[ -f "$f3_pty_rec" ] || fail "missing f3-pty-test record"
f3_pty_log="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["log_path"])' "$f3_pty_rec")"
f3_pty_screen="${f3_pty_log%.log}.screen"
[ -f "$f3_pty_log" ] || fail "missing raw pty log $f3_pty_log"
[ -f "$f3_pty_screen" ] || fail "missing raw pty screen $f3_pty_screen"
if grep -aq "$f3_val" "$f3_pty_log"; then
  fail "raw pty .log leaked plain secret value!"
fi
# Parse raw HSNAP3 .screen directly from disk and verify cells are masked in-place with '*'.
python3 - "$f3_pty_screen" "$f3_val" <<'PY' || fail "raw .screen leaked plain secret value or missed masking!"
import struct, sys
data = open(sys.argv[1], "rb").read()
val = sys.argv[2]
stars = "*" * len(val)
assert data[:8] == b"HSNAP3\x00\x00", "bad HSNAP3 magic"
rows, cols = struct.unpack_from("<HH", data, 8)
title_len = struct.unpack_from("<H", data, 39)[0]
title = data[41:41 + title_len].decode("utf-8", errors="replace")
assert val not in title, "plain secret found in .screen title"
pos = 41 + title_len
chars = []
for _ in range(rows * cols):
    ch = struct.unpack_from("<I", data, pos)[0]
    mcount = data[pos + 15]
    pos += 16 + 4 * mcount
    chars.append(chr(ch) if ch else " ")
text = "".join(chars)
assert val not in text, f"plain secret found in raw .screen cells: {text!r}"
assert f"pty={stars}" in text, f"missing pty={stars} in raw .screen: {text!r}"
assert f"ptysplit={stars}" in text, f"missing ptysplit={stars} in raw .screen: {text!r}"
PY

# Remove f3key from vault so read-time masking cannot hide an unmasked disk artifact.
"$BM" vault delete f3key || fail "vault delete f3key failed"
pty_logs_after_rm="$("$BM" logs f3-pty-test)"
case "$pty_logs_after_rm" in
  *"pty=[secret:f3key]"*"ptysplit=[secret:f3key]"*) ;;
  *) fail "compressed pty .log was not masked on write: $pty_logs_after_rm" ;;
esac
case "$pty_logs_after_rm" in
  *"$f3_val"*) fail "compressed pty .log leaked plain secret after vault rm!" ;;
esac
pty_peek_after_rm="$("$BM" screenshot f3-pty-test)"
stars="$(python3 -c 'import sys; print("*" * len(sys.argv[1]))' "$f3_val")"
case "$pty_peek_after_rm" in
  *"pty=$stars"*"ptysplit=$stars"*) ;;
  *) fail "pty .screen was not masked on write: $pty_peek_after_rm" ;;
esac
case "$pty_peek_after_rm" in
  *"$f3_val"*) fail "pty .screen leaked plain secret after vault rm!" ;;
esac

echo "test_secret: PASS (create, argv rejection, list, get rejection, update, delete, mode 0600, --secret launch/recall/create, logs/screenshot/wrap masking, write-time .log/.screen masking, mcp secret refusal)"
