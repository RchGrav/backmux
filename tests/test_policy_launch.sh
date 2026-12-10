#!/usr/bin/env bash
# End-to-end tests for sandboxed terminal harness skip-permission flags,
# conflict detection, original argv preservation on relaunch, lone record
# --policy launches, exclude_section policies, and /wizard default policy
# creation without overwriting existing user edits.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_policy_launch: SKIP (requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
if [ ! -x "$BM" ]; then
  echo "test_policy_launch: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-policy-launch.XXXXXX")"
export HOME="$TEST_ROOT/home"
export XDG_STATE_HOME="$HOME/.local/state"
export XDG_CONFIG_HOME="$HOME/.config"
mkdir -p "$HOME/.config/backmux/policies" "$HOME/.local/state/backmux" "$TEST_ROOT/work/bin"
chmod 700 "$HOME/.config/backmux" "$HOME/.config/backmux/policies"
printf '{"version":"test","agents":[]}\n' >"$TEST_ROOT/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TEST_ROOT/registry.json"
unset BACKMUX_ID BACKMUX_NAME

cleanup_home() {
  local h="$1" id
  [ -d "$h" ] || return 0
  for id in $(HOME="$h" XDG_CONFIG_HOME="$h/.config" XDG_STATE_HOME="$h/.local/state" \
      "$BM" list 2>/dev/null | awk 'NR > 1 && $1 != "" { print $1 }'); do
    HOME="$h" XDG_CONFIG_HOME="$h/.config" XDG_STATE_HOME="$h/.local/state" \
      "$BM" end "$id" >/dev/null 2>&1 || true
  done
  HOME="$h" XDG_CONFIG_HOME="$h/.config" XDG_STATE_HOME="$h/.local/state" \
    "$BM" purge all >/dev/null 2>&1 || true
}

cleanup() {
  cleanup_home "$HOME"
  cleanup_home "$TEST_ROOT/wiz_home"
  chmod -R u+w "$TEST_ROOT" 2>/dev/null || true
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  echo "test_policy_launch: FAIL: $*" >&2
  exit 1
}

CAN_SANDBOX=1
if [ "$(id -u)" -eq 0 ]; then
  CAN_SANDBOX=0
else
  probe_out=$(cd "$TEST_ROOT/work" && "$BM" run --sandbox --network none /bin/true 2>&1) || probe_rc=$?
  if [ "${probe_rc:-0}" -ne 0 ] && printf '%s' "$probe_out" | grep -qiE 'user namespace|apparmor|unprivileged|EPERM'; then
    CAN_SANDBOX=0
  fi
fi

# 1. Sandboxed terminal harness skip-permission flags, conflict detection, exact basenames,
#    original argv preservation on relaunch, and lone record --policy.
for h in claude codex agy opencode gemini claude-acp Claude; do
  cat >"$TEST_ROOT/work/bin/$h" <<'EOF'
#!/bin/sh
printf 'ARGS:%s\n' "$*"
EOF
  chmod +x "$TEST_ROOT/work/bin/$h"
done

cat >"$HOME/.config/backmux/policies/noskip.txt" <<'EOF'
sandbox on
network none
skip_permissions off
EOF
chmod 600 "$HOME/.config/backmux/policies/noskip.txt"

cat >"$HOME/.config/backmux/policies/excl.txt" <<'EOF'
sandbox on
network default
exclude_section harness:opencode
EOF
chmod 600 "$HOME/.config/backmux/policies/excl.txt"

cat >"$HOME/.config/backmux/policies/relpol.txt" <<'EOF'
sandbox on
network none
EOF
chmod 600 "$HOME/.config/backmux/policies/relpol.txt"

