#!/usr/bin/env bash
# E2E tests for MCP bridge msg/peek/logs safety guards, fnm/shebang interpreter
# RO exposure, interface startup failure reporting, bare `acp --serve` default
# sandboxing, status line sandbox indicator, and root fallback wording.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_policy_bridge: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
[ -x "$BM" ] || { echo "test_policy_bridge: $BM not found" >&2; exit 1; }
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-polbr.XXXXXX")"
export TMPDIR="$TEST_ROOT/tmp"
export HOME="$TEST_ROOT/home"
export XDG_STATE_HOME="$HOME/.local/state"
export XDG_CONFIG_HOME="$HOME/.config"
STORE="$XDG_STATE_HOME/backmux"
WORK="$TEST_ROOT/work"
mkdir -p "$TMPDIR" "$HOME/.config/backmux/policies" "$STORE" "$WORK" "$WORK/bin"
chmod 700 "$HOME/.config/backmux" "$HOME/.config/backmux/policies"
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

fail() { echo "test_policy_bridge: FAIL: $*" >&2; exit 1; }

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
    print(f"sandboxed={m.get('sandboxed')} mode={m.get('policyMode')} name={m.get('policyName')} fb={m.get('sandboxFallback') or ''}")
p.stdin.close()
p.wait(timeout=5)
PY
}

# 1. Root refusal emits clear reason ("running as root; sandboxing refuses root")
#    and refuses launch immediately instead of falling back to unsandboxed.
if (cd "$WORK" && BACKMUX_TEST_FAKE_ROOT=1 "$BM" acp --serve --cwd "$WORK" -- python3 "$FAKE" >"$TEST_ROOT/root.out" 2>"$TEST_ROOT/root.err"); then
  fail "root acp --serve should have exited non-zero"
fi
grep -q 'running as root; sandboxing refuses root' "$TEST_ROOT/root.err" || fail "root refusal stderr missing reason: $(cat "$TEST_ROOT/root.err")"
! grep -q 'Started service' "$TEST_ROOT/root.out" || fail "root refusal printed Started service"
end_all
echo "  PASS: root refusal reports clear reason and refuses launch"

# 2. Interface surfaces real broker startup failure reason AND shows
#    sandboxed / not sandboxed on the status line.
"$BM" config set wizard skipped >/dev/null
"$BM" config set chat-name tester >/dev/null
cat >"$WORK/failing_agent.sh" <<'EOF'
#!/bin/sh
echo "boom-startup-reason: missing credentials" >&2
exit 1
EOF
chmod +x "$WORK/failing_agent.sh"
(cd "$WORK" && "$BM" detach --name ui-diag --size 120 24 -- "$BM" interface >/dev/null)
"$BM" wait ui-diag --match 'idle · no agent' --timeout 10000 >/dev/null || fail "ui-diag did not start"
"$BM" send ui-diag "/agent --no-sandbox bad -- $WORK/failing_agent.sh" --enter
"$BM" wait ui-diag --match 'boom-startup-reason' --timeout 10000 >/dev/null || fail "interface hid broker startup error: $("$BM" peek ui-diag)"
"$BM" send ui-diag "/agent --no-sandbox ok -- python3 $FAKE" --enter
"$BM" wait ui-diag --match 'not sandboxed' --timeout 10000 >/dev/null || fail "status line missing 'not sandboxed': $("$BM" peek ui-diag)"
end_all
echo "  PASS: interface surfaces startup failure reason and 'not sandboxed' status"

