#!/usr/bin/env bash
# End-to-end tests for ACP permission policies, sandboxed ACP broker launches,
# safe fallback to Ask, live /permissions switching, --dangerously-skip-permissions
# (and revert on controller detach), terminal harness skip-permission flags,
# relaunch original argv preservation, CLI/validation checks, wizard default
# policy creation, and /model, /mode, /options in backmux interface.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_policy: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
if [ ! -x "$BM" ]; then
  echo "test_policy: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-policy-test.XXXXXX")"
export HOME="$TEST_ROOT/home"
export XDG_STATE_HOME="$HOME/.local/state"
export XDG_CONFIG_HOME="$HOME/.config"
mkdir -p "$HOME/.config/backmux/policies" "$HOME/.local/state/backmux" "$TEST_ROOT/work"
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
  echo "test_policy: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout 10000 >/dev/null || fail "$1 never showed '$2': $("$BM" peek "$1")"
}

stop_brokers() {
  local id
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
  done
}

# Check whether userns sandboxing works on this host (not root, userns allowed).
CAN_SANDBOX=1
if [ "$(id -u)" -eq 0 ]; then
  CAN_SANDBOX=0
else
  probe_out=$(cd "$TEST_ROOT/work" && "$BM" run --sandbox --network none /bin/true 2>&1) || probe_rc=$?
  if [ "${probe_rc:-0}" -ne 0 ] && printf '%s' "$probe_out" | grep -qiE 'user namespace|apparmor|unprivileged|EPERM'; then
    CAN_SANDBOX=0
  fi
fi

# 1. Validation & CLI checks: empty/missing/writable policies, --host refusal, 64-char name.
if "$BM" acp --serve --policy nosuch -- /bin/true 2>"$TEST_ROOT/bad.err"; then
  fail "acp --serve --policy nosuch should fail immediately"
fi
grep -qi 'not found' "$TEST_ROOT/bad.err" || fail "missing policy error unclear: $(cat "$TEST_ROOT/bad.err")"

if "$BM" acp --serve --policy '' -- /bin/true 2>/dev/null; then
  fail "acp --serve --policy '' should fail"
fi
if "$BM" run --policy '' /bin/true 2>/dev/null; then
  fail "run --policy '' should fail"
fi
if "$BM" call --policy default --host remote1 -- /bin/true 2>"$TEST_ROOT/host.err"; then
  fail "call --policy default --host should be refused"
fi
grep -qi 'cannot be combined with --host' "$TEST_ROOT/host.err" || fail "bad --host error: $(cat "$TEST_ROOT/host.err")"
if "$BM" acp --serve --policy default --host remote1 -- /bin/true 2>"$TEST_ROOT/host2.err"; then
  fail "acp --serve --policy default --host should be refused"
fi
grep -qi 'cannot be combined with --host' "$TEST_ROOT/host2.err" || fail "bad acp --host error: $(cat "$TEST_ROOT/host2.err")"

cat >"$HOME/.config/backmux/policies/badperm.txt" <<'EOF'
sandbox off
EOF
chmod 620 "$HOME/.config/backmux/policies/badperm.txt"
if "$BM" run --policy badperm /bin/true 2>"$TEST_ROOT/perm.err"; then
  fail "group-writable policy file should be refused"
fi
grep -qi 'group- or world-writable' "$TEST_ROOT/perm.err" || fail "bad perm error: $(cat "$TEST_ROOT/perm.err")"
rm -f "$HOME/.config/backmux/policies/badperm.txt"

LONG64="p$(printf 'a%.0s' $(seq 1 63))"
printf 'sandbox off\n' >"$HOME/.config/backmux/policies/${LONG64}.txt"
chmod 600 "$HOME/.config/backmux/policies/${LONG64}.txt"
"$BM" detach --name long64 --policy "$LONG64" -- /bin/sh -c 'echo L64_OK' >/dev/null
"$BM" inspect long64 | grep -q "\"policy\": \"${LONG64}\"" || fail "64-char policy name truncated"
"$BM" end long64 >/dev/null 2>&1 || true
rm -f "$HOME/.config/backmux/policies/${LONG64}.txt"
echo "  PASS: CLI validation, --host refusal, writable-mode refusal, and 64-char policy name"

# 2. Broker --policy (unsandboxed: allow->ask, deny->deny; sandboxed: allow->allow) + event log.
cat >"$HOME/.config/backmux/policies/strict.txt" <<'EOF'
sandbox off
permission execute deny
permission read allow
permission edit ask
permission other deny
EOF
chmod 600 "$HOME/.config/backmux/policies/strict.txt"

