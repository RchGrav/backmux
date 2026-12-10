#!/usr/bin/env bash
# Exercise `backmux secret` CLI (set via stdin, ls, get, rm, argv rejection).
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_secret: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-secret-test.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
# As root, launches record their processes in the system store, kept here in
# TMP; its public/ entries hold no recipe, so the checks below skip them.
export BACKMUX_TEST_SYSTEM_STATE_DIR="$TMP/system"
if [ "$(id -u)" -eq 0 ]; then RECORDS="$BACKMUX_TEST_SYSTEM_STATE_DIR"; else RECORDS="$XDG_STATE_HOME/backmux"; fi

fail() {
  echo "test_secret: FAIL: $*" >&2
  exit 1
}

# 1. Help page renders cleanly.
"$BM" secret --help >/dev/null || fail "secret --help failed"

# 2. Reject secret value passed on argv.
if "$BM" secret set mykey supersecret 2>/dev/null; then
  fail "secret set accepted value on argv"
fi

# 3. Empty vault lists nothing.
out="$("$BM" secret ls)"
[ -z "$out" ] || fail "expected empty ls, got: $out"

# 4. Set secrets via stdin (with and without trailing newline).
printf 'sk-live-12345\n' | "$BM" secret set zebra-key || fail "secret set zebra-key failed"
printf 'tok_abc=999&x=1' | "$BM" secret set alpha-token || fail "secret set alpha-token failed"

# 5. Vault file exists with mode 0600.
vault="$XDG_STATE_HOME/backmux/vault"
[ -f "$vault" ] || fail "vault file missing at $vault"
mode="$(stat -c '%a' "$vault" 2>/dev/null || stat -f '%Lp' "$vault")"
[ "$mode" = "600" ] || fail "expected vault mode 600, got $mode"

# 6. ls prints sorted names and never values.
ls_out="$("$BM" secret ls)"
expected_ls="$(printf 'alpha-token\nzebra-key')"
[ "$ls_out" = "$expected_ls" ] || fail "unexpected ls output: $ls_out"
case "$ls_out" in
  *sk-live-12345*|*tok_abc*) fail "secret ls leaked a value" ;;
esac

# 7. get prints exact raw value with no trailing newline.
val1="$("$BM" secret get zebra-key)"
[ "$val1" = "sk-live-12345" ] || fail "unexpected zebra-key value: $val1"
raw_len="$("$BM" secret get alpha-token | wc -c | tr -d ' ')"
[ "$raw_len" = "15" ] || fail "expected 15 raw bytes for alpha-token, got $raw_len"
val2="$("$BM" secret get alpha-token)"
[ "$val2" = "tok_abc=999&x=1" ] || fail "unexpected alpha-token value: $val2"

# 8. Updating an existing secret replaces its value.
printf 'updated-secret-value\n' | "$BM" secret set zebra-key || fail "secret update failed"
val1_new="$("$BM" secret get zebra-key)"
[ "$val1_new" = "updated-secret-value" ] || fail "unexpected updated value: $val1_new"

# 9. rm deletes a secret; subsequent get/rm fail.
"$BM" secret rm zebra-key || fail "secret rm zebra-key failed"
ls_after="$("$BM" secret ls)"
[ "$ls_after" = "alpha-token" ] || fail "unexpected ls after rm: $ls_after"
if "$BM" secret get zebra-key >/dev/null 2>&1; then
  fail "secret get succeeded after rm"
fi
if "$BM" secret rm zebra-key >/dev/null 2>&1; then
  fail "secret rm succeeded on missing key"
fi

# 10. --secret ENV=NAME injects decrypted secret into child while record stores only reference.
printf 'super-secret-launch-val-999' | "$BM" secret set demo || fail "secret set demo failed"
launch_out="$("$BM" run --name secret-launch-test --secret MY_API_KEY=demo -- sh -c 'printf "%s" "$MY_API_KEY"')"
[ "$launch_out" = "super-secret-launch-val-999" ] || fail "expected decrypted secret in child, got: $launch_out"
rec_file="$(grep -rl 'secret-launch-test' "$RECORDS" 2>/dev/null | grep '\.json$' | grep -v '/public/' | head -n 1)"
[ -f "$rec_file" ] || fail "missing process record json"
grep -q 'MY_API_KEY=demo' "$rec_file" || fail "record missing secret reference MY_API_KEY=demo"
if grep -q 'super-secret-launch-val-999' "$rec_file"; then
  fail "record leaked raw secret value!"
fi

# 11. backmux logs and backmux peek mask active vault secrets as [secret:NAME].
logs_out="$("$BM" logs secret-launch-test)"
[ "$logs_out" = "[secret:demo]" ] || fail "expected masked logs '[secret:demo]', got: $logs_out"
case "$logs_out" in
  *super-secret-launch-val-999*) fail "backmux logs leaked raw secret!" ;;
esac

"$BM" detach --name secret-peek-test --secret MY_API_KEY=demo -- sh -c 'printf "TOKEN=%s\n" "$MY_API_KEY"; sleep 5' >/dev/null
"$BM" wait secret-peek-test --match 'TOKEN=' --timeout 5000 >/dev/null || true
peek_out="$("$BM" peek secret-peek-test)"
"$BM" kill secret-peek-test >/dev/null 2>&1 || true
case "$peek_out" in
  *"TOKEN=[secret:demo]"*) ;;
  *) fail "expected masked peek 'TOKEN=[secret:demo]', got: $peek_out" ;;
esac
case "$peek_out" in
  *super-secret-launch-val-999*) fail "backmux peek leaked raw secret!" ;;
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

# 13. Narrow-pane soft-wrapped secret in backmux peek is masked as [secret:demo].
"$BM" detach --size 16 6 --name secret-wrap-test --secret MY_API_KEY=demo -- sh -c 'printf "%s\n" "$MY_API_KEY"; sleep 5' >/dev/null
"$BM" wait secret-wrap-test --idle 200 --timeout 5000 >/dev/null || true
wrap_out="$("$BM" peek secret-wrap-test)"
"$BM" kill secret-wrap-test >/dev/null 2>&1 || true
case "$wrap_out" in
  *"[secret:demo]"*) ;;
  *) fail "expected wrapped secret to mask as [secret:demo], got: $wrap_out" ;;
esac
case "$wrap_out" in
  *super-secret-la*|*launch-val-999*) fail "narrow-pane peek leaked wrapped secret!" ;;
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

# 15. Bare `backmux mcp` hides `secret` and refuses `secret` calls and `--secret` arguments.
python3 - "$BM" <<'PY' || fail "bare backmux mcp exposed secret or allowed --secret"
import json, subprocess, sys

calls = [
    {"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                                                 "clientInfo": {"name": "test_secret", "version": "1"}}},
    {"method": "notifications/initialized"},
    {"id": 2, "method": "tools/list"},
    {"id": 3, "method": "tools/call", "params": {"name": "secret", "arguments": {"argv": ["get", "demo"]}}},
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
assert "secret" not in names, f"secret tool listed in tools/list: {names}"
assert answers[3]["error"]["code"] == -32602, f"secret tool call not refused: {answers[3]}"
assert answers[4]["error"]["code"] == -32602, f"--secret arg not refused: {answers[4]}"
assert answers[5]["error"]["code"] == -32602, f"--secret= arg not refused: {answers[5]}"
PY

echo "test_secret: PASS (set/stdin, argv rejection, ls, get, update, rm, mode 0600, --secret launch/recall/create, logs/peek/wrap masking, mcp secret refusal)"
