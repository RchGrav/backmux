#!/usr/bin/env bash
# Extended E2E policy tests: host-side MCP bridge inside sandboxed ACP brokers,
# config error vs kernel refusal, default.txt preservation under
# --dangerously-skip-permissions, /permissions per-agent scoping, explicit
# --sandbox preservation on recall, and extended skip-flag conflict detection.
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
CANARY="$STORE/canary"
HOST_SECRET="$HOME/host_secret"
printf 'secret-store\n' >"$CANARY"
printf 'secret-home\n' >"$HOST_SECRET"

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

CAN_SANDBOX=1
if [ "$(id -u)" -eq 0 ]; then
  CAN_SANDBOX=0
else
  probe_out=$(cd "$WORK" && "$BM" run --sandbox --network none /bin/true 2>&1) || probe_rc=$?
  if [ "${probe_rc:-0}" -ne 0 ] && printf '%s' "$probe_out" | grep -qiE 'user namespace|apparmor|unprivileged|EPERM'; then
    CAN_SANDBOX=0
  fi
fi

broker_meta() {
  python3 - "$BM" "$1" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.argv[1], "acp", "--attach", sys.argv[2]],
                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":1,"method":"initialize",
                          "params":{"protocolVersion":1,"clientCapabilities":{}}}) + "\n")
p.stdin.flush()
line = p.stdout.readline()
if not line:
    print("no-broker")
else:
    m = json.loads(line).get("result", {}).get("_meta", {}).get("backmux", {})
    print(f"sandboxed={m.get('sandboxed')} fallback={bool(m.get('sandboxFallback'))} mode={m.get('policyMode')} policy={m.get('policyName')}")
p.stdin.close()
p.wait(timeout=5)
PY
}

# 1. Policy configuration errors refuse launch (never fall back to unsandboxed);
#    kernel refusal on implicit policy sandbox still falls back to Ask.
policy badport 'sandbox on\nport notaport:80\n'
policy badnet 'sandbox on\nnetwork nosuchnet\n'
policy badvol 'sandbox on\nvolume /nonexistent-dir-xyz-999:/data:ro\n'
policy okpol 'sandbox on\nnetwork none\n'

for p in badport badnet badvol; do
  if (cd "$WORK" && "$BM" acp --serve --policy "$p" --cwd "$WORK" -- python3 "$FAKE" >/dev/null 2>"$TEST_ROOT/$p.err"); then
    fail "acp --serve --policy $p should have refused launch"
  fi
done
grep -qi 'port' "$TEST_ROOT/badport.err" || fail "badport error unclear: $(cat "$TEST_ROOT/badport.err")"
grep -qi 'network' "$TEST_ROOT/badnet.err" || fail "badnet error unclear: $(cat "$TEST_ROOT/badnet.err")"
grep -qi 'volume\|nonexistent' "$TEST_ROOT/badvol.err" || fail "badvol error unclear: $(cat "$TEST_ROOT/badvol.err")"

# Policy that passes parser (`volume /nonexistent-...`) but fails sandbox setup must never execute unsandboxed.
printf '#!/bin/sh\ntouch "%s/badvol.ran"\n' "$WORK" >"$WORK/badvol_probe.sh"
chmod +x "$WORK/badvol_probe.sh"
if (cd "$WORK" && "$BM" acp --serve --policy badvol --cwd "$WORK" -- "$WORK/badvol_probe.sh" >/dev/null 2>"$TEST_ROOT/badvol_probe.err"); then
  fail "badvol probe launch should have failed"
fi
[ ! -e "$WORK/badvol.ran" ] || fail "badvol fell back and ran probe script unsandboxed"

# Explicit --sandbox and implicit policy sandbox both refuse kernel userns
# unavailability immediately with the setup command (never printing "Started service").
if (cd "$WORK" && BACKMUX_TEST_NO_USERNS=1 "$BM" acp --serve --sandbox --cwd "$WORK" -- python3 "$FAKE" >"$TEST_ROOT/expsb.out" 2>"$TEST_ROOT/expsb.err"); then
  fail "explicit --sandbox acp --serve should have exited non-zero under BACKMUX_TEST_NO_USERNS=1"
