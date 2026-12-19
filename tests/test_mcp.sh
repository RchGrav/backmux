# backmux mcp (docs/linked-workspaces.md, section 13, rule 5): the CLI's
# commands that need no terminal, as MCP tools on standard input and
# output. Sourced by tests/test_backmux.sh, which calls register_mcp_tests.

# A client sends one JSON-RPC line for each request; each answer is checked.
test_mcp_tools() {
  local out want
  "$BACKMUX_TEST_BIN" detach --name mcp1 -- sh -c 'echo MCP1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait mcp1 --match MCP1-UP --timeout 5000 >/dev/null || return 1
  out=$(python3 - "$BACKMUX_TEST_BIN" <<'PY'
import json, subprocess, sys
calls = [
    {"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                                                  "clientInfo": {"name": "test", "version": "1"}}},
    {"method": "notifications/initialized"},
    {"id": 2, "method": "tools/list"},
    {"id": 3, "method": "tools/call", "params": {"name": "ps", "arguments": {}}},
    {"id": 4, "method": "tools/call", "params": {"name": "send", "arguments": {"argv": ["mcp1", "--stdin"], "stdin": "from-mcp"}}},
    {"id": 5, "method": "tools/call", "params": {"name": "wait", "arguments": {"argv": ["mcp1", "--match", "from-mcp", "--timeout", "5000"]}}},
    {"id": 6, "method": "tools/call", "params": {"name": "wait", "arguments": {"argv": ["mcp1", "--match", "NEVER-THERE"], "timeout_ms": 500}}},
    {"id": 7, "method": "tools/call", "params": {"name": "attach", "arguments": {"argv": ["mcp1"]}}},
    {"id": 8, "method": "tools/call", "params": {"name": "screenshot", "arguments": {"argv": ["no-such-process"]}}},
    {"id": 9, "method": "no/such/method"},
    {"id": 10, "method": "tools/call", "params": {"name": "msg", "arguments": {"argv": ["mcp1", "stale-client"]}}},
    {"id": 11, "method": "tools/call", "params": {"name": "msg", "arguments": {"argv": ["--as", "mcp1", "mcp1", "stale-client"]}}},
]
text = ''.join(json.dumps(dict(jsonrpc="2.0", **c)) + '\n' for c in calls)
done = subprocess.run([sys.argv[1], 'mcp'], input=text.encode(), capture_output=True, timeout=60)
answers = {m['id']: m for m in map(json.loads, done.stdout.decode().splitlines())}
def text_of(i):
    return answers[i]['result']['content'][0]['text']
names = [t['name'] for t in answers[2]['result']['tools']]
assert 'msg' not in names, names
for i in (10, 11):
    error = answers[i]['error']
    assert error['code'] == -32602 and 'backmux msg' in error['message'], error
    assert error['message'] in answers[1]['result']['instructions']
print('answers', len(answers))
print('server', answers[1]['result']['serverInfo']['name'])
print('tools', all(n in names for n in ('ps', 'screenshot', 'help')), any(n in names for n in ('attach', 'shell', 'interface', 'manager', 'top', 'mcp', 'acp', 'secret', 'vault')))
print('ps', 'mcp1' in text_of(3), answers[3]['result']['isError'])
print('send', answers[4]['result']['isError'])
print('wait', answers[5]['result']['isError'])
print('timeout', answers[6]['result']['isError'], 'stopped after 500 ms' in text_of(6))
print('attach', answers[7]['error']['code'])
print('screenshot', answers[8]['result']['isError'], 'exit code' in text_of(8))
print('method', answers[9]['error']['code'])
PY
) || { echo "the MCP client failed: $out" >&2; return 1; }
  for want in 'answers 11' 'server backmux' 'tools True False' 'ps True False' 'send False' 'wait False' \
              'timeout True True' 'attach -32602' 'screenshot True True' 'method -32601'; do
    grep -qx "$want" <<<"$out" || { echo "backmux mcp: no \"$want\" in: $out" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" kill mcp1 >/dev/null 2>&1 || true
}

# backmux help run via `backmux mcp` walks past `backmux mcp` to detect a
# harness ancestor (such as claude), serving agent help instead of the human
# overview, while still stopping at any other `backmux` process (a broker).
test_mcp_help_reader() {
  local dir="$TEST_ROOT/mcp-help" out
  mkdir -p "$dir/bin" || return 1
  cp "$BACKMUX_TEST_REAL_BIN" "$dir/bin/backmux" || return 1
  chmod 755 "$dir/bin/backmux" || return 1
  cat >"$dir/claude" <<'PY' || return 1
#!/usr/bin/env python3
import json, subprocess, sys
calls = [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize",
     "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "claude", "version": "1"}}},
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "help", "arguments": {}}},
]
inp = "".join(json.dumps(c) + "\n" for c in calls).encode()
done = subprocess.run([sys.argv[1], "mcp"], input=inp, capture_output=True, timeout=30)
for line in done.stdout.decode().splitlines():
    m = json.loads(line)
    if m.get("id") == 2:
        print(m["result"]["content"][0]["text"])
PY
  chmod 755 "$dir/claude" || return 1
  out=$(env -u BACKMUX_TEST_HELP_READER -u BACKMUX_ID -u BACKMUX_NAME "$dir/claude" "$dir/bin/backmux") || return 1
  [[ $out == *"outside Backmux"*"Orchestrating Agents"*"backmux monitor"* ]] || {
    echo "backmux mcp help under claude did not serve agent help: $out" >&2
    return 1
  }
  [[ $out != *"LAUNCH PROGRAMS"* ]] || {
    echo "backmux mcp help under claude served human overview: $out" >&2
    return 1
  }
  # Without a harness ancestor, `backmux mcp` calling help serves the person overview.
  cat >"$dir/plain" <<'PY' || return 1
#!/usr/bin/env python3
import json, subprocess, sys
calls = [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize",
     "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "plain", "version": "1"}}},
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "help", "arguments": {}}},
]
inp = "".join(json.dumps(c) + "\n" for c in calls).encode()
done = subprocess.run([sys.argv[1], "mcp"], input=inp, capture_output=True, timeout=30)
for line in done.stdout.decode().splitlines():
    m = json.loads(line)
    if m.get("id") == 2:
        print(m["result"]["content"][0]["text"])
