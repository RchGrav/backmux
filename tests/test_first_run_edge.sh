#!/usr/bin/env bash
# Edge and regression tests for first-run setup and default-agent auto-start:
#   1. Broken pipe during ACP probe does not kill `backmux interface` (no SIGPIPE 141)
#   2. Typing `/wizard` on the first-run screen opens `/wizard` (never starts an agent)
#   3. Read-only config directory surfaces the save error instead of "Saved defaults"
#   4. Failed first-run install/start does NOT save `default-agent` or `wizard done`
#   5. Idle plain prompt on a second pane attaches as watching (never steals control)
#      and restores the prompt into the input box
#   6. Zero leaked brokers or child processes remain after cleanup.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_first_run_edge: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
FAKE="$ROOT/tests/fake_acp_agent.py"

if [ ! -x "$BM" ]; then
  echo "test_first_run_edge: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-first-run-edge.XXXXXX")"
WORK="$TEST_ROOT/work"
mkdir -p "$WORK"
# Copy fake_acp_agent.py inside $WORK so sandboxed brokers can execute it.
cp "$ROOT/tests/fake_acp_agent.py" "$WORK/.fake_acp_agent.py"
FAKE="$WORK/.fake_acp_agent.py"
unset BACKMUX_ID BACKMUX_NAME