fi
grep -qE 'sudo /[^ ]+ sandbox setup' "$TEST_ROOT/expsb.err" || fail "explicit --sandbox refusal missing setup command: $(cat "$TEST_ROOT/expsb.err")"
! grep -q 'Started service' "$TEST_ROOT/expsb.out" || fail "explicit --sandbox printed Started service on refusal"

if (cd "$WORK" && BACKMUX_TEST_NO_USERNS=1 "$BM" acp --serve --policy okpol --cwd "$WORK" -- python3 "$FAKE" >"$TEST_ROOT/impsb.out" 2>"$TEST_ROOT/impsb.err"); then
  fail "implicit policy acp --serve should have exited non-zero under BACKMUX_TEST_NO_USERNS=1"
fi
grep -qE 'sudo /[^ ]+ sandbox setup' "$TEST_ROOT/impsb.err" || fail "implicit sandbox refusal missing setup command: $(cat "$TEST_ROOT/impsb.err")"
! grep -q 'Started service' "$TEST_ROOT/impsb.out" || fail "implicit sandbox printed Started service on refusal"
end_all
echo "  PASS: config errors and kernel userns refusal both refuse launch with setup command"

# 2. /permissions allow-all applies only to the attached agent (never carries over).
"$BM" config set wizard skipped >/dev/null
"$BM" config set chat-name tester >/dev/null
(cd "$WORK" && "$BM" detach --name ui-scope --size 120 24 -- "$BM" interface >/dev/null)
"$BM" wait ui-scope --match 'idle · no agent' --timeout 10000 >/dev/null || fail "ui-scope did not start"
"$BM" send ui-scope "/agent --no-sandbox fakea -- python3 $FAKE" --enter
"$BM" wait ui-scope --regex 'idle · controller.*fakea' --timeout 10000 >/dev/null || fail "fakea did not attach"
"$BM" send ui-scope '/permissions allow-all' --enter
"$BM" wait ui-scope --regex 'skipping permissions.*fakea' --timeout 10000 >/dev/null || fail "allow-all not shown for fakea"
"$BM" send ui-scope "/agent --no-sandbox fakeb -- python3 $FAKE --answers $TEST_ROOT/t2b.jsonl" --enter
"$BM" wait ui-scope --regex 'idle · controller.*fakeb' --timeout 10000 >/dev/null || fail "fakeb did not attach"
"$BM" send ui-scope 'tools' --enter
"$BM" wait ui-scope --regex 'Permission request|Removed\.' --timeout 10000 >/dev/null || fail "fakeb did not prompt"
if "$BM" peek ui-scope | grep -q 'Removed\.' || grep -qs '"allow-once"' "$TEST_ROOT/t2b.jsonl"; then
  fail "/permissions allow-all leaked from fakea to unsandboxed fakeb"
fi
end_all
echo "  PASS: /permissions allow-all applies only to the running agent"

# 3. Sandbox-dependent tests (host-side MCP bridge, delegate sandbox enforcement,
#    default.txt under --dangerously-skip-permissions, explicit --sandbox recall,
#    and extended skip-flag conflict flags).
if [ "$CAN_SANDBOX" -eq 1 ]; then
  if [ "$(uname -s)" = Linux ] && grep -qw overlay /proc/filesystems; then
    TEST_ROOT="$TEST_ROOT" BACKMUX_ACTOR_HOME="$HOME" python3 -B "$ROOT/tests/mcp_stage.py" "$BM"
    echo "  PASS: staged ACP restart, review, conflict detection, apply and discard"
  fi
  # The broker launches the ACP adapter. Keep the worker running so the
  # bridge must deliver a prompt before we check its sandbox and directory.
  mkdir -p "$WORK/dir_a" "$WORK/dir_b"
  cp "$FAKE" "$WORK/dir_b/worker.py"
  mkfifo "$WORK/dir_b/prompts"
  cat >"$WORK/bin/claude-agent-acp" <<EOF