cat >"$TEST_ROOT/work/policy_agent.py" <<'EOF'
#!/usr/bin/env python3
import json, os, sys

def send(m):
    sys.stdout.write(json.dumps(m) + "\n")
    sys.stdout.flush()

pending_prompt = None
answers = {}
for line in sys.stdin:
    msg = json.loads(line)
    method, rid = msg.get("method"), msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": False}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "pol-sess"}})
    elif method == "session/prompt":
        pending_prompt = rid
        opts = [
            {"optionId": "allow-1", "name": "Allow", "kind": "allow_once"},
            {"optionId": "reject-1", "name": "Reject", "kind": "reject_once"},
        ]
        send({"jsonrpc": "2.0", "id": 501, "method": "session/request_permission",
              "params": {"sessionId": "pol-sess", "toolCall": {"toolCallId": "c1", "title": "Read a", "kind": "read"}, "options": opts}})
        send({"jsonrpc": "2.0", "id": 502, "method": "session/request_permission",
              "params": {"sessionId": "pol-sess", "toolCall": {"toolCallId": "c2", "title": "Run rm", "kind": "execute"}, "options": opts}})
        send({"jsonrpc": "2.0", "id": 503, "method": "session/request_permission",
              "params": {"sessionId": "pol-sess", "toolCall": {"toolCallId": "c3", "title": "Weird op", "kind": "unrecognized"}, "options": opts}})
        send({"jsonrpc": "2.0", "id": 504, "method": "session/request_permission",
              "params": {"sessionId": "pol-sess", "toolCall": {"toolCallId": "c4", "title": "Edit f", "kind": "edit"}, "options": opts}})
    elif method is None and rid in (501, 502, 503, 504):
        answers[rid] = (msg.get("result") or {}).get("outcome")
        if len(answers) == 4 and pending_prompt is not None:
            send({"jsonrpc": "2.0", "id": pending_prompt, "result": {"stopReason": "end_turn"}})
            pending_prompt = None
EOF
chmod +x "$TEST_ROOT/work/policy_agent.py"

# 2a. Unsandboxed broker with strict policy: `read` (allow) MUST downgrade to ask; execute/other still deny!
BID=$("$BM" acp --serve --policy strict --no-sandbox --cwd "$TEST_ROOT/work" -- python3 "$TEST_ROOT/work/policy_agent.py")
[ -n "$BID" ] || fail "acp --serve --policy strict printed no ID"
LOG1="$XDG_STATE_HOME/backmux/logs/${BID}.acp.1"

python3 - "$BM" "$BID" <<'PY'
import json, subprocess, sys
bm, bid = sys.argv[1], sys.argv[2]
p = subprocess.Popen([bm, "acp", "--attach", bid], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def rpc(m):
    p.stdin.write(json.dumps(m) + "\n")
    p.stdin.flush()
rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1, "clientCapabilities": {}}})
init_resp = json.loads(p.stdout.readline())
assert init_resp["result"]["_meta"]["backmux"]["policyMode"] == "named", init_resp
assert init_resp["result"]["_meta"]["backmux"]["policyName"] == "strict", init_resp
assert init_resp["result"]["_meta"]["backmux"]["sandboxed"] is False, init_resp
sid = init_resp["result"]["_meta"]["backmux"]["sessionId"]
rpc({"jsonrpc": "2.0", "id": 2, "method": "session/load", "params": {"sessionId": sid, "cwd": "/tmp", "mcpServers": []}})
while True:
    m = json.loads(p.stdout.readline())
    if m.get("id") == 2:
        break
rpc({"jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": {"sessionId": sid, "prompt": [{"type": "text", "text": "go"}]}})
asked_kinds = []
while True:
    m = json.loads(p.stdout.readline())
    if m.get("method") == "session/request_permission":
        asked_kinds.append(m["params"]["toolCall"]["kind"])
        rpc({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "allow-1"}}})
    elif m.get("id") == 3:
        break
assert asked_kinds == ["read", "edit"], f"unsandboxed allow must ask; got {asked_kinds}"
p.stdin.close()
p.wait(timeout=5)
PY

python3 - "$LOG1" <<'PY'
import json, sys
recs = [json.loads(l)["msg"] for l in open(sys.argv[1])]
pol = [m for m in recs if m.get("type") == "permission_answered" and m.get("decidedBy") == "policy"]
assert len(pol) == 2, f"expected 2 policy denials (execute, other), got {pol}"
cli = [m for m in recs if m.get("type") == "permission_answered" and m.get("decidedBy") == "client"]
assert len(cli) == 2, f"expected 2 client answers (read, edit), got {cli}"
PY
stop_brokers

