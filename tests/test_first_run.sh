#!/usr/bin/env bash
# Offline integration test for first-run discovery, ACP sign-in probing,
# one-question start, signed-out sign-in handoff, none-installed short list,
# default-agent auto-start on first prompt, /agent installed CLI detection,
# and /wizard polish at both 80x24 and 120x40. Zero network access.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_first_run: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
FAKE="$ROOT/tests/fake_acp_agent.py"

if [ ! -x "$BM" ]; then
  echo "test_first_run: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-first-run-test.XXXXXX")"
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
      | awk 'NR > 1 && $1 != "" { print $1 }'); do
    HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" \
      XDG_CONFIG_HOME="$bm_home/.config" "$BM" end "$id" >/dev/null 2>&1 || true
    HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" \
      XDG_CONFIG_HOME="$bm_home/.config" "$BM" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
  done
  python3 - "$bm_home/.local/state/backmux/sandbox" <<'PY' >/dev/null
import fcntl, glob, os, signal, sys
signal.signal(signal.SIGALRM, lambda s, f: (_ for _ in ()).throw(TimeoutError()))
bad = False
for lp in glob.glob(os.path.join(sys.argv[1], "*", "lock")):
    folder = os.path.basename(os.path.dirname(lp))
    try: fd = os.open(lp, os.O_RDONLY)
    except OSError: continue
    try:
        signal.alarm(5); fcntl.flock(fd, fcntl.LOCK_EX)
    except TimeoutError:
        parts = folder.split(".")
        lpid = parts[1] if len(parts) >= 2 and parts[1].isdigit() else "unknown"
        sys.stderr.write(f"stop_home_brokers: timed out waiting for {lp} (launcher pid {lpid}, folder {folder})\n")
        bad = True
    except OSError: pass
    finally: signal.alarm(0); os.close(fd)
if bad: sys.exit(1)
PY
}

cleanup() {
  local sub rc=0
  for sub in "$TEST_ROOT"/case-*; do
    [ -d "$sub" ] || continue
    chmod -R u+rwx "$sub" >/dev/null 2>&1 || true
    stop_home_brokers "$sub" || rc=1
    HOME="$sub" XDG_STATE_HOME="$sub/.local/state" XDG_CONFIG_HOME="$sub/.config" \
      "$BM" purge all >/dev/null 2>&1 || true
  done
  rm -rf "$TEST_ROOT"
  [ "$rc" -eq 0 ] || exit 1
}
trap cleanup EXIT

fail() {
  echo "test_first_run: FAIL: $*" >&2
  exit 1
}

expect() {
  local bm_home="$1" name="$2" pat="$3"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" wait "$name" --match "$pat" --timeout 8000 >/dev/null \
    || fail "$name never showed '$pat': $(HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" "$BM" peek "$name")"
}

peek_case() {
  HOME="$1" XDG_STATE_HOME="$1/.local/state" XDG_CONFIG_HOME="$1/.config" "$BM" peek "$2"
}

send_case() {
  local bm_home="$1" name="$2"
  shift 2
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" send "$name" "$@" || fail "send $name $* failed"
}

cfg_get() { HOME="$1" XDG_STATE_HOME="$1/.local/state" XDG_CONFIG_HOME="$1/.config" "$BM" config get "$2"; }
pick_access() { expect "$1" "$2" 'Agent access'; send_case "$1" "$2" -k Enter; }
pick_default_access() { expect "$1" "$2" 'run by default?'; send_case "$1" "$2" -k Enter; }

end_case() {
  local bm_home="$1" name="$2"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" end "$name" >/dev/null 2>&1 || true
  stop_home_brokers "$bm_home"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" purge all >/dev/null 2>&1 || true
}

os_raw="$(uname -s | tr '[:upper:]' '[:lower:]')"
arch_raw="$(uname -m | tr '[:upper:]' '[:lower:]')"
case "$arch_raw" in
  amd64) arch_raw="x86_64" ;;
  arm64) arch_raw="aarch64" ;;
esac
PLAT="${os_raw}-${arch_raw}"

