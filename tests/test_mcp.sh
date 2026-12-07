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
    {"id": 8, "method": "tools/call", "params": {"name": "peek", "arguments": {"argv": ["no-such-process"]}}},
    {"id": 9, "method": "no/such/method"},
]
text = ''.join(json.dumps(dict(jsonrpc="2.0", **c)) + '\n' for c in calls)
done = subprocess.run([sys.argv[1], 'mcp'], input=text.encode(), capture_output=True, timeout=60)
answers = {m['id']: m for m in map(json.loads, done.stdout.decode().splitlines())}
def text_of(i):
    return answers[i]['result']['content'][0]['text']
names = [t['name'] for t in answers[2]['result']['tools']]
print('answers', len(answers))
print('server', answers[1]['result']['serverInfo']['name'])
print('tools', all(n in names for n in ('ps', 'peek', 'help')), any(n in names for n in ('attach', 'shell', 'manager', 'top', 'mcp')))
print('ps', 'mcp1' in text_of(3), answers[3]['result']['isError'])
print('send', answers[4]['result']['isError'])
print('wait', answers[5]['result']['isError'])
print('timeout', answers[6]['result']['isError'], 'stopped after 500 ms' in text_of(6))
print('attach', answers[7]['error']['code'])
print('peek', answers[8]['result']['isError'], 'exit code' in text_of(8))
print('method', answers[9]['error']['code'])
PY
) || { echo "the MCP client failed: $out" >&2; return 1; }
  for want in 'answers 9' 'server backmux' 'tools True False' 'ps True False' 'send False' 'wait False' \
              'timeout True True' 'attach -32602' 'peek True True' 'method -32601'; do
    grep -qx "$want" <<<"$out" || { echo "backmux mcp: no \"$want\" in: $out" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" kill mcp1 >/dev/null 2>&1 || true
}

register_mcp_tests() {
  run_test "backmux mcp: the commands that need no terminal are tools; a call passes stdin, returns the output and exit code, and stops at timeout_ms" test_mcp_tools
}