# 2b. Sandboxed broker with strict policy: `read` IS auto-allowed, `execute`/`other` denied, only `edit` asks!
if [ "$CAN_SANDBOX" -eq 1 ]; then
  SB_BID=$("$BM" acp --serve --policy strict --sandbox --cwd "$TEST_ROOT/work" -- python3 "$TEST_ROOT/work/policy_agent.py")
  SB_LOG="$XDG_STATE_HOME/backmux/logs/${SB_BID}.acp.1"
  python3 - "$BM" "$SB_BID" <<'PY'
import json, subprocess, sys
bm, bid = sys.argv[1], sys.argv[2]
p = subprocess.Popen([bm, "acp", "--attach", bid], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def rpc(m):
    p.stdin.write(json.dumps(m) + "\n")
    p.stdin.flush()
rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1, "clientCapabilities": {}}})
init_resp = json.loads(p.stdout.readline())
assert init_resp["result"]["_meta"]["backmux"]["sandboxed"] is True, init_resp
sid = init_resp["result"]["_meta"]["backmux"]["sessionId"]
rpc({"jsonrpc": "2.0", "id": 2, "method": "session/load", "params": {"sessionId": sid, "cwd": "/tmp", "mcpServers": []}})
while True:
    if json.loads(p.stdout.readline()).get("id") == 2:
        break
rpc({"jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": {"sessionId": sid, "prompt": [{"type": "text", "text": "go"}]}})
asked = []
while True:
    m = json.loads(p.stdout.readline())
    if m.get("method") == "session/request_permission":
        asked.append(m["params"]["toolCall"]["kind"])
        rpc({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "allow-1"}}})
    elif m.get("id") == 3:
        break
assert asked == ["edit"], f"expected only edit ask in sandbox, got {asked}"
p.stdin.close()
p.wait(timeout=5)
PY
  python3 - "$SB_LOG" <<'PY'
import json, sys
recs = [json.loads(l)["msg"] for l in open(sys.argv[1])]
pol = [m for m in recs if m.get("type") == "permission_answered" and m.get("decidedBy") == "policy"]
assert len(pol) == 3, f"expected 3 policy answers in sandbox, got {pol}"
by_kind = {m["toolKind"]: m for m in pol}
assert by_kind["read"]["decision"] == "allow" and by_kind["read"]["outcome"]["optionId"] == "allow-1"
assert by_kind["execute"]["decision"] == "deny" and by_kind["execute"]["outcome"]["optionId"] == "reject-1"
assert by_kind["other"]["decision"] == "deny" and by_kind["other"]["outcome"]["optionId"] == "reject-1"
PY
  stop_brokers
fi
echo "  PASS: broker --policy evaluation (unsandboxed downgrade + sandboxed allow)"

# 3. Interface: --dangerously-skip-permissions + allow_all revert on controller detach +
#    default-sandboxed /agent + forced sandbox fallback to Ask + /permissions + /model, /mode, /options.
"$BM" config set wizard skipped >/dev/null
"$BM" config set chat-name tester >/dev/null

ANS_SKIP="$TEST_ROOT/answers_skip.jsonl"
"$BM" detach --name ui-skip --size 100 24 -- "$BM" interface --dangerously-skip-permissions >/dev/null
expect ui-skip 'skipping permissions'
"$BM" send ui-skip "/agent --no-sandbox fake -- python3 $FAKE --answers $ANS_SKIP" --enter
expect ui-skip 'idle · controller · skipping permissions'
"$BM" send ui-skip 'tools' --enter
expect ui-skip 'Removed.'
grep -q '"optionId": "allow-once"' "$ANS_SKIP" || fail "skip-permissions did not allow tool call"
"$BM" peek ui-skip | grep -q 'Permission request' && fail "permission box appeared under --dangerously-skip-permissions"
SKIP_BID=$("$BM" list | awk '$3 == "Service" { print $1; exit }')
[ -n "$SKIP_BID" ] || fail "could not find broker ID for ui-skip"
# Detach controller -> broker must revert allow_all back to launch policy (`ask`)!
"$BM" end ui-skip >/dev/null 2>&1 || true
"$BM" wait ui-skip --exit --timeout 5000 >/dev/null 2>&1 || true
python3 - "$BM" "$SKIP_BID" "$XDG_STATE_HOME/backmux/logs/${SKIP_BID}.acp.1" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.argv[1], "acp", "--attach", sys.argv[2]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}})+"\n")
p.stdin.flush()
assert json.loads(p.stdout.readline())["result"]["_meta"]["backmux"]["policyMode"] == "ask"
p.stdin.close(); p.wait(timeout=5)
recs = [json.loads(l)["msg"] for l in open(sys.argv[3])]
assert any(m.get("type") == "policy_changed" and m.get("mode") == "allow_all" for m in recs), recs
assert any(m.get("type") == "policy_changed" and m.get("mode") == "ask" and m.get("reason") == "controller_detached" for m in recs), recs
assert any(m.get("type") == "permission_answered" and m.get("decidedBy") == "policy" and m.get("decision") == "allow" for m in recs), recs
PY
stop_brokers
echo "  PASS: interface --dangerously-skip-permissions and revert on detach"