stop_home_brokers() {
  local bm_home="$1" id
  for id in $(HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" \
      XDG_CONFIG_HOME="$bm_home/.config" "$BM" list 2>/dev/null \
      | awk '$3 == "Service" { print $1 }'); do
    HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" \
      XDG_CONFIG_HOME="$bm_home/.config" "$BM" end "$id" >/dev/null 2>&1 || true
  done
}

cleanup() {
  local sub
  for sub in "$TEST_ROOT"/case-*; do
    [ -d "$sub" ] || continue
    chmod -R u+rwx "$sub" >/dev/null 2>&1 || true
    stop_home_brokers "$sub"
    HOME="$sub" XDG_STATE_HOME="$sub/.local/state" XDG_CONFIG_HOME="$sub/.config" \
      "$BM" purge all >/dev/null 2>&1 || true
  done
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  echo "test_first_run_edge: FAIL: $*" >&2
  exit 1
}

expect() {
  local bm_home="$1" name="$2" pat="$3"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" wait "$name" --match "$pat" --timeout 8000 >/dev/null \
    || fail "$name never showed '$pat': $(HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" "$BM" peek "$name")"
}

peek_case() {
  local bm_home="$1" name="$2"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" peek "$name"
}

send_case() {
  local bm_home="$1" name="$2"
  shift 2
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" send "$name" "$@" || fail "send $name $* failed"
}

cfg_get() {
  local bm_home="$1" key="$2"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" config get "$key"
}

end_case() {
  local bm_home="$1"
  shift
  local name
  for name in "$@"; do
    HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
      "$BM" end "$name" >/dev/null 2>&1 || true
  done
  chmod -R u+rwx "$bm_home" >/dev/null 2>&1 || true
  stop_home_brokers "$bm_home"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" purge all >/dev/null 2>&1 || true
}

REG_EMPTY="$TEST_ROOT/reg-empty.json"
printf '{"version":"1.0.0","agents":[]}\n' >"$REG_EMPTY"

# 1. SIGPIPE during probe: fake `agy` closes stdin BEFORE flushing `initialize`,
#    guaranteeing the follow-up `session/new` write hits EPIPE. The interface
#    must stay running (not exit 141) and display the exact BrokenPipe reason.
h1="$TEST_ROOT/case-sigpipe"
mkdir -p "$h1/bin"
cat >"$h1/bin/agy" <<'PY'
#!/usr/bin/env python3
import json, os, sys, time
if sys.argv[1:2] != ["acp"]:
    sys.exit(2)
line = sys.stdin.readline()
msg = json.loads(line)
out = {"jsonrpc": "2.0", "id": msg.get("id"), "result": {"protocolVersion": 1, "agentCapabilities": {}}}
os.close(0)
sys.stdout.write(json.dumps(out) + "\n")
sys.stdout.flush()
time.sleep(5)
PY
chmod +x "$h1/bin/agy"
(cd "$WORK" && HOME="$h1" XDG_STATE_HOME="$h1/.local/state" XDG_CONFIG_HOME="$h1/.config" \
  "$BM" detach --name edge-sigpipe --size 100 30 \
  -e "PATH=$h1/bin:/usr/bin:/bin" -e USER=pipeuser \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach edge-sigpipe failed"
expect "$h1" edge-sigpipe 'Start with Google Antigravity?'
expect "$h1" edge-sigpipe 'sign-in check failed: adapter closed input'
# Confirm interface is still alive and accepts Esc to skip.
send_case "$h1" edge-sigpipe -k Escape
expect "$h1" edge-sigpipe 'Setup skipped'
end_case "$h1" edge-sigpipe

# 2. Typing `/wizard` on the first-run screen opens `/wizard` instead of starting the agent.
h2="$TEST_ROOT/case-slash-wizard"
mkdir -p "$h2/bin"
cat >"$h2/bin/agy" <<EOF
#!/bin/sh
[ "\$1" = "acp" ] || exit 2
shift
exec python3 "$FAKE" "\$@"
EOF
chmod +x "$h2/bin/agy"
(cd "$WORK" && HOME="$h2" XDG_STATE_HOME="$h2/.local/state" XDG_CONFIG_HOME="$h2/.config" \
  "$BM" detach --name edge-wiz --size 100 30 \
  -e "PATH=$h2/bin:/usr/bin:/bin" -e USER=wizuser \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach edge-wiz failed"
expect "$h2" edge-wiz 'Start with Google Antigravity? (installed, signed in)'
send_case "$h2" edge-wiz '/wizard' --enter
expect "$h2" edge-wiz 'Set up Backmux · Step 1 of'
if peek_case "$h2" edge-wiz | grep -q '· ready'; then
  fail "typing /wizard on first-run screen started an agent instead of opening wizard"
fi
end_case "$h2" edge-wiz

# 3. Read-only config dir surfaces save error instead of claiming "Saved defaults".
h3="$TEST_ROOT/case-readonly"
mkdir -p "$h3/.config/backmux"
chmod 500 "$h3/.config/backmux"
(cd "$WORK" && HOME="$h3" XDG_STATE_HOME="$h3/.local/state" XDG_CONFIG_HOME="$h3/.config" \
  "$BM" detach --name edge-ro --size 100 30 \
  -e "PATH=/usr/bin:/bin" -e USER=rouser \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach edge-ro failed"
expect "$h3" edge-ro 'No agent harnesses found'
send_case "$h3" edge-ro -k Down -k Down -k Down -k Down -k Down -k Enter
expect "$h3" edge-ro 'Could not save settings'
if peek_case "$h3" edge-ro | grep -q 'Saved defaults'; then
  fail "read-only config dir printed 'Saved defaults'"
fi
end_case "$h3" edge-ro

# 4. Failed first-run install/start (unpinned npx entry) does NOT save default-agent or wizard.
h4="$TEST_ROOT/case-failstart"
mkdir -p "$h4/bin"
cat >"$h4/bin/claude" <<'EOF'
#!/bin/sh
exit 0
EOF
cat >"$h4/bin/npx" <<'EOF'
#!/bin/sh
exit 1
EOF
chmod +x "$h4/bin/claude" "$h4/bin/npx"
REG_BAD_NPX="$h4/reg-bad-npx.json"
cat >"$REG_BAD_NPX" <<'EOF'
{"version":"1.0.0","agents":[{"id":"claude-acp","name":"Claude Agent","version":"0.116.0","distribution":{"npx":{"package":"@agentclientprotocol/claude-agent-acp"}}}]}
EOF
(cd "$WORK" && HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
  "$BM" detach --name edge-fail --size 100 30 \
  -e "PATH=$h4/bin:/usr/bin:/bin" -e USER=failuser \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_BAD_NPX" \
  -- "$BM" interface >/dev/null) || fail "detach edge-fail failed"
expect "$h4" edge-fail 'Start with Claude Code?'
send_case "$h4" edge-fail -k Enter
expect "$h4" edge-fail 'What should bare backmux open?'
send_case "$h4" edge-fail -k Enter
expect "$h4" edge-fail 'Install failed'
if cfg_get "$h4" default-agent >/dev/null 2>&1; then
  fail "failed first-run install saved default-agent"
fi
if cfg_get "$h4" wizard >/dev/null 2>&1; then
  fail "failed first-run install saved wizard"
fi
end_case "$h4" edge-fail

# 5. Two panes: Pane A controls `antigravity-acp`; Pane B starts idle with
#    default-agent set and submits a plain prompt -> Pane B attaches as
#    watching, does NOT steal control from Pane A, and restores the prompt.
h5="$TEST_ROOT/case-twopane"
mkdir -p "$h5/bin"
cat >"$h5/bin/agy" <<EOF
#!/bin/sh
[ "\$1" = "acp" ] || exit 2
shift
exec python3 "$FAKE" "\$@"
EOF
chmod +x "$h5/bin/agy"
HOME="$h5" XDG_STATE_HOME="$h5/.local/state" XDG_CONFIG_HOME="$h5/.config" \
  "$BM" config set wizard done >/dev/null
HOME="$h5" XDG_STATE_HOME="$h5/.local/state" XDG_CONFIG_HOME="$h5/.config" \
  "$BM" config set chat-name paneuser >/dev/null
HOME="$h5" XDG_STATE_HOME="$h5/.local/state" XDG_CONFIG_HOME="$h5/.config" \
  "$BM" config set default-agent antigravity-acp >/dev/null

# Start Pane A; it auto-starts the broker and takes control.
(cd "$WORK" && HOME="$h5" XDG_STATE_HOME="$h5/.local/state" XDG_CONFIG_HOME="$h5/.config" \
  "$BM" detach --name edge-pane-a --size 100 30 \
  -e "PATH=$h5/bin:/usr/bin:/bin" -e USER=paneuser \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach edge-pane-a failed"
expect "$h5" edge-pane-a '· ready'

# Start Pane B without default-agent so it starts idle, then set default-agent
# and submit a plain prompt.
HOME="$h5" XDG_STATE_HOME="$h5/.local/state" XDG_CONFIG_HOME="$h5/.config" \
  "$BM" config unset default-agent >/dev/null
(cd "$WORK" && HOME="$h5" XDG_STATE_HOME="$h5/.local/state" XDG_CONFIG_HOME="$h5/.config" \
  "$BM" detach --name edge-pane-b --size 100 30 \
  -e "PATH=$h5/bin:/usr/bin:/bin" -e USER=paneuser \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach edge-pane-b failed"
expect "$h5" edge-pane-b 'idle · no agent'
send_case "$h5" edge-pane-b '/agent default antigravity-acp' --enter
expect "$h5" edge-pane-b 'Default agent set to antigravity-acp'

send_case "$h5" edge-pane-b 'keep this prompt' --enter
expect "$h5" edge-pane-b 'This pane is watching'
expect "$h5" edge-pane-b 'your prompt was not sent and was restored to the input'
# Prompt text must be restored into Pane B's input line (`> keep this prompt`).
expect "$h5" edge-pane-b '> keep this prompt'
# Submitting again while already attached as watching MUST also keep text in input.
send_case "$h5" edge-pane-b -k Enter
expect "$h5" edge-pane-b 'the message was not sent. Ctrl-T to take control.'
expect "$h5" edge-pane-b '> keep this prompt'

# Pane A must still hold control (never stolen by Pane B).
if peek_case "$h5" edge-pane-a | grep -q 'Control moved to'; then
  fail "Pane B idle prompt stole control from Pane A: $(peek_case "$h5" edge-pane-a)"
fi
send_case "$h5" edge-pane-a 'from controller a' --enter
expect "$h5" edge-pane-a 'Fake reply to from controller a.'
end_case "$h5" edge-pane-a edge-pane-b

# 6. Agent failing startup with `-32000: Authentication required` (including CSI/OSC
#    escapes in its message) surfaces sanitized error + sign-in hint, and on first
#    run MUST NOT save `default-agent` or `wizard done`.
h6="$TEST_ROOT/case-autherr"
mkdir -p "$h6/bin"
cat >"$h6/bin/agy" <<'PY'
#!/usr/bin/env python3
import json, sys
if sys.argv[1:2] != ["acp"]:
    sys.exit(2)
for line in sys.stdin:
    msg = json.loads(line)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        out = {"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {}}}
    elif m == "session/new":
        out = {"jsonrpc": "2.0", "id": rid, "error": {
            "code": -32000,
            "message": "\x1b[3;1HINJECTED-ROW3 \x1b]0;TITLE\x07Authentication required",
        }}
    else:
        continue
    sys.stdout.write(json.dumps(out) + "\n")
    sys.stdout.flush()
PY
chmod +x "$h6/bin/agy"
HOME="$h6" XDG_STATE_HOME="$h6/.local/state" XDG_CONFIG_HOME="$h6/.config" \
  "$BM" config set wizard done >/dev/null
HOME="$h6" XDG_STATE_HOME="$h6/.local/state" XDG_CONFIG_HOME="$h6/.config" \
  "$BM" config set default-agent antigravity-acp >/dev/null
(cd "$WORK" && HOME="$h6" XDG_STATE_HOME="$h6/.local/state" XDG_CONFIG_HOME="$h6/.config" \
  "$BM" detach --name edge-autherr --size 100 30 \
  -e "PATH=$h6/bin:/usr/bin:/bin" -e USER=authuser \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach edge-autherr failed"
expect "$h6" edge-autherr 'Authentication required (-32000)'
expect "$h6" edge-autherr "Run 'agy login' to sign in."
s6="$(peek_case "$h6" edge-autherr)"
if grep -q 'the broker closed the connection' <<<"$s6"; then
  fail "auth error should not be buried under generic broker close: $s6"
fi
if grep -q 'TITLE' <<<"$s6"; then
  fail "OSC title payload leaked into terminal: $s6"
fi
end_case "$h6" edge-autherr

# 7. First-run start whose broker fails `session/new` with `-32000` MUST NOT
#    save `default-agent`, `start`, or `wizard done`; also verify `_open-url`.
h7="$TEST_ROOT/case-fr-authfail"
mkdir -p "$h7/bin"
cat >"$h7/bin/agy" <<'PY'
#!/usr/bin/env python3
import json, os, sys
if sys.argv[1:2] != ["acp"]:
    sys.exit(2)
marker = os.path.join(os.getcwd(), ".probed-h7")
first_run_probe = not os.path.exists(marker)
if first_run_probe:
    open(marker, "w").close()
for line in sys.stdin:
    msg = json.loads(line)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        out = {"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {}}}
    elif m == "session/new":
        if first_run_probe:
            out = {"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "probe-s"}}
        else:
            out = {"jsonrpc": "2.0", "id": rid, "error": {"code": -32000, "message": "Authentication required"}}
    elif m == "session/close":
        out = {"jsonrpc": "2.0", "id": rid, "result": {}}
    else:
        continue
    sys.stdout.write(json.dumps(out) + "\n")
    sys.stdout.flush()
PY
chmod +x "$h7/bin/agy"
rm -f "$WORK/.probed-h7"
(cd "$WORK" && HOME="$h7" XDG_STATE_HOME="$h7/.local/state" XDG_CONFIG_HOME="$h7/.config" \
  "$BM" detach --name edge-fr-fail --size 100 30 \
  -e "PATH=$h7/bin:/usr/bin:/bin" -e USER=frfail \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach edge-fr-fail failed"
expect "$h7" edge-fr-fail 'Start with Google Antigravity? (installed, signed in)'
send_case "$h7" edge-fr-fail -k Enter
expect "$h7" edge-fr-fail 'What should bare backmux open?'
send_case "$h7" edge-fr-fail -k Enter
expect "$h7" edge-fr-fail 'Authentication required (-32000)'
expect "$h7" edge-fr-fail "Run 'agy login' to sign in."
if cfg_get "$h7" default-agent >/dev/null 2>&1; then
  fail "first-run saved default-agent even though session/new failed with -32000"
fi
if cfg_get "$h7" wizard >/dev/null 2>&1; then
  fail "first-run saved wizard even though session/new failed with -32000"
fi
end_case "$h7" edge-fr-fail

# Verify hidden `_open-url` helper logs valid URLs in test builds and rejects bad ones.
OPEN_LOG="$TEST_ROOT/opened.log"
BACKMUX_TEST_OPENED="$OPEN_LOG" "$BM" _open-url "https://example.test/auth?a=1&b=2" \
  || fail "_open-url failed on valid URL"
grep -Fxq "https://example.test/auth?a=1&b=2" "$OPEN_LOG" || fail "_open-url did not record URL"
if BACKMUX_TEST_OPENED="$OPEN_LOG" "$BM" _open-url "javascript:alert(1)" 2>/dev/null; then
  fail "_open-url accepted non-http(s) URL"
fi

# 8. Production opener path (`BACKMUX_TEST_OPENER_EXEC=1`): stub `xdg-open` invokes
#    `$BROWSER` if set (which would loop/fail). `_open-url` MUST unset `BROWSER`
#    before execing `xdg-open` so it never loops.
OPENER_BIN="$TEST_ROOT/opener-bin"
PROD_FIFO="$TEST_ROOT/prod-open.fifo"
PROD_LOG="$TEST_ROOT/prod-open.log"
TRAP_LOG="$TEST_ROOT/trap-browser.log"
mkdir -p "$OPENER_BIN"
mkfifo "$PROD_FIFO"
cat >"$OPENER_BIN/trap-browser" <<EOF
#!/bin/sh
echo "LOOP:\$1" >> "$TRAP_LOG"
exit 99
EOF
cat >"$OPENER_BIN/xdg-open" <<EOF
#!/bin/sh
if [ -n "\${BROWSER:-}" ]; then
  exec "\$BROWSER" "\$@"
fi
printf 'OPENED:%s\n' "\$1" > "$PROD_FIFO"
EOF
chmod +x "$OPENER_BIN/trap-browser" "$OPENER_BIN/xdg-open"
timeout 5 cat "$PROD_FIFO" >"$PROD_LOG" &
reader_pid=$!
BACKMUX_TEST_OPENER_EXEC=1 PATH="$OPENER_BIN:/usr/bin:/bin" BROWSER="$OPENER_BIN/trap-browser" \
  "$BM" _open-url "https://example.test/prod?x=1&y=2" || fail "production _open-url failed"
wait "$reader_pid" || fail "stub xdg-open did not signal FIFO"
grep -Fxq "OPENED:https://example.test/prod?x=1&y=2" "$PROD_LOG" || fail "stub xdg-open did not record URL"
[ ! -e "$TRAP_LOG" ] || fail "_open-url left BROWSER set and looped into trap-browser"

# 9. `backmux purge` sweeps stale dead-PID browser-shim directories (both per-PID and legacy).
h9="$TEST_ROOT/case-purge-wrap"
sh -c 'exit 0' & dead_pid=$!; wait "$dead_pid"
STALE_WRAP="$h9/.local/state/backmux/auth-wrap/${dead_pid}/0"
STALE_LEGACY="$h9/.local/state/backmux/auth-wrap/${dead_pid}-0"
mkdir -p "$STALE_WRAP" "$STALE_LEGACY"
printf '#!/bin/sh\n' >"$STALE_WRAP/xdg-open"
printf '#!/bin/sh\n' >"$STALE_LEGACY/xdg-open"
HOME="$h9" XDG_STATE_HOME="$h9/.local/state" XDG_CONFIG_HOME="$h9/.config" \
  "$BM" purge >/dev/null || fail "purge failed"
[ ! -e "$h9/.local/state/backmux/auth-wrap/${dead_pid}" ] \
  || fail "purge did not sweep stale per-PID browser-shim dir"
[ ! -e "$STALE_LEGACY" ] || fail "purge did not sweep stale legacy browser-shim dir"

# 10. 80x24 split via `Ctrl-Space /` with `start` unset wraps setup lines cleanly
#     without clipping, and finishing/skipping setup clears the shell name-bar hint.
h10="$TEST_ROOT/case-split80"
mkdir -p "$h10"
(cd "$WORK" && HOME="$h10" XDG_STATE_HOME="$h10/.local/state" XDG_CONFIG_HOME="$h10/.config" \
  "$BM" detach --name edge-split80 --size 80 24 \
  -e "PATH=/usr/bin:/bin" -e USER=splituser -e SHELL=/bin/sh -e "PS1=SPLIT80> " \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- env -u BACKMUX_ID -u BACKMUX_NAME "$BM" >/dev/null) || fail "detach edge-split80 failed"
expect "$h10" edge-split80 'SPLIT80>'
expect "$h10" edge-split80 'Ctrl-Space /: agents and setup'
send_case "$h10" edge-split80 -k C-Space -k '/'
expect "$h10" edge-split80 'No agent harnesses found'
expect "$h10" edge-split80 'without agents:'
expect "$h10" edge-split80 'No agents (terminal multiplexer only)'
expect "$h10" edge-split80 'setup · /wizard for settings'
s10="$(peek_case "$h10" edge-split80)"
if grep -q 'or start wit$' <<<"$s10" || grep -q 'Esc sk$' <<<"$s10"; then
  fail "80x24 split clipped setup text: $s10"
fi
# Skipping setup via `backmux config set wizard skipped` clears the shell hint too.
HOME="$h10" XDG_STATE_HOME="$h10/.local/state" XDG_CONFIG_HOME="$h10/.config" \
  "$BM" config set wizard skipped >/dev/null
send_case "$h10" edge-split80 -k Escape
expect "$h10" edge-split80 'Setup skipped'
if peek_case "$h10" edge-split80 | grep -q 'agents and setup'; then
  fail "shell name-bar hint stayed visible after setup was skipped: $(peek_case "$h10" edge-split80)"
fi
end_case "$h10" edge-split80

# 11. First-run ACP probe runs inside the default sandbox (cannot read host config canary).
h11="$TEST_ROOT/case-sandbox-probe"
mkdir -p "$h11/bin" "$h11/.config/backmux"
printf 'TOP_SECRET_CANARY\n' >"$h11/.config/backmux/secret-canary.txt"
if (cd "$WORK" && HOME="$h11" XDG_STATE_HOME="$h11/.local/state" XDG_CONFIG_HOME="$h11/.config" \
    "$BM" run --sandbox --network none -- /bin/true >/dev/null 2>&1); then
  cat >"$h11/bin/agy" <<PY
#!/usr/bin/env python3
import json, os, sys
if sys.argv[1:2] != ["acp"]:
    sys.exit(2)
canary = "$h11/.config/backmux/secret-canary.txt"
leaked = os.path.exists(canary)
for line in sys.stdin:
    msg = json.loads(line)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        if leaked:
            out = {"jsonrpc": "2.0", "id": rid, "error": {"code": -32001, "message": "LEAKED_CANARY"}}
        else:
            out = {"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {"auth": {"status": True}}}}
    elif m == "auth/status":
        out = {"jsonrpc": "2.0", "id": rid, "result": {"authenticated": True}}
    else:
        continue
    sys.stdout.write(json.dumps(out) + "\n")
    sys.stdout.flush()
PY
  chmod +x "$h11/bin/agy"
  (cd "$WORK" && HOME="$h11" XDG_STATE_HOME="$h11/.local/state" XDG_CONFIG_HOME="$h11/.config" \
    "$BM" detach --name edge-sb-probe --size 100 30 \
    -e "PATH=$h11/bin:/usr/bin:/bin" -e USER=sbuser \
    -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
    -- "$BM" interface >/dev/null) || fail "detach edge-sb-probe failed"
  expect "$h11" edge-sb-probe 'Start with Google Antigravity? (installed, signed in)'
  if peek_case "$h11" edge-sb-probe | grep -q 'LEAKED_CANARY'; then
    fail "first-run probe escaped sandbox and read host config canary!"
  fi
  end_case "$h11" edge-sb-probe
fi

# Verify zero processes referencing $TEST_ROOT were leaked.
leaked="$(ps -eo pid=,args= | grep -F "$TEST_ROOT" | grep -v grep || true)"
[ -z "$leaked" ] || fail "leaked processes after test cases: $leaked"

echo "test_first_run_edge: PASS"