#!/bin/sh
if [ -e "$CANARY" ]; then echo DELEGATED_CANARY_VISIBLE; else echo DELEGATED_CANARY_HIDDEN; fi >delegated_canary.txt
pwd >delegated_cwd.txt
exec python3 worker.py --log prompts
EOF
  chmod +x "$WORK/bin/claude-agent-acp"

  # 3a. Host-side MCP bridge socket inside sandboxed ACP broker agent:
  #     catalog, list, msg, blocked `run`, masked inspect/info env values, and
  #     sandboxed `backmux_delegate` inheriting broker `--cwd`.
  PEER_BID=$(cd "$WORK" && "$BM" acp --serve --name peer-broker --no-sandbox --cwd "$WORK" -- python3 "$FAKE")
  [ -n "$PEER_BID" ] || fail "peer-broker failed to start"
  (cd "$WORK" && "$BM" detach --name env-peer -e TEST_TOKEN=super-secret-value-999 -- /bin/sleep 30 >/dev/null)
  cat >"$WORK/dir_b/mcp_bridge_agent.py" <<EOF
#!/usr/bin/env python3
import json, os, subprocess, sys

def send(m):
    sys.stdout.write(json.dumps(m) + "\n")
    sys.stdout.flush()

mcp_cfg = None
for line in sys.stdin:
    m = json.loads(line)
    meth, rid = m.get("method"), m.get("id")
    if meth == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif meth == "session/new":
        servers = (m.get("params") or {}).get("mcpServers") or []
        for s in servers:
            if s.get("name") == "backmux":
                mcp_cfg = s
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "sb-mcp-1"}})
    elif meth == "session/prompt":
        mode = (m.get("params") or {}).get("prompt", [{}])[0].get("text", "full")
        assert mcp_cfg is not None, "no backmux mcpServer injected"
        assert "--bridge" in mcp_cfg.get("args", []), f"expected --bridge in {mcp_cfg}"
        # Verify store/config/host HOME stay hidden inside sandbox.
        assert not os.path.exists("$CANARY"), "store canary visible inside sandbox!"
        assert not os.path.exists("$HOST_SECRET"), "host HOME secret visible inside sandbox!"
        assert not os.path.exists("$POL/default.txt"), "policies dir visible inside sandbox!"
        p = subprocess.Popen([mcp_cfg["command"]] + mcp_cfg["args"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        reqs = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}]
        if mode == "deny-delegate":
            reqs.append({"jsonrpc": "2.0", "id": 6, "method": "tools/call",
                         "params": {"name": "backmux_delegate",
                                    "arguments": {"agent": "denied-w", "message": "hi", "harness": "claude"}}})
        else:
            reqs += [
                {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "backmux_catalog", "arguments": {}}},
                {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["list"]}}},
                {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "backmux_msg", "arguments": {"target": "peer-broker", "text": "hello from sandbox"}}},
                {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["run", "/bin/sh", "-c", "cat $CANARY"]}}},
                {"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "backmux_delegate", "arguments": {"agent": "del-worker", "message": "hi worker", "harness": "claude"}}},
                {"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["inspect", "env-peer"]}}},
                {"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["inspect", "del-worker"]}}},
                {"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["info", "env-peer"]}}},
            ]
        resps = {}
        for r in reqs:
            p.stdin.write(json.dumps(r) + "\n")
            p.stdin.flush()
            resp = json.loads(p.stdout.readline())
            resps[resp["id"]] = resp
        p.stdin.close()
        p.wait(timeout=5)
        if mode == "deny-delegate":
            assert "error" in resps[6] or resps[6].get("result", {}).get("isError"), f"expected delegate denial: {resps[6]}"
        else:
            cat_txt = resps[2]["result"]["content"][0]["text"]
            list_txt = resps[3]["result"]["content"][0]["text"]
            msg_txt = resps[4]["result"]["content"][0]["text"]
            del_insp = resps[8]["result"]["content"][0]["text"]
            assert "Session ID:" in cat_txt, cat_txt
            assert "env-peer" not in list_txt and "peer-broker" not in list_txt, f"list leaked unrelated records: {list_txt}"
            assert '"status": "sent"' in msg_txt or '"status":"sent"' in msg_txt, msg_txt
            assert "error" in resps[5], f"disallowed backmux_call run should error: {resps[5]}"
            assert "error" not in resps[6], f"sandboxed backmux_delegate failed: {resps[6]}"
            assert "error" in resps[7], f"inspect on unrelated env-peer must be refused: {resps[7]}"
            assert '"name": "del-worker"' in del_insp, del_insp
            assert "error" in resps[9], f"info on unrelated env-peer must be refused: {resps[9]}"
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
EOF
  chmod +x "$WORK/dir_b/mcp_bridge_agent.py"
  # Launch from dir_a with --cwd dir_b to verify backmux_delegate inherits --cwd.
  SB_BID=$(cd "$WORK/dir_a" && PATH="$WORK/bin:$PATH" "$BM" acp --serve --policy default --cwd "$WORK/dir_b" -- python3 "$WORK/dir_b/mcp_bridge_agent.py")
  python3 - "$BM" "$SB_BID" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.argv[1], "acp", "--attach", sys.argv[2]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}})+"\n")