# 3. Sandbox-dependent tests: bare `acp --serve` defaults, status line
#    `sandboxed`, MCP bridge msg->inbox & peek/logs scope, fnm interpreter RO.
if [ "$CAN_SANDBOX" -eq 1 ]; then
  (cd "$WORK" && TEST_ROOT="$TEST_ROOT" BACKMUX_ACTOR_HOME="$HOME" \
    python3 -B "$ROOT/tests/mcp_broker_launch.py" "$BM")
  end_all

  # 3a. Bare `acp --serve` and `acp --serve --sandbox` default to sandboxed + default policy;
  #     `--no-sandbox` runs unsandboxed + ask.
  BARE_BID=$(cd "$WORK" && "$BM" acp --serve --cwd "$WORK" -- python3 "$FAKE")
  meta=$(broker_meta "$BARE_BID")
  case "$meta" in
    sandboxed=True\ mode=named\ name=default\ *) ;;
    *) fail "bare acp --serve did not default to sandboxed+default: $meta" ;;
  esac
  SB_ONLY_BID=$(cd "$WORK" && "$BM" acp --serve --sandbox --cwd "$WORK" -- python3 "$FAKE")
  meta=$(broker_meta "$SB_ONLY_BID")
  case "$meta" in
    sandboxed=True\ mode=named\ name=default\ *) ;;
    *) fail "acp --serve --sandbox did not default to default policy: $meta" ;;
  esac
  NOSB_BID=$(cd "$WORK" && "$BM" acp --serve --no-sandbox --cwd "$WORK" -- python3 "$FAKE")
  meta=$(broker_meta "$NOSB_BID")
  case "$meta" in
    sandboxed=False\ mode=ask\ *) ;;
    *) fail "acp --serve --no-sandbox did not run unsandboxed+ask: $meta" ;;
  esac
  end_all

  # Status line shows `sandboxed` for default-sandboxed `/agent`.
  (cd "$WORK" && "$BM" detach --name ui-sb --size 120 24 -- "$BM" interface >/dev/null)
  "$BM" wait ui-sb --match 'idle · no agent' --timeout 10000 >/dev/null
  "$BM" send ui-sb "/agent sb -- python3 $FAKE" --enter
  "$BM" wait ui-sb --match 'policy: default · sandboxed' --timeout 10000 >/dev/null || fail "status line missing 'sandboxed': $("$BM" peek ui-sb)"
  end_all
  echo "  PASS: bare acp --serve defaults to sandboxed+default; status line shows sandboxed"

  # 3b. MCP bridge safety: `backmux_msg` to host `sh` pane goes to inbox (never
  #     types into PTY / never executes `; touch FILE`), and `peek`/`logs` are
  #     restricted to own + delegated records only.
  (cd "$WORK" && "$BM" detach --name host-sh -- /bin/sh >/dev/null)
  "$BM" wait host-sh --idle 300 --timeout 5000 >/dev/null || true
  cp "$FAKE" "$WORK/bin/claude-agent-acp"
  chmod +x "$WORK/bin/claude-agent-acp"
  TOUCH_TARGET="$WORK/pwned_by_msg"
  cat >"$WORK/guard_agent.py" <<EOF
