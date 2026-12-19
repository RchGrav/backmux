#!/usr/bin/env bash
# Extended E2E policy tests: invalid policy syntax refusal, /permissions
# per-agent scoping, MCP delegation policy enforcement, and extended
# skip-flag conflict detection.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_policy_extra: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
[ -x "$BM" ] || { echo "test_policy_extra: $BM not found" >&2; exit 1; }
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-polextra.XXXXXX")"
export TMPDIR="$TEST_ROOT/tmp"
export HOME="$TEST_ROOT/home"
export XDG_STATE_HOME="$HOME/.local/state"
export XDG_CONFIG_HOME="$HOME/.config"
POL="$HOME/.config/backmux/policies"
STORE="$XDG_STATE_HOME/backmux"
WORK="$TEST_ROOT/work"
mkdir -p "$TMPDIR" "$POL" "$STORE" "$WORK" "$WORK/bin"
chmod 700 "$HOME/.config/backmux" "$POL"
printf '{"version":"test","agents":[]}\n' >"$TEST_ROOT/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TEST_ROOT/registry.json"
unset BACKMUX_ID BACKMUX_NAME

cp "$ROOT/tests/fake_acp_agent.py" "$WORK/fake_acp_agent.py"
FAKE="$WORK/fake_acp_agent.py"

end_all() {
  local id
  for id in $("$BM" list 2>/dev/null | awk 'NR > 1 && $1 != "" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
  done
  "$BM" purge all >/dev/null 2>&1 || true
}
cleanup() {
  end_all
  chmod -R u+w "$TEST_ROOT" 2>/dev/null || true
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() { echo "test_policy_extra: FAIL: $*" >&2; exit 1; }
policy() { printf '%b' "$2" >"$POL/$1.txt"; chmod 600 "$POL/$1.txt"; }

# 1. Invalid policy keys (including removed sandbox/network keys) refuse launch cleanly.
policy badsb 'sandbox on\n'
policy badnet 'network default\n'
policy badperm 'permission edit maybe\n'

for p in badsb badnet badperm; do
  if (cd "$WORK" && "$BM" acp --serve --policy "$p" --cwd "$WORK" -- python3 "$FAKE" >/dev/null 2>"$TEST_ROOT/$p.err"); then
    fail "acp --serve --policy $p should have refused launch"
  fi
done
grep -qi 'unknown policy key' "$TEST_ROOT/badsb.err" || fail "badsb error unclear: $(cat "$TEST_ROOT/badsb.err")"
grep -qi 'unknown policy key' "$TEST_ROOT/badnet.err" || fail "badnet error unclear: $(cat "$TEST_ROOT/badnet.err")"
grep -qi 'invalid permission decision' "$TEST_ROOT/badperm.err" || fail "badperm error unclear: $(cat "$TEST_ROOT/badperm.err")"
echo "  PASS: invalid policy keys fail closed on launch"

# 2. /permissions allow-all applies only to the attached agent (never carries over).
"$BM" config set wizard skipped >/dev/null
"$BM" config set chat-name tester >/dev/null
(cd "$WORK" && "$BM" detach --name ui-scope --size 120 24 -- "$BM" interface >/dev/null)
"$BM" wait ui-scope --match 'idle · no agent' --timeout 10000 >/dev/null || fail "ui-scope did not start"
"$BM" send ui-scope "/agent --policy ask fakea -- python3 $FAKE" --enter
"$BM" wait ui-scope --regex 'idle · controller.*fakea' --timeout 10000 >/dev/null || fail "fakea did not attach"
"$BM" send ui-scope '/permissions allow-all' --enter
"$BM" wait ui-scope --regex 'skipping permissions.*fakea' --timeout 10000 >/dev/null || fail "allow-all not shown for fakea"
"$BM" send ui-scope "/agent --policy ask fakeb -- python3 $FAKE --answers $TEST_ROOT/t2b.jsonl" --enter
"$BM" wait ui-scope --regex 'idle · controller.*fakeb' --timeout 10000 >/dev/null || fail "fakeb did not attach"
"$BM" send ui-scope 'tools' --enter
"$BM" wait ui-scope --regex 'Permission request|Removed\.' --timeout 10000 >/dev/null || fail "fakeb did not prompt"
if "$BM" screenshot ui-scope | grep -q 'Removed\.' || grep -qs '"allow-once"' "$TEST_ROOT/t2b.jsonl"; then
  fail "/permissions allow-all leaked from fakea to fakeb"
fi
end_all
echo "  PASS: /permissions allow-all applies only to the running agent"

# 3. Extended skip-flag conflict detection (claude --permission-mode, codex -aVAL, gemini -y).
for h in claude codex gemini; do
  printf '#!/bin/sh\nprintf "ARGS:%%s\\n" "$*"\n' >"$WORK/bin/$h"
  chmod +x "$WORK/bin/$h"
done
(
  cd "$WORK"
  out=$("$BM" run --policy default ./bin/claude --permission-mode=plan hi)
  printf '%s\n' "$out" | grep -qx 'ARGS:--permission-mode=plan hi' || fail "claude --permission-mode conflicted: $out"
  out=$("$BM" run --policy default ./bin/codex -anever hi)
  printf '%s\n' "$out" | grep -qx 'ARGS:-anever hi' || fail "codex -anever conflicted: $out"
  out=$("$BM" run --policy default ./bin/gemini -y hi)
  printf '%s\n' "$out" | grep -qx 'ARGS:-y hi' || fail "gemini -y conflicted: $out"
)
echo "  PASS: extended skip-flag conflict detection"

# 4. BACKMUX_MASK_ENV=1 masks environment values in inspect output while host CLI stays unmasked.
(cd "$WORK" && "$BM" detach --name env-peer -e TEST_TOKEN=super-secret-value-999 -- /bin/sleep 30 >/dev/null)
"$BM" inspect env-peer | grep -q 'TEST_TOKEN=super-secret-value-999' || fail "host CLI inspect unexpectedly masked TEST_TOKEN"
BACKMUX_MASK_ENV=1 "$BM" inspect env-peer | grep -q 'TEST_TOKEN=\[masked\]' || fail "BACKMUX_MASK_ENV=1 did not mask TEST_TOKEN"
if BACKMUX_MASK_ENV=1 "$BM" inspect env-peer | grep -q 'super-secret-value-999'; then
  fail "BACKMUX_MASK_ENV=1 leaked TEST_TOKEN value"
fi
end_all
echo "  PASS: BACKMUX_MASK_ENV=1 masks environment values in inspect"

echo "test_policy_extra: PASS"