p.stdin.flush()
init = json.loads(p.stdout.readline())
assert init["result"]["_meta"]["backmux"]["sandboxed"] is True, init
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/tmp","mcpServers":[]}})+"\n")
p.stdin.flush()
while True:
    m = json.loads(p.stdout.readline())
    if m.get("id") == 2 and "method" not in m: break
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"sb-mcp-1","prompt":[{"type":"text","text":"full"}]}})+"\n")
p.stdin.flush()
while True:
    m = json.loads(p.stdout.readline())
    if m.get("id") == 3 and "method" not in m:
        assert m["result"]["stopReason"] == "end_turn", m
        break
p.stdin.close(); p.wait(timeout=5)
PY
  IFS= read -r -t 8 prompt <>"$WORK/dir_b/prompts" || fail "delegated worker did not receive the task"
  [[ "$prompt" == *"hi worker"* ]] || fail "unexpected delegated prompt: $prompt"
  grep -q 'hello from sandbox' "$STORE/logs/${PEER_BID}.acp.1" || fail "peer-broker did not receive sandboxed backmux_msg"
  grep -qx 'DELEGATED_CANARY_HIDDEN' "$WORK/dir_b/delegated_canary.txt" || fail "unexpected store visibility: $(cat "$WORK/dir_b/delegated_canary.txt")"
  grep -qx "$WORK/dir_b" "$WORK/dir_b/delegated_cwd.txt" || fail "backmux_delegate ran in wrong cwd: $(cat "$WORK/dir_b/delegated_cwd.txt" 2>/dev/null)"
  # The service runs on the host. Its broker reports the adapter's sandbox.
  worker_id=$("$BM" info --json del-worker | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')
  [[ "$(broker_meta "$worker_id")" == "sandboxed=True fallback=False "*"policy=default" ]] || fail "delegated worker did not inherit sandbox/policy"
  # Host CLI inspect remains unmasked; BACKMUX_MASK_ENV=1 (bridge env) masks values.
  "$BM" inspect env-peer | grep -q 'TEST_TOKEN=super-secret-value-999' || fail "host CLI inspect unexpectedly masked TEST_TOKEN"
  BACKMUX_MASK_ENV=1 "$BM" inspect env-peer | grep -q 'TEST_TOKEN=\[masked\]' || fail "BACKMUX_MASK_ENV=1 did not mask TEST_TOKEN"
  if BACKMUX_MASK_ENV=1 "$BM" inspect env-peer | grep -q 'super-secret-value-999'; then
    fail "BACKMUX_MASK_ENV=1 leaked TEST_TOKEN value"
  fi
  end_all

  # Verify policy with `permission execute deny` blocks backmux_delegate through the bridge.
  policy noexec 'sandbox on\nnetwork none\npermission execute deny\n'
  NOEX_BID=$(cd "$WORK/dir_a" && PATH="$WORK/bin:$PATH" "$BM" acp --serve --policy noexec --cwd "$WORK/dir_b" -- python3 "$WORK/dir_b/mcp_bridge_agent.py")
  python3 - "$BM" "$NOEX_BID" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.argv[1], "acp", "--attach", sys.argv[2]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}})+"\n")