# Build a 17-agent offline registry fixture (5 built-ins + 12 extra agents) to
# verify that neither first-run nor /wizard renders a wall of registry names.
REG_BIG="$TEST_ROOT/registry-big.json"
python3 - "$REG_BIG" "$PLAT" <<'PY'
import json, sys
out, plat = sys.argv[1], sys.argv[2]
agents = [
    {"id": "claude-acp", "name": "Claude Agent", "version": "0.116.0",
     "distribution": {"binary": {plat: {"archive": "https://example.invalid/claude.tar.gz", "cmd": "./claude-agent-acp"}}}},
    {"id": "codex-acp", "name": "Codex", "version": "2.13.0",
     "distribution": {"binary": {plat: {"archive": "https://example.invalid/codex.tar.gz", "cmd": "./codex-acp"}}}},
    {"id": "antigravity-acp", "name": "Google Antigravity", "version": "1.5.2",
     "distribution": {"binary": {plat: {"archive": "https://example.invalid/agy.tar.gz", "cmd": "./agy"}}}},
    {"id": "gemini", "name": "Gemini CLI", "version": "0.73.0",
     "distribution": {"binary": {plat: {"archive": "https://example.invalid/gemini.tar.gz", "cmd": "./gemini"}}}},
    {"id": "opencode", "name": "OpenCode", "version": "2.5.0",
     "distribution": {"binary": {plat: {"archive": "https://example.invalid/opencode.tar.gz", "cmd": "./opencode"}}}},
]
for i in range(1, 13):
    agents.append({
        "id": f"extra-agent-{i:02d}",
        "name": f"Extra Agent {i:02d}",
        "version": "1.0.0",
        "distribution": {"binary": {plat: {"archive": f"https://example.invalid/e{i}.tar.gz", "cmd": f"./e{i}"}}},
    })
with open(out, "w") as f:
    json.dump({"version": "1.0.0-test", "agents": agents}, f)
PY

# Helper fake script for signed-out -> signed-in via `agy login`.
SIGNED_OUT_AGENT="$WORK/.signed_out_agy.py"
cat >"$SIGNED_OUT_AGENT" <<'PY'
#!/usr/bin/env python3
import json, os, sys
marker = os.path.join(os.getcwd(), ".auth.marker")
if sys.argv[1:] == ["acp", "login"] or sys.argv[1:2] == ["login"]:
    with open(marker, "w") as f:
        f.write("signed-in\n")
    print("Fake login complete.")
    sys.exit(0)
if sys.argv[1:2] != ["acp"]:
    sys.exit(2)
signed_in = os.path.exists(marker)
for line in sys.stdin:
    try:
        msg = json.loads(line)
    except ValueError:
        continue
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        out = {"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"auth": {"status": True}},
            "authMethods": [{"id": "login", "name": "Login", "type": "terminal", "args": ["login"]}],
        }}
    elif m == "auth/status":
        out = {"jsonrpc": "2.0", "id": rid, "result": {"authenticated": signed_in}}
    elif m == "session/new":
        if not signed_in:
            out = {"jsonrpc": "2.0", "id": rid, "error": {"code": -32000, "message": "auth_required"}}
        else:
            out = {"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "signed-in-sess"}}
    elif m == "session/prompt":
        blocks = [b for b in (msg.get("params") or {}).get("prompt", [])
                  if not b.get("text", "").startswith("[Backmux operator context]\n")]
        asked = " ".join(b.get("text", "") for b in blocks)
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "signed-in-sess", "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": f"Signed-in reply to {asked}.\n"},
            }}
        }) + "\n")
        sys.stdout.flush()
        out = {"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}}
    elif rid is not None:
        out = {"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": "method not found"}}
    else:
        continue
    sys.stdout.write(json.dumps(out) + "\n")
    sys.stdout.flush()
PY
chmod +x "$SIGNED_OUT_AGENT"