# 3b. Forced sandbox unavailable (BACKMUX_TEST_NO_USERNS=1) -> refuses default-sandboxed /agent;
#     explicit --no-sandbox still works with honest /permissions.
"$BM" detach --name ui-fb --size 110 24 -e BACKMUX_TEST_NO_USERNS=1 -- "$BM" interface >/dev/null
expect ui-fb 'idle · no agent'
"$BM" send ui-fb "/agent fake -- python3 $FAKE" --enter
expect ui-fb 'sudo backmux sandbox setup'
expect ui-fb 'idle · no agent'
"$BM" send ui-fb "/agent --no-sandbox fake -- python3 $FAKE" --enter
expect ui-fb 'idle · controller'
"$BM" send ui-fb '/permissions' --enter
expect ui-fb 'this agent is not sandboxed'
"$BM" peek ui-fb | grep -q 'Default sandbox' && fail "unsandboxed /permissions implied sandbox!"
"$BM" send ui-fb -k Escape
"$BM" send ui-fb 'tools' --enter
expect ui-fb 'Permission request'
"$BM" send ui-fb -k M-2
expect ui-fb 'idle · controller'
"$BM" end ui-fb >/dev/null 2>&1 || true
stop_brokers
echo "  PASS: sandbox unavailable refuses default /agent with setup command; --no-sandbox works"

# 3c. Default sandboxed /agent (when userns works) auto-allows under default policy!
if [ "$CAN_SANDBOX" -eq 1 ]; then
  "$BM" detach --name ui-sb --size 110 24 -- "$BM" interface >/dev/null
  expect ui-sb 'idle · no agent'
  "$BM" send ui-sb "/agent fake -- python3 $FAKE" --enter
  expect ui-sb 'idle · controller · policy: default'
  "$BM" send ui-sb 'tools' --enter
  expect ui-sb 'Removed.'
  "$BM" peek ui-sb | grep -q 'Permission request' && fail "sandboxed default policy should not prompt"
  "$BM" end ui-sb >/dev/null 2>&1 || true
  stop_brokers
  echo "  PASS: default-sandboxed /agent runs under default policy"
fi

# 3d. /permissions live switching + /model, /mode, /options in backmux interface.
ANS_LIVE="$TEST_ROOT/answers_live.jsonl"
"$BM" detach --name ui-live --size 110 24 -- "$BM" interface >/dev/null
expect ui-live 'idle · no agent'
"$BM" send ui-live "/agent --no-sandbox fake -- python3 $FAKE --answers $ANS_LIVE" --enter
expect ui-live 'idle · controller'
LIVE_BID=$("$BM" list | awk '$3 == "Service" { print $1; exit }')
[ -n "$LIVE_BID" ] || fail "could not find broker ID for ui-live"

"$BM" send ui-live '/permissions allow-all' --enter
expect ui-live 'idle · controller · skipping permissions'
"$BM" send ui-live 'tools' --enter
expect ui-live 'Removed.'
grep -q '"optionId": "allow-once"' "$ANS_LIVE" || fail "/permissions allow-all did not allow"

"$BM" send ui-live '/permissions strict' --enter
expect ui-live 'idle · controller · policy: strict'
"$BM" send ui-live 'tools' --enter
expect ui-live 'Policy strict denied Remove the build folder.'
grep -q '"optionId": "reject-once"' "$ANS_LIVE" || fail "/permissions strict did not deny"

"$BM" send ui-live '/permissions' --enter
expect ui-live 'Permissions'
"$BM" send ui-live -k Up -k Up -k Up --enter
expect ui-live 'Permissions: ask.'

"$BM" send ui-live '/model sonnet' --enter
expect ui-live 'Model: sonnet'
expect ui-live 'fake · sonnet'

"$BM" send ui-live '/options effort low' --enter
expect ui-live 'Thinking: low'
expect ui-live 'thinking: low'

"$BM" send ui-live '/mode plan' --enter
expect ui-live 'Mode: Plan'
expect ui-live 'mode: Plan'