p.stdin.flush()
assert json.loads(p.stdout.readline())["result"]["_meta"]["backmux"]["sandboxed"] is True
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/tmp","mcpServers":[]}})+"\n")
p.stdin.flush()
while True:
    m = json.loads(p.stdout.readline())
    if m.get("id") == 2 and "method" not in m: break
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"sb-mcp-1","prompt":[{"type":"text","text":"deny-delegate"}]}})+"\n")
p.stdin.flush()
while True:
    m = json.loads(p.stdout.readline())
    if m.get("id") == 3 and "method" not in m:
        assert m["result"]["stopReason"] == "end_turn", m
        break
p.stdin.close(); p.wait(timeout=5)
PY
  end_all
  echo "  PASS: host-side MCP bridge works inside sandboxed ACP broker (store hidden, run refused, delegate sandboxed & policy-gated)"

  # 3b. default.txt sandbox settings (network none + tmpfs) are preserved under --dangerously-skip-permissions.
  policy default 'sandbox on\nnetwork none\ntmpfs /tmp/defmarker\n'
  cat >"$WORK/net_check_agent.py" <<'EOF'
#!/usr/bin/env python3
import json, os, socket, sys, urllib.parse
for line in sys.stdin:
    m = json.loads(line)
    meth, rid = m.get("method"), m.get("id")
    if meth == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1,"agentCapabilities":{}}}), flush=True)
    elif meth == "session/new":
        has_tmpfs = os.path.isdir("/tmp/defmarker")
        proxy = os.environ.get("HTTP_PROXY", "")
        status_line = "no-proxy"
        if proxy:
            u = urllib.parse.urlparse(proxy)
            with socket.create_connection((u.hostname, u.port), timeout=5) as s:
                s.sendall(b"CONNECT api.anthropic.com:443 HTTP/1.1\r\nHost: api.anthropic.com:443\r\n\r\n")
                status_line = s.recv(128).decode("utf-8", "replace").splitlines()[0]
        with open("net_env.txt", "w") as f:
            f.write(f"tmpfs={has_tmpfs} status={status_line}\n")
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"sessionId":"net-1"}}), flush=True)
EOF
  chmod +x "$WORK/net_check_agent.py"
  (cd "$WORK" && "$BM" detach --name ui-defnet --size 110 24 -- "$BM" interface --dangerously-skip-permissions >/dev/null)
  "$BM" wait ui-defnet --match 'skipping permissions' --timeout 10000 >/dev/null
  "$BM" send ui-defnet "/agent fake -- python3 $WORK/net_check_agent.py" --enter
  "$BM" wait ui-defnet --match 'idle · controller · skipping permissions' --timeout 10000 >/dev/null
  grep -q 'tmpfs=True status=HTTP/1.1 403' "$WORK/net_env.txt" || fail "default.txt sandbox settings not preserved under --dangerously-skip-permissions: $(cat "$WORK/net_env.txt")"
  end_all
  echo "  PASS: default.txt sandbox settings preserved under --dangerously-skip-permissions"

  # 3c. Recall preserves explicit --sandbox with sandbox off policy (T3a/T3b/T3c).
  PROBE="if [ -e '$CANARY' ]; then echo STORE_VISIBLE; else echo STORE_HIDDEN; fi"
  policy sboff 'sandbox off\n'
  ID=$(cd "$WORK" && "$BM" server -w --name t3a --sandbox --policy sboff -- /bin/sh -c "$PROBE")
  "$BM" wait "$ID" --exit --timeout 8000 >/dev/null
  [ "$("$BM" logs "$ID" | tail -n 1)" = STORE_HIDDEN ] || fail "T3a first launch not sandboxed"
  "$BM" start "$ID" >/dev/null && "$BM" wait "$ID" --exit --timeout 8000 >/dev/null
  [ "$("$BM" logs "$ID" | tail -n 1)" = STORE_HIDDEN ] || fail "T3a recall dropped explicit --sandbox"

  policy sbedit 'sandbox on\n'
  ID=$(cd "$WORK" && "$BM" server -w --name t3b --sandbox --policy sbedit -- /bin/sh -c "$PROBE")
  "$BM" wait "$ID" --exit --timeout 8000 >/dev/null
  policy sbedit 'sandbox off\n'
  "$BM" start "$ID" >/dev/null && "$BM" wait "$ID" --exit --timeout 8000 >/dev/null
  [ "$("$BM" logs "$ID" | tail -n 1)" = STORE_HIDDEN ] || fail "T3b recall dropped explicit --sandbox after edit"

  policy sbonly 'sandbox on\n'
  ID=$(cd "$WORK" && "$BM" server -w --name t3c --policy sbonly -- /bin/sh -c "$PROBE")
  "$BM" wait "$ID" --exit --timeout 8000 >/dev/null
  [ "$("$BM" logs "$ID" | tail -n 1)" = STORE_HIDDEN ] || fail "T3c first launch not sandboxed"
  policy sbonly 'sandbox off\n'
  "$BM" start "$ID" >/dev/null && "$BM" wait "$ID" --exit --timeout 8000 >/dev/null
  [ "$("$BM" logs "$ID" | tail -n 1)" = STORE_VISIBLE ] || fail "T3c policy-only recall did not follow sandbox off"
  echo "  PASS: recall preserves explicit --sandbox while policy-only follows policy"

  # 3d. Extended skip-flag conflict detection (claude --permission-mode, codex -aVAL, gemini -y).
  for h in claude codex gemini; do
    printf '#!/bin/sh\nprintf "ARGS:%%s\\n" "$*"\n' >"$WORK/bin/$h"
    chmod +x "$WORK/bin/$h"
  done
  (
    cd "$WORK"
    out=$("$BM" run --sandbox --network none ./bin/claude --permission-mode=plan hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:--permission-mode=plan hi' || fail "claude --permission-mode conflicted: $out"
    out=$("$BM" run --sandbox --network none ./bin/codex -anever hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:-anever hi' || fail "codex -anever conflicted: $out"
    out=$("$BM" run --sandbox --network none ./bin/gemini -y hi)
    printf '%s\n' "$out" | grep -qx 'ARGS:-y hi' || fail "gemini -y conflicted: $out"
  )
  echo "  PASS: extended skip-flag conflict detection"

  # 3e. Recall setup error: remove a policy volume dir after first start, then
  #     recall via `backmux start` (hits broker sandbox setup directly) and
  #     verify refusal without unsandboxed fallback.
  mkdir -p "$WORK/vol_gone"
  policy recallvol "sandbox on\nnetwork none\nvolume $WORK/vol_gone:/data:ro\n"
  cat >"$WORK/recall_probe.sh" <<EOF
#!/bin/sh
touch "$WORK/recall_probe.ran"
exec python3 "$FAKE"
EOF
  chmod +x "$WORK/recall_probe.sh"
  RC_BID=$(cd "$WORK" && "$BM" acp --serve --policy recallvol --cwd "$WORK" -- "$WORK/recall_probe.sh")
  rc_meta=$(broker_meta "$RC_BID")
  case "$rc_meta" in
    sandboxed=True*) ;;
    *) fail "recallvol first start was not sandboxed: $rc_meta" ;;
  esac
  "$BM" end "$RC_BID" >/dev/null
  "$BM" wait "$RC_BID" --exit --timeout 8000 >/dev/null || true
  rm -f "$WORK/recall_probe.ran"
  rmdir "$WORK/vol_gone"
  "$BM" start "$RC_BID" >/dev/null 2>&1 || true
  "$BM" wait "$RC_BID" --exit --timeout 8000 >/dev/null || true
  [ "$(broker_meta "$RC_BID")" = "no-broker" ] || fail "recallvol fell back instead of refusing launch"
  [ ! -e "$WORK/recall_probe.ran" ] || fail "recallvol executed probe unsandboxed after volume removal"
  grep -qi 'sandbox volume host path\|vol_gone' "$STORE/${RC_BID}.log" || fail "recallvol log missing in-broker volume error: $(cat "$STORE/${RC_BID}.log" 2>/dev/null)"
  end_all
  echo "  PASS: recall with removed volume dir hits broker setup error and never falls back"

  # 3f. Store-backed MCP bridge dirs (<store>/console/<id>.mcp) are cleaned on
  #     graceful end AND swept by `purge all` even after SIGKILL (no /tmp clutter).
  leftover=$(find "$STORE/console" -maxdepth 1 -name '*.mcp' -print 2>/dev/null || true)
  [ -z "$leftover" ] || fail "leftover *.mcp dirs after end + purge all: $leftover"
  tmp_leftover=$(find "$TMPDIR" -maxdepth 1 -name 'bm-mcp-*' -print 2>/dev/null || true)
  [ -z "$tmp_leftover" ] || fail "unexpected bm-mcp-* dirs in TMPDIR: $tmp_leftover"
  KILL_BID=$(cd "$WORK" && "$BM" acp --serve --policy default --cwd "$WORK" -- python3 "$FAKE")
  [ "$(broker_meta "$KILL_BID" | awk '{print $1}')" = "sandboxed=True" ] || fail "kill-9 probe broker not sandboxed"
  KILL_PID=$("$BM" inspect --format '{{.State.Pid}}' "$KILL_BID")
  kill -9 "$KILL_PID" 2>/dev/null || true
  "$BM" wait "$KILL_BID" --exit --timeout 8000 >/dev/null || true
  "$BM" purge all >/dev/null 2>&1 || true
  leftover=$(find "$STORE/console" -maxdepth 1 -name '*.mcp' -print 2>/dev/null || true)
  [ -z "$leftover" ] || fail "leftover *.mcp dirs after SIGKILL + purge all: $leftover"
  echo "  PASS: store-backed MCP bridge dirs cleaned on end and swept on purge all"