run_all_for_size() {
  local cols="$1" rows="$2"
  local tag="${cols}x${rows}"

  # 1. Signed in: one-question first run -> Enter -> defaults saved after join, agent starts & answers!
  local h1="$TEST_ROOT/case-signedin-$tag"
  local cdir="$h1/.cache/backmux/agents/claude-acp/0.116.0"
  mkdir -p "$h1/bin" "$cdir"
  cat >"$h1/bin/claude" <<'EOF'
#!/bin/sh
exit 0
EOF
  cat >"$cdir/claude-agent-acp" <<EOF
#!/bin/sh
exec python3 "$FAKE" "\$@"
EOF
  chmod +x "$h1/bin/claude" "$cdir/claude-agent-acp"
  cat >"$cdir/.approved" <<EOF
{"kind":"binary","archive":"https://example.invalid/claude.tar.gz","cmd":"./claude-agent-acp","args":[],"env":{}}
EOF

  (cd "$WORK" && HOME="$h1" XDG_STATE_HOME="$h1/.local/state" XDG_CONFIG_HOME="$h1/.config" \
    "$BM" detach --name "fr1-$tag" --size "$cols" "$rows" \
    -e "PATH=$h1/bin:/usr/bin:/bin" -e USER=fruser \
    -e "BACKMUX_ACP_REGISTRY_FILE=$REG_BIG" \
    -- "$BM" interface >/dev/null) || fail "detach fr1-$tag failed"
  expect "$h1" "fr1-$tag" 'Start with Claude Code? (installed, sign-in unverified)'
  send_case "$h1" "fr1-$tag" -k Enter
  pick_default_access "$h1" "fr1-$tag"
  expect "$h1" "fr1-$tag" 'What should bare backmux open?'
  expect "$h1" "fr1-$tag" '▸ The shell (panes)'
  send_case "$h1" "fr1-$tag" -k Enter
  expect "$h1" "fr1-$tag" '/wizard changes these settings'
  expect "$h1" "fr1-$tag" '· ready'
  [ "$(cfg_get "$h1" default-agent)" = "claude-acp" ] || fail "fr1-$tag default-agent mismatch"
  [ "$(cfg_get "$h1" start)" = "shell" ] || fail "fr1-$tag start != shell (default until chosen)"
  [ "$(cfg_get "$h1" chat-name)" = "fruser" ] || fail "fr1-$tag chat-name != fruser"
  [ "$(cfg_get "$h1" wizard)" = "done" ] || fail "fr1-$tag wizard != done"
  send_case "$h1" "fr1-$tag" 'hello first run' --enter
  expect "$h1" "fr1-$tag" 'Fake reply to hello first run.'
  end_case "$h1" "fr1-$tag"

  # 2. Signed out: shows sign-in offer with command -> Enter runs login -> AskStartWith -> choose interface -> starts!
  local h2="$TEST_ROOT/case-signedout-$tag"
  mkdir -p "$h2/bin"
  ln -s "$SIGNED_OUT_AGENT" "$h2/bin/agy"
  local marker="$WORK/.auth.marker"
  rm -f "$marker"
  (cd "$WORK" && HOME="$h2" XDG_STATE_HOME="$h2/.local/state" XDG_CONFIG_HOME="$h2/.config" \
    "$BM" detach --name "fr2-$tag" --size "$cols" "$rows" \
    -e "PATH=$h2/bin:/usr/bin:/bin" -e USER=signuser \
    -e "BACKMUX_ACP_REGISTRY_FILE=$REG_BIG" \
    -- "$BM" interface >/dev/null) || fail "detach fr2-$tag failed"
  expect "$h2" "fr2-$tag" 'Sign in to Google Antigravity (agy acp login)'
  send_case "$h2" "fr2-$tag" -k Enter
  pick_default_access "$h2" "fr2-$tag"
  expect "$h2" "fr2-$tag" 'What should bare backmux open?'
  send_case "$h2" "fr2-$tag" -k Down -k Enter
  expect "$h2" "fr2-$tag" '· ready'
  expect "$h2" "fr2-$tag" 'Saved defaults'
  [ -f "$marker" ] || fail "fr2-$tag login command did not run"
  [ "$(cfg_get "$h2" default-agent)" = "antigravity-acp" ] || fail "fr2-$tag default-agent mismatch"
  [ "$(cfg_get "$h2" start)" = "interface" ] || fail "fr2-$tag start != interface"
  send_case "$h2" "fr2-$tag" 'after login' --enter
  expect "$h2" "fr2-$tag" 'Signed-in reply to after login.'
  end_case "$h2" "fr2-$tag"

  # 3. None installed: short 5-popular list + No agents (NO 17-name/45-name wall!).
  local h3="$TEST_ROOT/case-none-$tag"
  mkdir -p "$h3"
  (cd "$WORK" && HOME="$h3" XDG_STATE_HOME="$h3/.local/state" XDG_CONFIG_HOME="$h3/.config" \
    "$BM" detach --name "fr3-$tag" --size "$cols" "$rows" \
    -e "PATH=/usr/bin:/bin" -e USER=noneuser \
    -e "BACKMUX_ACP_REGISTRY_FILE=$REG_BIG" \
    -- "$BM" interface >/dev/null) || fail "detach fr3-$tag failed"
  expect "$h3" "fr3-$tag" 'No agent harnesses found'
  local s3
  s3="$(peek_case "$h3" "fr3-$tag")"
  grep -q 'Claude Code' <<<"$s3" || fail "fr3-$tag missing Claude Code: $s3"
  grep -q 'Codex' <<<"$s3" || fail "fr3-$tag missing Codex: $s3"
  grep -q 'Google Antigravity' <<<"$s3" || fail "fr3-$tag missing Google Antigravity: $s3"
  grep -q 'Gemini CLI' <<<"$s3" || fail "fr3-$tag missing Gemini CLI: $s3"
  grep -q 'OpenCode' <<<"$s3" || fail "fr3-$tag missing OpenCode: $s3"
  grep -q 'No agents (terminal multiplexer only)' <<<"$s3" || fail "fr3-$tag missing No agents: $s3"
  if grep -q 'Extra Agent' <<<"$s3"; then
    fail "fr3-$tag leaked registry wall into none-installed screen: $s3"
  fi
  # Move down 6 times (5 popular + Other agents) to select No agents (index 6) and press Enter.
  send_case "$h3" "fr3-$tag" -k Down -k Down -k Down -k Down -k Down -k Down -k Enter
  expect "$h3" "fr3-$tag" 'idle · no agents'
  [ "$(cfg_get "$h3" agent-features)" = "off" ] || fail "fr3-$tag agent-features != off"
  [ "$(cfg_get "$h3" start)" = "shell" ] || fail "fr3-$tag start != shell"
  [ "$(cfg_get "$h3" wizard)" = "done" ] || fail "fr3-$tag wizard != done"
  end_case "$h3" "fr3-$tag"

  # 4. Default agent set + idle: slash commands work while idle, and first prompt
  #    auto-starts the default agent and delivers the prompt (no "No agent is attached").
  local h4="$TEST_ROOT/case-autostart-$tag"
  mkdir -p "$h4/bin"
  cat >"$h4/bin/agy" <<EOF
#!/bin/sh
[ "\$1" = "acp" ] || exit 2
shift
exec python3 "$FAKE" "\$@"
EOF
  chmod +x "$h4/bin/agy"
  HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" config set wizard done >/dev/null
  (cd "$WORK" && HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" detach --name "fr4-$tag" --size "$cols" "$rows" \
    -e "PATH=$h4/bin:/usr/bin:/bin" -e USER=autouser \
    -e "BACKMUX_ACP_REGISTRY_FILE=$REG_BIG" \
    -- "$BM" interface >/dev/null) || fail "detach fr4-$tag failed"
  expect "$h4" "fr4-$tag" 'idle · no agent'
  # Set default-agent while idle, verify /list still works, then submit prompt.
  send_case "$h4" "fr4-$tag" '/agent default antigravity-acp' --enter
  expect "$h4" "fr4-$tag" 'Default agent set to antigravity-acp'
  send_case "$h4" "fr4-$tag" '/list' --enter
  expect "$h4" "fr4-$tag" "fr4-$tag"
  send_case "$h4" "fr4-$tag" 'hello auto prompt' --enter
  pick_access "$h4" "fr4-$tag"
  expect "$h4" "fr4-$tag" 'Fake reply to hello auto prompt.'
  if peek_case "$h4" "fr4-$tag" | grep -q 'No agent is attached'; then
    fail "fr4-$tag printed 'No agent is attached' when default-agent was set"
  fi
  end_case "$h4" "fr4-$tag"

  # 5. /agent shows installed CLI (without cached adapter) under Installed, and
  #    /wizard shows installed + "N more in /agent", sequential Step X of N,
  #    dynamic Step 2 explanation, installed preselected (never None), interface default.
  local h5="$TEST_ROOT/case-wizard-$tag"
  mkdir -p "$h5/bin"
  cat >"$h5/bin/claude" <<'EOF'
#!/bin/sh
exit 0
EOF
  chmod +x "$h5/bin/claude"
  HOME="$h5" XDG_STATE_HOME="$h5/.local/state" XDG_CONFIG_HOME="$h5/.config" \
    "$BM" config set wizard skipped >/dev/null
  (cd "$WORK" && HOME="$h5" XDG_STATE_HOME="$h5/.local/state" XDG_CONFIG_HOME="$h5/.config" \
    "$BM" detach --name "fr5-$tag" --size "$cols" "$rows" \
    -e "PATH=$h5/bin:/usr/bin:/bin" -e USER=wizuser \
    -e "BACKMUX_ACP_REGISTRY_FILE=$REG_BIG" \
    -- "$BM" interface >/dev/null) || fail "detach fr5-$tag failed"
  expect "$h5" "fr5-$tag" 'idle · no agent'

  # 5a. /agent lists Claude Code under Installed (NOT Available to install).
  send_case "$h5" "fr5-$tag" '/agent' --enter
  expect "$h5" "fr5-$tag" 'needs adapter'
  local s5a
  s5a="$(peek_case "$h5" "fr5-$tag")"
  grep -q 'Installed' <<<"$s5a" || fail "fr5-$tag /agent missing Installed heading: $s5a"
  grep -q 'Claude Code  *needs adapter' <<<"$s5a" \
    || fail "fr5-$tag /agent did not show the missing Claude Code adapter: $s5a"
  grep -q 'Enter Get adapter' <<<"$s5a" || fail "fr5-$tag /agent did not offer the adapter: $s5a"
  send_case "$h5" "fr5-$tag" -k Escape

  # 5b. /wizard checks all polished requirements.
  send_case "$h5" "fr5-$tag" '/wizard' --enter
  expect "$h5" "fr5-$tag" 'more in /agent'
  local s5w1
  s5w1="$(peek_case "$h5" "fr5-$tag")"
  grep -q 'Set up Backmux · Step 1 of 6' <<<"$s5w1" || fail "fr5-$tag step 1 header wrong: $s5w1"
  grep -q 'Installed        Claude Code' <<<"$s5w1" || fail "fr5-$tag step 1 missing Claude Code: $s5w1"
  grep -q '16 more in /agent' <<<"$s5w1" || fail "fr5-$tag step 1 missing 16 more in /agent: $s5w1"
  grep -q 'Sign-in is checked when an agent starts.' <<<"$s5w1" || fail "fr5-$tag step 1 missing sign-in note: $s5w1"
  if grep -q 'Extra Agent' <<<"$s5w1"; then
    fail "fr5-$tag /wizard step 1 showed 45-name wall: $s5w1"
  fi

  # Step 2: explanation tracks selected option.
  send_case "$h5" "fr5-$tag" -k Enter
  expect "$h5" "fr5-$tag" 'Step 2 of 6'
  peek_case "$h5" "fr5-$tag" | grep -q 'With agents:' \
    || fail "fr5-$tag step 2 selected=0 did not describe With agents: $(peek_case "$h5" "fr5-$tag")"
  send_case "$h5" "fr5-$tag" -k Down
  expect "$h5" "fr5-$tag" 'No agents:'
  expect "$h5" "fr5-$tag" 'Step 2 of 5'
  send_case "$h5" "fr5-$tag" -k Up
  expect "$h5" "fr5-$tag" 'With agents:'
  expect "$h5" "fr5-$tag" 'Step 2 of 6'

  # Step 3: Default agent includes Claude Code and preselects it (NOT None).
  send_case "$h5" "fr5-$tag" -k Enter
  expect "$h5" "fr5-$tag" 'Step 3 of 6'
  local s5w3
  s5w3="$(peek_case "$h5" "fr5-$tag")"
  grep -q '▸ Claude Code (installed' <<<"$s5w3" || fail "fr5-$tag step 3 did not preselect Claude Code: $s5w3"
  send_case "$h5" "fr5-$tag" -k Enter

  # Step 4 (Chat name) -> Step 5 (Remote) -> Step 6 (Start: defaults to The shell (panes)).
  expect "$h5" "fr5-$tag" 'Step 4 of 6'
  send_case "$h5" "fr5-$tag" -k Enter
  expect "$h5" "fr5-$tag" 'Step 5 of 6'
  send_case "$h5" "fr5-$tag" -k Enter
  expect "$h5" "fr5-$tag" 'Step 6 of 6'
  peek_case "$h5" "fr5-$tag" | grep -q '▸ The shell (panes)' \
    || fail "fr5-$tag step 6 did not default to The shell (panes): $(peek_case "$h5" "fr5-$tag")"
  send_case "$h5" "fr5-$tag" -k Down -k Enter
  expect "$h5" "fr5-$tag" 'Summary'
  send_case "$h5" "fr5-$tag" -k Enter
  expect "$h5" "fr5-$tag" 'Setup saved: agent features on, default agent claude-acp'
  pick_access "$h5" "fr5-$tag"
  expect "$h5" "fr5-$tag" 'Starting Claude Code'
  [ "$(cfg_get "$h5" default-agent)" = "claude-acp" ] || fail "fr5-$tag wizard default-agent != claude-acp"
  [ "$(cfg_get "$h5" start)" = "interface" ] || fail "fr5-$tag wizard start != interface"
  end_case "$h5" "fr5-$tag"

  # 6. Installed CLI without cached adapter fetches verified local adapter on first use.
  local h6="$TEST_ROOT/case-fetch-$tag"
  mkdir -p "$h6/bin" "$h6/pkg"
  printf '#!/bin/sh\nexit 0\n' >"$h6/bin/claude"
  printf '#!/bin/sh\nexec python3 "%s" "$@"\n' "$FAKE" >"$h6/pkg/claude-agent-acp"
  chmod +x "$h6/bin/claude" "$h6/pkg/claude-agent-acp"
  tar -czf "$h6/claude-adapter.tar.gz" -C "$h6/pkg" .
  local sha
  sha="$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$h6/claude-adapter.tar.gz")"
  cat >"$h6/reg-fetch.json" <<EOF
{"version":"1.0.0","agents":[{"id":"claude-acp","name":"Claude Code","version":"0.116.0","distribution":{"binary":{"$PLAT":{"archive":"file://$h6/claude-adapter.tar.gz","cmd":"./claude-agent-acp","sha256":"$sha"}}}}]}
EOF
  (cd "$WORK" && HOME="$h6" XDG_STATE_HOME="$h6/.local/state" XDG_CONFIG_HOME="$h6/.config" \
    "$BM" detach --name "fr6-$tag" --size "$cols" "$rows" \
    -e "PATH=$h6/bin:/usr/bin:/bin" -e USER=fetchuser \
    -e "BACKMUX_ACP_REGISTRY_FILE=$h6/reg-fetch.json" \
    -- "$BM" interface >/dev/null) || fail "detach fr6-$tag failed"
  expect "$h6" "fr6-$tag" 'Start with Claude Code?'
  expect "$h6" "fr6-$tag" 'downloads its adapter when started'
  send_case "$h6" "fr6-$tag" -k Enter
  pick_default_access "$h6" "fr6-$tag"
  expect "$h6" "fr6-$tag" 'What should bare backmux open?'
  send_case "$h6" "fr6-$tag" -k Enter
  expect "$h6" "fr6-$tag" '· ready'
  expect "$h6" "fr6-$tag" 'Saved defaults'
  [ -f "$h6/.cache/backmux/agents/claude-acp/0.116.0/.approved" ] \
    || fail "fr6-$tag did not write .approved marker"
  send_case "$h6" "fr6-$tag" 'hello fetched adapter' --enter
  expect "$h6" "fr6-$tag" 'Fake reply to hello fetched adapter.'
  end_case "$h6" "fr6-$tag"
}