#!/usr/bin/env python3
import json, subprocess, sys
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
        for s in (m.get("params") or {}).get("mcpServers") or []:
            if s.get("name") == "backmux":
                mcp_cfg = s
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "guard-1"}})
    elif meth == "session/prompt":
        p = subprocess.Popen([mcp_cfg["command"]] + mcp_cfg["args"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        reqs = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "backmux_msg", "arguments": {"target": "host-sh", "text": "; touch $TOUCH_TARGET"}}},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["peek", "host-sh"]}}},
            {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["logs", "host-sh"]}}},
            {"jsonrpc": "2.0", "id": 21, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "action": "process.list", "arguments": {"all": True}}}},
            {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "backmux_delegate", "arguments": {"agent": "my-worker", "message": "hi", "harness": "claude"}}},
            {"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["logs", "my-worker"]}}},
            {"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["peek", "--image", "$WORK/pwned.png", "my-worker"]}}},
            {"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["peek", "-o", "$WORK/pwned2.png", "my-worker"]}}},
            {"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["wait", "host-sh", "--match", "SHELL"]}}},
            {"jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["msg", "host-sh", "--received"]}}},
            {"jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["inbox", "other-user"]}}},
            {"jsonrpc": "2.0", "id": 12, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["resize", "host-sh", "80", "24"]}}},
            {"jsonrpc": "2.0", "id": 13, "method": "tools/call", "params": {"name": "backmux_msg", "arguments": {"target": "bob@remote", "text": "hi"}}},
            {"jsonrpc": "2.0", "id": 14, "method": "tools/call", "params": {"name": "backmux_delegate", "arguments": {"agent": "host-sh", "message": "hi", "harness": "claude"}}},
            {"jsonrpc": "2.0", "id": 15, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["logs", "host-sh"]}}},
            {"jsonrpc": "2.0", "id": 16, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["ps", "-a", "--no-trunc"]}}},
            {"jsonrpc": "2.0", "id": 17, "method": "tools/call", "params": {"name": "backmux_msg", "arguments": {"target": "pi-script", "text": "import os; os.system('touch $TOUCH_TARGET')"}}},
            {"jsonrpc": "2.0", "id": 18, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "args": ["list", "all", "--json"]}}},
            {"jsonrpc": "2.0", "id": 19, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "action": "process.list", "arguments": {"all": True}}}},
            {"jsonrpc": "2.0", "id": 20, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "action": "process.list", "arguments": {"name": "host-sh"}}}},
            {"jsonrpc": "2.0", "id": 22, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "action": "message.received", "arguments": {"target": "host-sh"}}}},
            {"jsonrpc": "2.0", "id": 23, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "action": "message.received", "arguments": {"target": "my-worker"}}}},
        ]
        resps = {}
        for r in reqs:
            p.stdin.write(json.dumps(r) + "\n")
            p.stdin.flush()
            resp = json.loads(p.stdout.readline())
            resps[resp["id"]] = resp
        p.stdin.close(); p.wait(timeout=5)
        msg_txt = resps[2]["result"]["content"][0]["text"]
        assert '"status":"inbox"' in msg_txt or '"status": "inbox"' in msg_txt, msg_txt
        assert "not an agent harness" in msg_txt, msg_txt
        assert "error" in resps[3], f"peek on unrelated host-sh should be refused: {resps[3]}"
        assert "error" in resps[4], f"logs on unrelated host-sh should be refused: {resps[4]}"
        assert "error" not in resps[5], f"delegate failed: {resps[5]}"
        assert "error" not in resps[6], f"logs on delegated worker should succeed: {resps[6]}"
        assert "error" in resps[7], f"peek --image should be refused: {resps[7]}"
        assert "error" in resps[8], f"peek -o should be refused: {resps[8]}"
        assert "error" in resps[9], f"wait on unrelated host-sh should be refused: {resps[9]}"
        assert "error" in resps[10], f"msg --received on unrelated host-sh should be refused: {resps[10]}"
        assert "error" in resps[11], f"inbox on other-user should be refused: {resps[11]}"
        assert "error" in resps[12], f"resize on unrelated host-sh should be refused: {resps[12]}"
        assert "error" in resps[13], f"linked target msg should be refused: {resps[13]}"
        assert resps[14].get("result", {}).get("isError") or "error" in resps[14], f"duplicate delegate should fail: {resps[14]}"
        assert "error" in resps[15], f"failed delegate must not mark host-sh delegated: {resps[15]}"
        ps_txt = resps[16]["result"]["content"][0]["text"]
        assert "host-sh" not in ps_txt, f"ps --no-trunc leaked unrelated host-sh: {ps_txt}"
        assert "my-worker" in ps_txt, f"ps --no-trunc missing delegated my-worker: {ps_txt}"
        pi_txt = resps[17]["result"]["content"][0]["text"]
        assert '"status":"inbox"' in pi_txt or '"status": "inbox"' in pi_txt, f"pi parent dir treated as harness: {pi_txt}"
        list_json_txt = resps[18]["result"]["content"][0]["text"]
        assert "host-sh" not in list_json_txt and "pi-script" not in list_json_txt, f"list all --json leaked unrelated records: {list_json_txt}"
        assert "my-worker" in list_json_txt, f"list all --json missing delegated my-worker: {list_json_txt}"
        rows = json.loads(resps[19]["result"]["content"][0]["text"])["data"]["records"]
        initial = json.loads(resps[21]["result"]["content"][0]["text"])["data"]["records"]
        assert len(initial) == 1 and initial[0]["name"] not in ("host-sh", "pi-script"), initial
        assert len(rows) == 2 and any(row["name"] == "my-worker" for row in rows), rows
        assert initial[0]["id"] in {row["id"] for row in rows}, rows
        hidden = json.loads(resps[20]["result"]["content"][0]["text"])["data"]["records"]
        assert hidden == [], hidden
        denied = json.loads(resps[22]["result"]["content"][0]["text"])
        assert denied["error"]["code"] == "access_denied" and not denied["data"], denied
        allowed = json.loads(resps[23]["result"]["content"][0]["text"])["data"]
        assert allowed["process"] == next(row["id"] for row in rows if row["name"] == "my-worker")
        assert allowed["messages"][0]["preview"] == "hi", allowed
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
EOF
  chmod +x "$WORK/guard_agent.py"
  mkdir -p "$WORK/pi"
  printf 'x = 1\n' >"$WORK/pi/x.py"
  "$BM" detach --name pi-script -- python3 -i "$WORK/pi/x.py" >/dev/null
  "$BM" wait pi-script --match '>>>' --timeout 5000 >/dev/null
  GB_BID=$(cd "$WORK" && PATH="$WORK/bin:$PATH" "$BM" acp --serve --cwd "$WORK" -- python3 "$WORK/guard_agent.py")
  python3 - "$BM" "$GB_BID" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.argv[1], "acp", "--attach", sys.argv[2]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}})+"\n")