"$BM" send ui-live '/options' --enter
expect ui-live 'Session options'
"$BM" send ui-live -k Escape
"$BM" end ui-live >/dev/null 2>&1 || true
stop_brokers
echo "  PASS: /permissions live switching and /model, /mode, /options"

# 4. Sandboxed terminal harness skip-permission flags, conflict detection, exact basenames,
#    original argv preservation on relaunch, and lone record --policy.
mkdir -p "$TEST_ROOT/work/bin"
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
    printf '%s\n' "$out" | grep -q 'ARGS:--dangerously-skip-permissions hello' || fail "claude flag not injected: $out"

    out=$("$BM" run --policy default --network none ./bin/codex run-task)
    printf '%s\n' "$out" | grep -q 'ARGS:--dangerously-bypass-approvals-and-sandbox run-task' || fail "codex flag not injected: $out"

    out=$("$BM" run --sandbox --network none ./bin/agy work)
    printf '%s\n' "$out" | grep -q 'ARGS:--dangerously-skip-permissions work' || fail "agy flag not injected: $out"

    out=$("$BM" run --sandbox --network none ./bin/opencode run task1)
    printf '%s\n' "$out" | grep -q 'ARGS:run --auto task1' || fail "opencode run flag not inserted after run: $out"

    out=$("$BM" run --sandbox --network none ./bin/gemini hi)
    printf '%s\n' "$out" | grep -q 'ARGS:--yolo hi' || fail "gemini flag not injected: $out"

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
    printf '%s\n' "$out" | grep -qx 'ARGS:--approval-mode=yolo hi' || fail "gemini --approval-mode conflicted: $out"
    out=$("$BM" run --sandbox --network none ./bin/claude-acp hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:hi' || fail "claude-acp must not get skip flag: $out"
    out=$("$BM" run --sandbox --network none ./bin/Claude hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:hi' || fail "Claude (wrong case) must not get skip flag: $out"

    # Original argv preserved in both recipe and initial_launch; changing sandbox on -> off drops skip flag.
    RID=$("$BM" server -w --name relaunch-pol --policy relpol -- ./bin/claude hi)
    "$BM" wait "$RID" --exit --timeout 8000 >/dev/null
    "$BM" logs "$RID" | grep -q 'ARGS:--dangerously-skip-permissions hi' || fail "initial launch missed flag"
    "$BM" inspect "$RID" | python3 -c 'import json,sys; d=json.load(sys.stdin)[0]; assert d.get("sandbox") is True and d.get("argv")==["./bin/claude","hi"] and d["initial_launch"]["argv"]==["./bin/claude","hi"], d' || fail "recipe/initial_launch did not preserve original argv"
    printf 'sandbox off\n' >"$HOME/.config/backmux/policies/relpol.txt"
    "$BM" start "$RID" >/dev/null
    "$BM" wait "$RID" --exit --timeout 8000 >/dev/null
    "$BM" logs "$RID" | tail -n 1 | grep -qx 'ARGS:hi' || fail "relaunch with sandbox off still had skip flag: $("$BM" logs "$RID")"

    # --policy on a lone token matching an existing record name still applies --policy (not silent redial).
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
    "$BM" logs "$LONE_ID" | grep -q 'PLAIN_NEW_EXEC' || fail "--policy on lone name silently redialed instead of launching: $("$BM" logs "$LONE_ID")"

    out=$("$BM" run --policy excl -- /bin/sh -c 'echo EXCL_OK')
    printf '%s\n' "$out" | grep -q 'EXCL_OK' || fail "exclude_section policy launch failed: $out"
    echo "  PASS: terminal harness skip-permission flags, conflict checks, relaunch argv, lone --policy, exclude_section"
  )
else
  echo "  SKIP: sandbox userns unavailable on this host"
fi

# 5. Wizard creates ~/.config/backmux/policies/default.txt without overwriting existing edits.
WIZ_HOME="$TEST_ROOT/wiz_home"
mkdir -p "$WIZ_HOME/.config/backmux" "$WIZ_HOME/.local/state/backmux"
chmod 700 "$WIZ_HOME/.config/backmux"
wiz_bm() { HOME="$WIZ_HOME" XDG_CONFIG_HOME="$WIZ_HOME/.config" XDG_STATE_HOME="$WIZ_HOME/.local/state" "$BM" "$@"; }
wiz_bm detach --name ui-wiz --size 90 24 -- "$BM" interface >/dev/null
wiz_bm wait ui-wiz --match 'First run: set up Backmux' --timeout 8000 >/dev/null
wiz_bm send ui-wiz --keys 'Enter Enter Down Enter Enter Enter Enter'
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

echo "test_policy: PASS"