run_all_for_size 80 24
run_all_for_size 120 40

# 7. Bare `backmux` in a fresh HOME (wizard unset, start unset) opens a shell
#    prompt (NOT interface, NO chat panel covering the shell) with the name-bar
#    hint `Ctrl-Space / : agents and setup`; pressing `Ctrl-Space /` opens
#    `backmux interface` and reaches first-run setup!
hb="$TEST_ROOT/case-bare"
mkdir -p "$hb/bin"
cat >"$hb/bin/agy" <<EOF
#!/bin/sh
[ "\$1" = "acp" ] || exit 2
shift
exec python3 "$FAKE" "\$@"
EOF
chmod +x "$hb/bin/agy"
(cd "$WORK" && HOME="$hb" XDG_STATE_HOME="$hb/.local/state" XDG_CONFIG_HOME="$hb/.config" \
  "$BM" detach --name fr-bare --size 120 30 \
  -e "PATH=$hb/bin:/usr/bin:/bin" -e USER=bareuser -e SHELL=/bin/sh -e "PS1=FIRST_SH> " \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_BIG" \
  -- env -u BACKMUX_ID -u BACKMUX_NAME "$BM" >/dev/null) || fail "detach fr-bare failed"
expect "$hb" fr-bare 'FIRST_SH>'
expect "$hb" fr-bare 'Ctrl-Space /: agents and setup'
if peek_case "$hb" fr-bare | grep -q 'chat ->'; then
  fail "bare backmux opened floating chat over the shell: $(peek_case "$hb" fr-bare)"
fi
send_case "$hb" fr-bare -k C-Space -k '/'
expect "$hb" fr-bare 'Start with Google Antigravity?'
expect "$hb" fr-bare 'Google Antigravity (installed, sign-in unverified)'
end_case "$hb" fr-bare

# 8. Bare `backmux` with `agent-features off` and `wizard` unset treats setup as
#    not pending (NO setup hint; opens normal shell+chat matching dev).
hb2="$TEST_ROOT/case-bare-off"
mkdir -p "$hb2"
HOME="$hb2" XDG_STATE_HOME="$hb2/.local/state" XDG_CONFIG_HOME="$hb2/.config" \
  "$BM" config set agent-features off >/dev/null
(cd "$WORK" && HOME="$hb2" XDG_STATE_HOME="$hb2/.local/state" XDG_CONFIG_HOME="$hb2/.config" \
  "$BM" detach --name fr-bare-off --size 100 30 \
  -e "PATH=/usr/bin:/bin" -e USER=bareoff -e SHELL=/bin/sh -e "PS1=BARE_READY> " \
  -- env -u BACKMUX_ID -u BACKMUX_NAME "$BM" >/dev/null) || fail "detach fr-bare-off failed"
expect "$hb2" fr-bare-off 'BARE_READY>'
if peek_case "$hb2" fr-bare-off | grep -q 'agents and setup'; then
  fail "agent-features off still showed setup hint: $(peek_case "$hb2" fr-bare-off)"
fi
send_case "$hb2" fr-bare-off -k Escape
send_case "$hb2" fr-bare-off 'echo BARE_SHELL_OK' --enter
expect "$hb2" fr-bare-off 'BARE_SHELL_OK'
end_case "$hb2" fr-bare-off

# Verify zero processes referencing $TEST_ROOT were leaked.
leaked="$(ps -eo pid=,args= | grep -F "$TEST_ROOT" | grep -v grep || true)"
[ -z "$leaked" ] || fail "leaked processes after test cases: $leaked"

echo "test_first_run: PASS"
