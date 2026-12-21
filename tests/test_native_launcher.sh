#!/usr/bin/env bash
# End-to-end verification for BM-29 / BM-62 shell-hosted Native Agent Launcher
# (`Ctrl-Space /`) at 80x24 and 120x40: opens the picker (no ACP fallback),
# launches a fake native `claude` CLI inside a hosting system shell into a new
# pane in the active pane's working directory, and verifies the auto-injected
# 0600 Backmux MCP config, BACKMUX_REGISTRY_ID, deterministic naming, and env.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
[ -x "$BM" ] || { echo "test_native_launcher: $BM not found" >&2; exit 1; }

TMP="$(mktemp -d "${TMPDIR:-/tmp}/bm-launcher.XXXXXX")"
cleanup() {
  for s in host80 host120 myshell-80 myshell-120 claude; do
    HOME="$TMP/home" XDG_STATE_HOME="$TMP/state" XDG_CONFIG_HOME="$TMP/config" \
      "$BM" end "$s" >/dev/null 2>&1 || true
  done
  rm -rf "$TMP"
}
trap cleanup EXIT

mkdir -p "$TMP/home" "$TMP/state" "$TMP/config" "$TMP/bin" "$TMP/work"

# Create a fake native `claude` CLI that logs argv, MCP config, and env vars.
cat > "$TMP/bin/claude" <<'EOF'
#!/usr/bin/env python3
import json, os, stat, sys, time
out = os.environ["FAKE_CLAUDE_LOG"]
cfg = os.environ.get("BACKMUX_MCP_CONFIG", "")
cfg_mode = oct(stat.S_IMODE(os.stat(cfg).st_mode)) if cfg and os.path.exists(cfg) else None
cfg_data = json.load(open(cfg)) if cfg and os.path.exists(cfg) else None
with open(out, "w") as f:
    json.dump({
        "argv": sys.argv,
        "cwd": os.getcwd(),
        "mcp_config": cfg,
        "mcp_mode": cfg_mode,
        "mcp_data": cfg_data,
        "backmux_name": os.environ.get("BACKMUX_NAME"),
        "backmux_id": os.environ.get("BACKMUX_ID"),
        "registry_id": os.environ.get("BACKMUX_REGISTRY_ID"),
        "concierge_hint": os.environ.get("BACKMUX_CONCIERGE_HINT"),
    }, f)
print("FAKE_CLAUDE_READY", flush=True)
time.sleep(30)
EOF
chmod 755 "$TMP/bin/claude"

export HOME="$TMP/home"
export BACKMUX_ACTOR_HOME="$TMP/home"
export XDG_STATE_HOME="$TMP/state"
export XDG_CONFIG_HOME="$TMP/config"
export BACKMUX_TEST_HELP_READER=person
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT BACKMUX_STORE || true

"$BM" config set wizard skipped >/dev/null
"$BM" config set start shell >/dev/null

run_size() {
  local name="$1" cols="$2" rows="$3"
  local log="$TMP/${name}.json"
  rm -f "$log"

  (cd "$TMP/work" && "$BM" detach --name "$name" --size "$cols" "$rows" \
    -e "PATH=$TMP/bin:/usr/bin:/bin" \
    -e "FAKE_CLAUDE_LOG=$log" \
    -e "SHELL=/bin/sh" \
    -e "PS1=LNSH> " \
    -- "$BM" shell --name "myshell-$cols" /bin/sh >/dev/null)

  "$BM" wait "$name" --match 'LNSH>' --timeout 6000 >/dev/null
  # Open Native Agent Launcher via Ctrl-Space /.
  "$BM" send "$name" -k C-Space -k '/' >/dev/null
  "$BM" wait "$name" --match 'Launch Agent' --timeout 5000 >/dev/null
  "$BM" wait "$name" --match 'Claude Code' --timeout 5000 >/dev/null
  # BM-61/BM-62: ACP fallback entry must be gone.
  shot="$("$BM" screenshot "$name")"
  ! printf '%s' "$shot" | grep -q 'Backmux Interface (ACP)'

  # Move down if Claude Code is not the top item? Installed items are sorted
  # alpha, and only `claude` is on PATH here so it is the first entry!
  "$BM" send "$name" -k Enter >/dev/null
  "$BM" wait "$name" --match 'FAKE_CLAUDE_READY' --timeout 8000 >/dev/null

  python3 - "$log" "$TMP/work" "$name" <<'PY'
import json, os, sys
log_path, work, host_name = sys.argv[1], os.path.realpath(sys.argv[2]), sys.argv[3]
d = json.load(open(log_path))
assert os.path.realpath(d["cwd"]) == work, d
assert "--mcp-config" in d["argv"], d
assert d["mcp_mode"] == "0o600", d
assert d["mcp_data"]["mcpServers"]["backmux"]["args"][0] == "mcp", d
assert d["registry_id"] and d["registry_id"].startswith("backmux-registry://native/claude@"), d
if host_name == "host80":
    assert d["backmux_name"] == "claude", d
else:
    # Deterministic <name>-2 fallback when prior record exists (or reclaim `claude` when deleted).
    assert d["backmux_name"] in ("claude", "claude-2"), d
assert d["backmux_id"], d
assert d["concierge_hint"], d
PY

  "$BM" end "$name" "myshell-$cols" claude claude-2 >/dev/null 2>&1 || true
}

run_size host80 80 24
run_size host120 120 40

echo "test_native_launcher: PASS (80x24 & 120x40, shell-hosted, auto-MCP 0600, cwd, BACKMUX_REGISTRY_ID, no ACP fallback)"