PY
  chmod 755 "$dir/plain" || return 1
  # Run inside a brokered process named `backmux` so any harness above this shell is cut off at the broker.
  out=$(env -u BACKMUX_TEST_HELP_READER -u BACKMUX_ID -u BACKMUX_NAME "$dir/bin/backmux" run -- "$dir/plain" "$dir/bin/backmux") || return 1
  [[ $out == *"LAUNCH PROGRAMS"* && $out != *"Orchestrating Agents"* ]] || {
    echo "backmux mcp help inside plain broker did not serve person overview: $out" >&2
    return 1
  }
}

# backmux acp (section 13, rule 6): the harness runs on the remote machine
# in its home folder. initialize offers none of the editor's files or
# terminals, --cwd names the folder there in session/new, a message too
# long to look at passes as it came, and the harness's standard error and
# exit status come back. The machine is this one with a HOME of its own
# (link_setup in test_link.sh).
acp_steps() {
  local there="$TEST_ROOT/there" big rc
  cat >"$there/bin/fakeacp" <<'EOF' || return 1
#!/bin/sh
echo "harness-stderr $*" >&2
pwd >"$HOME/acp.pwd"
while IFS= read -r line; do printf 'got:%s\n' "$line"; done
exit 3
EOF
  chmod 755 "$there/bin/fakeacp" || return 1
  printf '%s\n' '{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true},"terminal":true}}}' \
    '{"jsonrpc":"2.0","id":1,"method":"session/new","params":{"cwd":"/editor/dir","mcpServers":[]}}' \
    '{"jsonrpc":"2.0","id":2,"method":"session/prompt","params":{"sessionId":"s","prompt":[{"type":"text","text":"/editor/dir"}]}}' >"$TEST_ROOT/in" || return 1
  big=$(head -c 1500000 /dev/zero | tr '\0' x)
  printf '{"jsonrpc":"2.0","id":3,"method":"session/new","params":{"cwd":"/editor/dir","pad":"%s"}}\n' "$big" >>"$TEST_ROOT/in" || return 1
  rc=0
  "$BACKMUX_TEST_BIN" acp --host there --cwd /there/proj -- fakeacp --experimental-acp <"$TEST_ROOT/in" >"$TEST_ROOT/out" 2>"$TEST_ROOT/err" || rc=$?
  [ "$rc" -eq 3 ] || { echo "the harness's exit status did not come back: $rc" >&2; cat "$TEST_ROOT/err" >&2; return 1; }
  grep -q 'harness-stderr --experimental-acp' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  [ "$(cat "$there/acp.pwd")" = "$there" ] || { echo "the harness did not start in the home folder there" >&2; return 1; }
  sed -n 1p "$TEST_ROOT/out" | grep -qF '"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}}}' ||
    { echo "initialize still offers the editor's files" >&2; head -c 300 "$TEST_ROOT/out" >&2; return 1; }
  sed -n 2p "$TEST_ROOT/out" | grep -qF '"params":{"cwd":"/there/proj","mcpServers":[]}' || { echo "--cwd did not name the folder there" >&2; return 1; }
  sed -n 3p "$TEST_ROOT/out" | grep -qF '"text":"/editor/dir"' || { echo "another message changed" >&2; return 1; }
  [ "$(sed -n 4p "$TEST_ROOT/out")" = "got:$(sed -n 4p "$TEST_ROOT/in")" ] || { echo "a long message did not pass as it came" >&2; return 1; }
  # without --cwd, the editor's folder; a machine with no entry here
  head -2 "$TEST_ROOT/in" | "$BACKMUX_TEST_BIN" acp --host there -- fakeacp >"$TEST_ROOT/out" 2>/dev/null || true
  grep -qF '"cwd":"/editor/dir"' "$TEST_ROOT/out" || { echo "without --cwd, the editor's folder changed" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" acp --host nosuch -- fakeacp </dev/null 2>"$TEST_ROOT/err"; then echo "acp ran on no machine" >&2; return 1; fi
  grep -q 'no remote machine is named nosuch' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" acp --host there --cwd rel -- fakeacp </dev/null 2>"$TEST_ROOT/err"; then echo "a relative --cwd was taken" >&2; return 1; fi
  grep -q 'absolute path' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
}

test_acp() {
  link_setup || return 1
  acp_steps
}

# Count voluntary switches in the MCP server during one request. Including
# process startup, the child command and sanitizer teardown obscures idle wakes.
test_mcp_call_waits_on_events() {
  [ "$(uname -s)" = Linux ] || skip "the test reads context switches from Linux procfs"
  "$BACKMUX_TEST_BIN" detach --name mcpev -- sh -c 'echo MCPEV-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait mcpev --match MCPEV-UP --timeout 5000 >/dev/null || return 1
  python3 - "$BACKMUX_TEST_BIN" <<'PY' || { "$BACKMUX_TEST_BIN" kill mcpev >/dev/null 2>&1; return 1; }
import json, subprocess, sys, time
from pathlib import Path

def switches(pid):
    fields = Path(f"/proc/{pid}/status").read_text().splitlines()
    return next(int(s.split()[1]) for s in fields if s.startswith("voluntary_ctxt_switches:"))

with subprocess.Popen([sys.argv[1], "mcp"], text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
    def request(method, params, ident=None):
        msg = dict(jsonrpc="2.0", method=method, params=params)
        if ident is not None:
            msg["id"] = ident
        print(json.dumps(msg), file=proc.stdin, flush=True)
        if ident is not None:
            response = json.loads(proc.stdout.readline())
            assert response["id"] == ident, response
            return response["result"]

    request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                           "clientInfo": {"name": "test", "version": "1"}}, 1)
    request("notifications/initialized", {})
    before = switches(proc.pid)
    start = time.monotonic()
    argv = ["mcpev", "--match", "NEVER-THERE", "--timeout", "2000"]
    result = request("tools/call", {"name": "wait", "arguments": {"argv": argv}}, 2)
    took = time.monotonic() - start
    count = switches(proc.pid) - before
    print(f"mcp: took={took:.2f}s switches={count}")
    assert result["isError"] and "exit code 7" in result["content"][0]["text"], result
    assert 1.5 <= took < 10 and count <= 20
    proc.stdin.close()
    assert proc.wait(timeout=5) == 0
PY
  "$BACKMUX_TEST_BIN" kill mcpev >/dev/null 2>&1 || true
}