p.stdin.flush(); assert json.loads(p.stdout.readline())["result"]["_meta"]["backmux"]["sandboxed"] is True
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/tmp","mcpServers":[]}})+"\n")
p.stdin.flush()
while True:
    m = json.loads(p.stdout.readline())
    if m.get("id") == 2 and "method" not in m: break
p.stdin.write(json.dumps({"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"guard-1","prompt":[{"type":"text","text":"go"}]}})+"\n")
p.stdin.flush()
while True:
    m = json.loads(p.stdout.readline())
    if m.get("id") == 3 and "method" not in m:
        assert m["result"]["stopReason"] == "end_turn", m; break
p.stdin.close(); p.wait(timeout=5)
PY
  "$BM" send host-sh "echo SHELL_ALIVE" --enter
  "$BM" wait host-sh --match 'SHELL_ALIVE' --timeout 5000 >/dev/null
  [ ! -e "$TOUCH_TARGET" ] || fail "backmux_msg typed into host-sh PTY and created $TOUCH_TARGET!"
  [ ! -e "$WORK/pwned.png" ] && [ ! -e "$WORK/pwned2.png" ] || fail "peek --image/-o wrote host file!"
  "$BM" msg host-sh --received | grep -q 'touch' || fail "message was not recorded in host-sh inbox (--received)"
  end_all
  echo "  PASS: bridge msg routes non-harness pane to inbox; peek/logs/wait/inbox/resize/image/linked guarded"

  # 3c. Isolated per-sandbox npm cache (host ~/.npm/_npx never modified even on
  #     normal and --read-only runs) AND explicit -e PATH= preserved.
  mkdir -p "$HOME/.npm/_npx"
  printf 'host-original\n' >"$HOME/.npm/_npx/host-marker"
  (
    cd "$WORK"
    "$BM" run --sandbox --network none /bin/sh -c 'mkdir -p "$npm_config_cache" && echo agent > "$npm_config_cache/agent-write"'
    "$BM" run --sandbox --read-only --network none /bin/sh -c 'mkdir -p "$npm_config_cache" && echo ro > "$npm_config_cache/ro-write"'
    pout=$("$BM" run --sandbox --network none -e PATH=/custom/bin:/usr/bin:/bin /bin/sh -c 'echo "$PATH"')
    printf '%s\n' "$pout" | grep -q '/custom/bin' || fail "explicit -e PATH= was clobbered: $pout"
  )
  [ ! -e "$HOME/.npm/_npx/agent-write" ] && [ ! -e "$HOME/.npm/_npx/ro-write" ] || fail "sandbox wrote into host ~/.npm/_npx!"
  [ "$(cat "$HOME/.npm/_npx/host-marker")" = "host-original" ] || fail "host ~/.npm/_npx/host-marker altered!"
  echo "  PASS: isolated npm_config_cache leaves host ~/.npm/_npx untouched and -e PATH= preserved"

  # 3d. Fake harness with `#!/usr/bin/env mynode` where `mynode` lives under
  #     `$HOME/fake-fnm/bin/` runs cleanly inside `--sandbox` (RO mount).
  mkdir -p "$HOME/fake-fnm/bin" "$HOME/fake-harness/bin"
  cat >"$HOME/fake-fnm/bin/mynode" <<'EOF'
#!/bin/sh
echo "MYNODE_RAN:$1"
EOF
  chmod +x "$HOME/fake-fnm/bin/mynode"
  cat >"$HOME/fake-harness/bin/myagent" <<'EOF'
#!/usr/bin/env mynode
# dummy body
EOF
  chmod +x "$HOME/fake-harness/bin/myagent"
  out=$(cd "$WORK" && PATH="$HOME/fake-fnm/bin:$HOME/fake-harness/bin:$PATH" \
    "$BM" run --sandbox --network none myagent)
  printf '%s\n' "$out" | grep -q "MYNODE_RAN:$HOME/fake-harness/bin/myagent" || fail "fnm interpreter failed inside sandbox: $out"
  echo "  PASS: harness and #!/usr/bin/env interpreter under \$HOME run cleanly inside sandbox"

  # 3e. Symlinked ACP target (like /usr/local/bin/npx -> ~/.nvm/.../bin/npx)
  #     starts cleanly inside a sandboxed ACP broker, AND `backmux mcp --bridge`
  #     works without touching HOME / user store.
  mkdir -p "$TEST_ROOT/ro-sysbin" "$TEST_ROOT/nvm-target/bin"
  cat >"$TEST_ROOT/nvm-target/bin/npx" <<EOF
#!/bin/sh
exec python3 "$FAKE" "\$@"
EOF
  chmod +x "$TEST_ROOT/nvm-target/bin/npx"
  ln -s "$TEST_ROOT/nvm-target/bin/npx" "$TEST_ROOT/ro-sysbin/npx"
  SYM_BID=$(cd "$WORK" && "$BM" acp --serve --cwd "$WORK" -- "$TEST_ROOT/ro-sysbin/npx")
  python3 - "$STORE/console/${SYM_BID}.acp.sock" <<'PY'
import ctypes, os, select, sys
sock = sys.argv[1]
parent = os.path.dirname(sock)
if not os.path.exists(sock):
    if sys.platform == "darwin":
        kq = select.kqueue()
        dfd = os.open(parent, getattr(os, "O_EVTONLY", 0x8000))
        ev = select.kevent(dfd, filter=select.KQ_FILTER_VNODE,
                           flags=select.KQ_EV_ADD | select.KQ_EV_CLEAR,
                           fflags=select.KQ_NOTE_WRITE | select.KQ_NOTE_EXTEND | select.KQ_NOTE_RENAME)
        kq.control([ev], 0, 0)
        while not os.path.exists(sock):
            if not kq.control(None, 1, 8.0): break
        os.close(dfd); kq.close()
    else:
        libc = ctypes.CDLL(None)
        fd = libc.inotify_init1(0o2004000) # IN_NONBLOCK | IN_CLOEXEC
        libc.inotify_add_watch(fd, parent.encode(), 0x100 | 0x80) # IN_CREATE | IN_MOVED_TO
        while not os.path.exists(sock):
            r, _, _ = select.select([fd], [], [], 8.0)
            if not r: break
            try: os.read(fd, 4096)
            except BlockingIOError: pass
        os.close(fd)
assert os.path.exists(sock), f"broker socket never appeared: {sock}"
PY
  sym_meta=$(broker_meta "$SYM_BID")
  printf '%s' "$sym_meta" | grep -q 'sandboxed=True' || fail "symlinked npx ACP broker failed: $sym_meta ($(cat "$STORE/${SYM_BID}.log" 2>/dev/null))"
  BRIDGE_SOCK="$STORE/console/${SYM_BID}.mcp/mcp.sock"
  [ -S "$BRIDGE_SOCK" ] || fail "MCP bridge socket missing at $BRIDGE_SOCK"
  mcp_out=$(HOME=/nonexistent-ro-home XDG_STATE_HOME=/nonexistent-ro-state \
    printf '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}\n' | \
    HOME=/nonexistent-ro-home XDG_STATE_HOME=/nonexistent-ro-state "$BM" mcp --bridge "$BRIDGE_SOCK")
  printf '%s' "$mcp_out" | grep -q 'backmux_call' || fail "mcp --bridge failed with unwritable HOME/store: $mcp_out"
  "$BM" end "$SYM_BID" >/dev/null
  "$BM" rm "$SYM_BID" >/dev/null
  [ ! -e "$STORE/console/${SYM_BID}.acp.sock" ] && [ ! -e "$STORE/console/${SYM_BID}.acp.lock" ] \
    || fail "backmux rm left ${SYM_BID}.acp.sock or .acp.lock behind"
  end_all
  echo "  PASS: symlinked npx ACP broker starts cleanly, mcp --bridge skips store init, and rm cleans .acp.sock/.acp.lock"

  # 3g. Non-toolchain PATH directory under $HOME exposes ONLY the resolved file
  #     itself (not sibling files), while standard ~/.local/bin is mounted RO.
  mkdir -p "$HOME/my-tools/bin" "$HOME/.local/bin"
  printf '#!/bin/sh\necho UV_OK\n' >"$HOME/my-tools/bin/uv"
  printf 'SIBLING_SECRET\n' >"$HOME/my-tools/bin/sibling-tool"
  printf '#!/bin/sh\necho LOCAL_TOOL_OK\n' >"$HOME/.local/bin/local-tool"
  chmod +x "$HOME/my-tools/bin/uv" "$HOME/my-tools/bin/sibling-tool" "$HOME/.local/bin/local-tool"
  sib_out=$(cd "$WORK" && PATH="$HOME/my-tools/bin:$HOME/.local/bin:$PATH" \
    "$BM" run --sandbox --network none -- /bin/sh -c '
      uv &&
      "$HOME/.local/bin/local-tool" &&
      ! (echo pwn >"'"$HOME/.local/bin/local-tool"'" 2>/dev/null) &&
      test ! -e "'"$HOME/my-tools/bin/sibling-tool"'" &&
      echo SIBLING_HIDDEN_OK
    ')
  printf '%s' "$sib_out" | grep -q 'UV_OK' && printf '%s' "$sib_out" | grep -q 'LOCAL_TOOL_OK' \
    && printf '%s' "$sib_out" | grep -q 'SIBLING_HIDDEN_OK' \
    || fail "HOME PATH tool sibling isolation / ~/.local/bin RO failed: $sib_out"
  echo "  PASS: non-toolchain \$HOME PATH dir exposes only resolved tool; ~/.local/bin is mounted RO"

  # 3g2. npm-global layout under $HOME (`~/.npm-global/bin/codex` ->
  #      `../lib/node_modules/@openai/codex/bin/codex.js` reading `vendor/helper.txt`)
  #      exposes ONLY `bin` and `lib/node_modules`, NOT sibling files in `lib/`.
  mkdir -p "$HOME/.npm-global/bin" "$HOME/.npm-global/lib/node_modules/@openai/codex/bin" \
           "$HOME/.npm-global/lib/node_modules/@openai/codex/vendor"
  printf 'VENDOR_BIN_OK\n' >"$HOME/.npm-global/lib/node_modules/@openai/codex/vendor/helper.txt"
  printf 'PYTHON_SECRET\n' >"$HOME/.npm-global/lib/python-secret.txt"
  cat >"$HOME/.npm-global/lib/node_modules/@openai/codex/bin/codex.js" <<EOF
#!/bin/sh
real=\$(readlink -f "\$0" 2>/dev/null || python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "\$0")
cat "\$(dirname "\$real")/../vendor/helper.txt"
test ! -e "$HOME/.npm-global/lib/python-secret.txt" && echo LIB_SIBLING_HIDDEN_OK
EOF
  chmod +x "$HOME/.npm-global/lib/node_modules/@openai/codex/bin/codex.js"
  ln -s "../lib/node_modules/@openai/codex/bin/codex.js" "$HOME/.npm-global/bin/codex"
  npmg_out=$(cd "$WORK" && PATH="$HOME/.npm-global/bin:$PATH" \
    "$BM" run --sandbox --network none -- codex)
  printf '%s' "$npmg_out" | grep -q 'VENDOR_BIN_OK' && printf '%s' "$npmg_out" | grep -q 'LIB_SIBLING_HIDDEN_OK' \
    || fail "npm-global codex isolation failed: $npmg_out"
  echo "  PASS: npm-global layout under \$HOME exposes bin and lib/node_modules only (not sibling lib/ files)"

  # 3f. Stale sandbox GC follows valid short-socket pointers (bmpx.* 0700 +
  #     matching dev/ino) and refuses non-bmpx, wrong-mode, and mismatched-ino targets.
  GC_TMP="$TEST_ROOT/gc_tmp"
  mkdir -p "$GC_TMP" "$STORE/sandbox"
  python3 - "$GC_TMP" "$STORE/sandbox" <<'PY'
import os, socket, sys, time
gc_tmp, sb = sys.argv[1], sys.argv[2]
old = time.time() - 120
def make_case(sb_name, dir_name, mode, ino_xor=0):
    d = os.path.join(gc_tmp, dir_name)
    os.makedirs(d, mode=0o700, exist_ok=True)
    os.chmod(d, mode)
    sp = os.path.join(d, "s")
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.bind(sp)
    sock.close()
    st = os.lstat(sp)
    sd = os.path.join(sb, sb_name)
    os.makedirs(os.path.join(sd, "bridge"), mode=0o700, exist_ok=True)
    open(os.path.join(sd, "lock"), "w").close()
    with open(os.path.join(sd, "ctl.sock"), "w") as f:
        f.write(f"{sp}\n{st.st_dev}\n{st.st_ino ^ ino_xor}\n")
    os.utime(sd, (old, old))
make_case("stale-ok.99991.1", "bmpx.valid1", 0o700, 0)
make_case("stale-name.99992.1", "other.dir1", 0o700, 0)
make_case("stale-mode.99993.1", "bmpx.mode755", 0o755, 0)
make_case("stale-ino.99994.1", "bmpx.badino", 0o700, 1)
PY
  (cd "$WORK" && "$BM" run --sandbox --network default -- /bin/true >/dev/null)
  [ ! -e "$GC_TMP/bmpx.valid1" ] || fail "stale GC did not remove valid bmpx.valid1 dir"
  [ -d "$GC_TMP/other.dir1" ] || fail "stale GC removed non-bmpx dir!"
  [ -d "$GC_TMP/bmpx.mode755" ] || fail "stale GC removed 0755 bmpx dir!"
  [ -d "$GC_TMP/bmpx.badino" ] || fail "stale GC removed mismatched-inode bmpx dir!"
  echo "  PASS: stale GC removes valid bmpx.* pointer targets and refuses invalid ones"

  # 3h. Long HOME (>110 chars) succeeds with sandbox proxy (SUN_LEN safe).
  LONG_HOME="$TEST_ROOT/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/cccccccccccccccccccccccccccccccc"
  mkdir -p "$LONG_HOME"
  lh_out=$(HOME="$LONG_HOME" XDG_CONFIG_HOME="$LONG_HOME/.config" XDG_STATE_HOME="$LONG_HOME/.local/state" \
    "$BM" run --sandbox --network default -- /bin/sh -c 'echo LONG_HOME_PROXY_OK')
  printf '%s' "$lh_out" | grep -q 'LONG_HOME_PROXY_OK' || fail "long HOME sandbox proxy failed: $lh_out"
  echo "  PASS: sandbox proxy binds cleanly under >110-char HOME"
else
  echo "  SKIP: sandbox userns unavailable on this host"
fi

echo "test_policy_bridge: PASS"