else
  echo "  SKIP: sandbox userns unavailable on this host"
fi

# 4. backmux sandbox setup (--print, non-root-writable refusal, glob refusal, and root-owned install).
AA_DIR="$TEST_ROOT/apparmor.d"
mkdir -p "$AA_DIR"
"$BM" sandbox setup --print | grep -q 'profile backmux ' || fail "sandbox setup --print missing profile header"
if BACKMUX_TEST_APPARMOR_DIR="$AA_DIR" "$BM" sandbox setup 2>"$TEST_ROOT/aa_nonroot.err"; then
  fail "sandbox setup should refuse non-root-owned binary"
fi
grep -qE 'sudo /[^ ]+backmux sandbox setup' "$TEST_ROOT/aa_nonroot.err" || fail "non-root refusal missing setup hint: $(cat "$TEST_ROOT/aa_nonroot.err")"
if "$BM" sandbox setup --print --bin '/usr/bin/backmux*' 2>"$TEST_ROOT/aa_glob.err"; then
  fail "sandbox setup should refuse AppArmor glob characters"
fi
BACKMUX_TEST_APPARMOR_DIR="$AA_DIR" "$BM" sandbox setup --bin /bin/sh >/dev/null
grep -q 'userns,' "$AA_DIR/backmux" || fail "sandbox setup did not write AppArmor userns profile"
echo "  PASS: backmux sandbox setup enforces root-owned path, rejects globs, and writes profile"

echo "test_policy_extra: PASS"