# Run the driver and its Backmux children as the same user. The test
# creates files and checks the server's effective user ID.
run_mcp_script() {
  local script=$1
  shift
  as_user env -u XDG_CONFIG_HOME -u XDG_STATE_HOME TEST_ROOT="$TEST_ROOT" BACKMUX_ACTOR_HOME="$ACTOR_HOME" \
    python3 -B "$script" "$BACKMUX_TEST_REAL_BIN" "$@"
}

test_mcp_actions() {
  write_public_index_fixture abc12345cafe exited || return 1
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_actions.py"
}

test_mcp_launch_root() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  as_root env -u SUDO_USER -u SUDO_UID -u SUDO_GID -u XDG_CONFIG_HOME -u XDG_STATE_HOME \
    TEST_ROOT="$TEST_ROOT" BACKMUX_ACTOR_HOME="$ROOT_HOME" \
    python3 -B "$(dirname "${BASH_SOURCE[0]}")/mcp_launch_root.py" "$BACKMUX_TEST_REAL_BIN"
}

test_mcp_launch() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_launch.py"
}

test_mcp_record_launch() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_record_launch.py"
}

test_mcp_logs() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_logs.py"
}

test_mcp_inbox() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_inbox.py"
}

test_mcp_upstreams() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_upstreams.py"
}