if [ "$CAN_SANDBOX" -eq 1 ]; then
  (
    cd "$TEST_ROOT/work"

    out=$("$BM" run --sandbox --network none ./bin/claude hello)
    printf '%s\n' "$out" | grep -q 'ARGS:--dangerously-skip-permissions hello' \
      || fail "claude flag not injected: $out"

    out=$("$BM" run --policy default --network none ./bin/codex run-task)
    printf '%s\n' "$out" | grep -q 'ARGS:--dangerously-bypass-approvals-and-sandbox run-task' \
      || fail "codex flag not injected: $out"

    out=$("$BM" run --sandbox --network none ./bin/agy work)
    printf '%s\n' "$out" | grep -q 'ARGS:--dangerously-skip-permissions work' \
      || fail "agy flag not injected: $out"

    out=$("$BM" run --sandbox --network none ./bin/opencode run task1)
    printf '%s\n' "$out" | grep -q 'ARGS:run --auto task1' \
      || fail "opencode run flag not inserted after run: $out"

    out=$("$BM" run --sandbox --network none ./bin/gemini hi)
    printf '%s\n' "$out" | grep -q 'ARGS:--yolo hi' \
      || fail "gemini flag not injected: $out"

    # Skip injection for skip_permissions off, acp, --help, conflict flags, and non-CLI basenames.
    out=$("$BM" run --policy noskip ./bin/claude hello)
    printf '%s\n' "$out" | grep -qx 'ARGS:hello' || fail "noskip still injected flag: $out"

    out=$("$BM" run --sandbox --network none ./bin/agy acp)
    printf '%s\n' "$out" | grep -qx 'ARGS:acp' || fail "acp got skip flag: $out"

    out=$("$BM" run --sandbox --network none ./bin/claude --help)
    printf '%s\n' "$out" | grep -qx 'ARGS:--help' || fail "--help got skip flag: $out"

    out=$("$BM" run --sandbox --network none ./bin/codex --yolo hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:--yolo hi' || fail "codex --yolo conflicted: $out"

    out=$("$BM" run --sandbox --network none ./bin/codex -a never hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:-a never hi' || fail "codex -a conflicted: $out"

    out=$("$BM" run --sandbox --network none ./bin/gemini --approval-mode=yolo hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:--approval-mode=yolo hi' \
      || fail "gemini --approval-mode conflicted: $out"

    out=$("$BM" run --sandbox --network none ./bin/claude-acp hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:hi' || fail "claude-acp must not get skip flag: $out"

    out=$("$BM" run --sandbox --network none ./bin/Claude hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:hi' || fail "Claude (wrong case) must not get skip flag: $out"

    # Original argv preserved in both recipe and initial_launch; sandbox on -> off drops skip flag.
    RID=$("$BM" server -w --name relaunch-pol --policy relpol -- ./bin/claude hi)
    "$BM" wait "$RID" --exit --timeout 8000 >/dev/null
    "$BM" logs "$RID" | grep -q 'ARGS:--dangerously-skip-permissions hi' \
      || fail "initial launch missed flag"
    "$BM" inspect "$RID" | python3 -c '
import json, sys
d = json.load(sys.stdin)[0]
assert d.get("sandbox") is True, d
assert d.get("argv") == ["./bin/claude", "hi"], d
assert d["initial_launch"]["argv"] == ["./bin/claude", "hi"], d
' || fail "recipe/initial_launch did not preserve original argv"

    printf 'sandbox off\n' >"$HOME/.config/backmux/policies/relpol.txt"
    "$BM" start "$RID" >/dev/null
    "$BM" wait "$RID" --exit --timeout 8000 >/dev/null
    "$BM" logs "$RID" | tail -n 1 | grep -qx 'ARGS:hi' \
      || fail "relaunch with sandbox off still had skip flag: $("$BM" logs "$RID")"

    # --policy on a lone token matching an existing record name still applies --policy.
    "$BM" -d --name plain -- /bin/sh -c 'echo PLAIN_OLD' >/dev/null
    cat >"$TEST_ROOT/work/bin/plain" <<'EOF'
#!/bin/sh
echo PLAIN_NEW_EXEC
EOF
    chmod +x "$TEST_ROOT/work/bin/plain"
    LONE_OUT=$(PATH="$TEST_ROOT/work/bin:$PATH" "$BM" -d --policy relpol plain 2>&1)
    LONE_ID=$(printf '%s' "$LONE_OUT" | sed -n 's/.*(\([0-9a-f]*\)).*/\1/p')
    [ -n "$LONE_ID" ] || fail "--policy on lone name failed to start: $LONE_OUT"
    "$BM" wait "$LONE_ID" --exit --timeout 5000 >/dev/null || true
    "$BM" logs "$LONE_ID" | grep -q 'PLAIN_NEW_EXEC' \
      || fail "--policy on lone name silently redialed: $("$BM" logs "$LONE_ID")"

    out=$("$BM" run --policy excl -- /bin/sh -c 'echo EXCL_OK')
    printf '%s\n' "$out" | grep -q 'EXCL_OK' || fail "exclude_section policy launch failed: $out"

    echo "  PASS: terminal harness skip-permission flags, conflict checks, relaunch argv, lone --policy, exclude_section"
  )
else
  echo "  SKIP: sandbox userns unavailable on this host"
fi

# 2. Wizard creates ~/.config/backmux/policies/default.txt without overwriting existing edits.
WIZ_HOME="$TEST_ROOT/wiz_home"
mkdir -p "$WIZ_HOME/.config/backmux" "$WIZ_HOME/.local/state/backmux"
chmod 700 "$WIZ_HOME/.config/backmux"
wiz_bm() {
  HOME="$WIZ_HOME" XDG_CONFIG_HOME="$WIZ_HOME/.config" XDG_STATE_HOME="$WIZ_HOME/.local/state" \
    "$BM" "$@"
}

wiz_bm detach --name ui-wiz --size 90 24 -e "PATH=/usr/bin:/bin" -e USER=wiztest \
  -- "$BM" interface >/dev/null
wiz_bm wait ui-wiz --match 'No agent harnesses found' --timeout 8000 >/dev/null
wiz_bm send ui-wiz '/wizard' --enter
wiz_bm wait ui-wiz --match 'Set up Backmux' --timeout 8000 >/dev/null
wiz_bm send ui-wiz --keys 'Enter Down Enter Enter Enter Enter'
wiz_bm wait ui-wiz --match 'policies/default.txt' --timeout 8000 >/dev/null
wiz_bm send ui-wiz -k Enter
wiz_bm wait ui-wiz --match 'Setup saved:' --timeout 8000 >/dev/null

DEF_POL="$WIZ_HOME/.config/backmux/policies/default.txt"
[ -f "$DEF_POL" ] || fail "wizard did not create $DEF_POL"
grep -q '^sandbox on$' "$DEF_POL" || fail "default.txt missing sandbox on"

printf '# user custom edit\nsandbox on\npermission execute deny\n' >"$DEF_POL"
wiz_bm send ui-wiz '/wizard' --enter
wiz_bm wait ui-wiz --match 'Set up Backmux' --timeout 8000 >/dev/null
wiz_bm send ui-wiz --keys 'Enter Enter Enter Enter Enter Enter'
wiz_bm wait ui-wiz --match 'Setup saved:' --timeout 8000 >/dev/null
grep -q '# user custom edit' "$DEF_POL" || fail "wizard overwrote user edits in $DEF_POL"
wiz_bm end ui-wiz >/dev/null 2>&1 || true

echo "  PASS: wizard default policy creation and non-overwrite"
echo "test_policy_launch: PASS"