test_mcp_remote_agent() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_remote_agent.py"
}

test_mcp_links() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_links.py"
}

test_mcp_machines() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_machines.py"
}

test_mcp_config() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_config.py"
}

test_mcp_layout_edit() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_layout_edit.py"
}

test_mcp_purge() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_purge.py"
}

test_mcp_top() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_top.py"
}

test_mcp_settings() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_settings.py"
}

test_mcp_retention() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_retention.py"
}

test_mcp_execution() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_execution.py"
}

test_mcp_terminal() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_terminal.py"
}

test_mcp_screenshot() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_screenshot.py"
}

test_mcp_feedback() {
  run_mcp_script "$(dirname "${BASH_SOURCE[0]}")/mcp_feedback.py"
}

register_mcp_tests() {
  run_test "Live pointer feedback preserves application input and tracks divider drags" test_mcp_feedback
  run_test "Agent captures show the cursor and mouse over the original cells" test_mcp_screenshot
  run_test "Local log reads and follows retain process identity and separate output streams" test_mcp_logs
  run_test "Outside sender inbox reads and monitors preserve message boundaries and cancellation" test_mcp_inbox
  run_test "Saved upstream registrations and broker discovery report their separate lifetimes" test_mcp_upstreams
  run_test "Remote agent deployment tracks stages and keeps login exits distinct from CLI errors" test_mcp_remote_agent
  run_test "Remote probes cancel before link publication and report connection state separately" test_mcp_links
  run_test "Machine registry actions share CLI state and separate cached probes from saved links" test_mcp_machines
  run_test "Configuration writes preserve concurrent settings and share MCP results with the CLI" test_mcp_config
  run_test "MCP layout changes report startup updates and file changes separately" test_mcp_layout_edit
  run_test "MCP purge reports partial cleanup and preserves receipts after cancellation" test_mcp_purge
  run_test "MCP top finds descendants launched by worker threads across process groups" test_mcp_top
  run_test "MCP Record Manager launches publish copied and retained executions" test_mcp_record_launch
  run_test "MCP launch settings preserve argument boundaries and match CLI validation" test_mcp_settings
  run_test "MCP retention matches the Record Manager across layout changes and purge" test_mcp_retention
  run_test "MCP root launch references retain the selected process store" test_mcp_launch_root
  run_test "MCP launch receipts identify the published execution through removal and recall" test_mcp_launch
  run_test "MCP terminal steps preserve input, screen counters, cancellation and final frames" test_mcp_terminal
  run_test "MCP exit waits keep the selected execution through rename, recall and automatic removal" test_mcp_execution
  run_test "MCP actions enforce session access and operate processes, terminals and ACP brokers" test_mcp_actions 2
  run_test "backmux acp: the harness runs on the remote machine; initialize offers none of the editor's files or terminals, --cwd names the folder there, the rest passes as it came, and the exit status comes back" test_acp
  run_test "backmux mcp directs messages to the CLI and runs other tools with input, output and timeouts" test_mcp_tools
  run_test "backmux mcp: help walks past backmux mcp to detect a harness ancestor and still stops at a broker" test_mcp_help_reader
  run_test "backmux mcp: a tool call waits on its command's output and exit, not a timer" test_mcp_call_waits_on_events
}
