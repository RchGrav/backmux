#!/usr/bin/env bash
# Offline integration test for ACP agent registry, on-demand install,
# default-agent config, interface auto-start/auto-attach (and Esc cancel),
# and wizard default-agent selection. Uses local registry.json and fake
# .tar.gz archives; never touches the network.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_agent_registry: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_agent_registry: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-registry-test.XXXXXX")"
WORK="$TMP/work"
mkdir -p "$WORK" "$TMP/pkg-src/bin" "$TMP/slow-src/bin" "$TMP/fakebin"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
unset BACKMUX_ID BACKMUX_NAME

cleanup() {
  local rc=$?
  local id pid leaked=""
  for id in $("$BM" list 2>/dev/null | awk 'NR > 1 && $3 != "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
    "$BM" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
  done
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    pid=$("$BM" info --json "$id" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("pid") or "")')
    "$BM" end "$id" >/dev/null 2>&1 || true
    "$BM" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
    if [ -n "$pid" ] && ps -p "$pid" -o args= 2>/dev/null | grep -qF 'acp _serve'; then
      leaked+=" $pid"
    fi
  done
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
  if [ -n "$leaked" ]; then
    echo "test_agent_registry: FAIL: leaked acp _serve broker(s) after cleanup:" >&2
    echo "$leaked" >&2
    exit 1
  fi
  exit "$rc"
}
trap cleanup EXIT

fail() {
  echo "test_agent_registry: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null \
    || fail "$1 never showed '$2': $("$BM" peek "$1")"
}

# Detect current platform key matching Rust Platform::current().
os_raw="$(uname -s | tr '[:upper:]' '[:lower:]')"
arch_raw="$(uname -m | tr '[:upper:]' '[:lower:]')"
case "$arch_raw" in
  amd64) arch_raw="x86_64" ;;
  arm64) arch_raw="aarch64" ;;
esac
PLAT="${os_raw}-${arch_raw}"

# Build fake binary archive for "reg-demo" (bundling tests/fake_acp_agent.py inside the archive).
cp "$FAKE" "$TMP/pkg-src/bin/fake_acp_agent.py"
cat >"$TMP/pkg-src/bin/reg-demo-acp" <<'EOF'
#!/bin/sh
exec python3 "$(dirname "$0")/fake_acp_agent.py" "$@"
EOF
chmod +x "$TMP/pkg-src/bin/reg-demo-acp"
tar -czf "$TMP/reg-demo.tar.gz" -C "$TMP/pkg-src" .

# Build a slow-starting fake agent in Backmux's agent cache for the Esc-cancel startup test.
mkdir -p "$HOME/.cache/backmux/agents/slow-demo/1.0.0"
cat >"$HOME/.cache/backmux/agents/slow-demo/1.0.0/slow-demo" <<'EOF'
#!/bin/sh
sleep 15
EOF
chmod +x "$HOME/.cache/backmux/agents/slow-demo/1.0.0/slow-demo"

# Write local offline registry.json (no sha256 on reg-demo to test confirm prompt).
REG_FILE="$TMP/registry.json"
cat >"$REG_FILE" <<EOF
{
  "version": "1.0.0-test",
  "agents": [
    {
      "id": "slow-demo",
      "name": "Slow Demo",
      "version": "1.0.0",
      "description": "Slow starting fake agent",
      "distribution": {
        "binary": {
          "$PLAT": {
            "archive": "file://$TMP/reg-demo.tar.gz",
            "cmd": "slow-demo"
          }
        }
      }
    },
    {
      "id": "reg-demo",
      "name": "Registry Demo",
      "version": "0.1.0",
      "description": "Installable fake ACP agent",
      "distribution": {
        "binary": {
          "$PLAT": {
            "archive": "file://$TMP/reg-demo.tar.gz",
            "cmd": "./bin/reg-demo-acp"
          }
        }
      }
    }
  ]
}
EOF
export BACKMUX_ACP_REGISTRY_FILE="$REG_FILE"

# 1. Config key default-agent: set, get, clear (unset & empty string), invalid slugs.
if "$BM" config get default-agent >/dev/null 2>&1; then
  fail "default-agent should be unset initially"
fi
for bad in "UPPER" "-leading" "has_under" "two words" "$(printf 'a%.0s' $(seq 1 65))"; do
  if "$BM" config set default-agent "$bad" >/dev/null 2>&1; then
    fail "invalid default-agent '$bad' was accepted"
  fi
done
"$BM" config set default-agent reg-demo >/dev/null || fail "config set default-agent failed"
[ "$("$BM" config get default-agent)" = "reg-demo" ] || fail "config get default-agent mismatch"
"$BM" config set default-agent "" >/dev/null || fail "config set default-agent empty clear failed"
if "$BM" config get default-agent >/dev/null 2>&1; then
  fail "default-agent still set after empty string clear"
fi
"$BM" config set default-agent reg-demo >/dev/null || fail "config set default-agent (2) failed"
"$BM" config unset default-agent >/dev/null || fail "config unset default-agent failed"
if "$BM" config get default-agent >/dev/null 2>&1; then
  fail "default-agent still set after unset"
fi

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"
"$BM" config set chat-name tester >/dev/null || fail "config set chat-name failed"

# 2. /agent lists installed vs available, /agent default works, on-demand install
# prompts once when sha256 is absent, installs into ~/.cache/backmux/agents/<id>/<ver>/,
# and launches the installed copy.
(cd "$WORK" && "$BM" detach --name ui-reg --size 90 30 \
  -e "PATH=$TMP/fakebin:/usr/bin:/bin" \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_FILE" \
  -- "$BM" interface >/dev/null) || fail "detach ui-reg failed"
expect ui-reg 'idle · no agent'

"$BM" send ui-reg '/agent default reg-demo' --enter || fail "send /agent default failed"
expect ui-reg 'Default agent set to reg-demo'
[ "$("$BM" config get default-agent)" = "reg-demo" ] || fail "/agent default did not persist"
"$BM" send ui-reg '/agent default none' --enter || fail "send /agent default none failed"
expect ui-reg 'Cleared default-agent'

"$BM" send ui-reg '/agent' --enter || fail "send /agent failed"
expect ui-reg 'Available to install'
screen="$("$BM" peek ui-reg)"
grep -q 'Installed' <<<"$screen" || fail "picker missing Installed group: $screen"
grep -q 'Slow Demo' <<<"$screen" || fail "picker missing Slow Demo: $screen"
grep -q 'Registry Demo' <<<"$screen" || fail "picker missing Registry Demo: $screen"
if grep -q 'slow-demo (Slow Demo)\|reg-demo (Registry Demo)' <<<"$screen"; then
  fail "picker duplicated raw id alongside display name: $screen"
fi

# Move to reg-demo (2nd item), press Enter -> confirmation prompt (no sha256).
"$BM" send ui-reg -k Down -k Enter || fail "select reg-demo failed"
expect ui-reg 'no digest in the registry'
screen="$("$BM" peek ui-reg)"
grep -q 'local file' <<<"$screen" || fail "confirm prompt missing host/source: $screen"
grep -q 'Command:' <<<"$screen" || fail "confirm prompt missing command: $screen"
# Cancel once with 'n'.
"$BM" send ui-reg --text 'n' || fail "cancel install failed"
expect ui-reg 'Installation cancelled'
[ ! -d "$HOME/.cache/backmux/agents/reg-demo/0.1.0" ] || fail "cancelled install created dir"

# Open /agent again, select reg-demo, confirm with 'y' -> installs and launches.
"$BM" send ui-reg '/agent' --enter || fail "send /agent (2) failed"
expect ui-reg 'Available to install'
"$BM" send ui-reg -k Down -k Enter || fail "select reg-demo (2) failed"
expect ui-reg 'no digest in the registry'
"$BM" send ui-reg --text 'y' || fail "confirm install failed"
expect ui-reg 'idle · controller'
[ -x "$HOME/.cache/backmux/agents/reg-demo/0.1.0/bin/reg-demo-acp" ] \
  || fail "installed binary missing from ~/.cache/backmux/agents/reg-demo/0.1.0"

"$BM" send ui-reg 'hello installed agent' --enter || fail "send prompt failed"
expect ui-reg 'Fake reply to hello installed agent.'

# 3. Fresh session on interface open when default-agent is set; explicit /agent <id> watches.
"$BM" config set default-agent reg-demo >/dev/null || fail "set default-agent failed"
(cd "$WORK" && "$BM" detach --name ui-auto-attach --size 90 30 \
  -e "PATH=$TMP/fakebin:/usr/bin:/bin" \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_FILE" \
  -- "$BM" interface >/dev/null) || fail "detach ui-auto-attach failed"
expect ui-auto-attach 'Agent access'
"$BM" send ui-auto-attach -k Enter || fail "choose access (ui-auto-attach) failed"
expect ui-auto-attach 'idle · controller'
"$BM" send ui-auto-attach '/exit' --enter || fail "exit ui-auto-attach failed"
"$BM" wait ui-auto-attach --exit --timeout 5000 >/dev/null || fail "ui-auto-attach did not exit"
orig_broker="$("$BM" list 2>/dev/null | awk '$3 == "Service" && /Running/ { print $1; exit }')"
[ -n "$orig_broker" ] || fail "original reg-demo broker missing"
(cd "$WORK" && "$BM" detach --name ui-watch --size 90 30 \
  -e "PATH=$TMP/fakebin:/usr/bin:/bin" \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_FILE" \
  -- "$BM" interface -r "$orig_broker" >/dev/null) || fail "detach ui-watch failed"
expect ui-watch 'This pane is watching'
expect ui-watch 'Fake reply to hello installed agent.'
"$BM" send ui-watch '/exit' --enter || fail "exit ui-watch failed"
"$BM" wait ui-watch --exit --timeout 5000 >/dev/null || fail "ui-watch did not exit"
"$BM" send ui-reg '/exit' --enter || fail "exit ui-reg failed"
"$BM" wait ui-reg --exit --timeout 5000 >/dev/null || fail "ui-reg did not exit"

# End running broker, then verify auto-start starts a fresh broker on interface open.
for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
  "$BM" end "$id" >/dev/null 2>&1 || true
  "$BM" wait "$id" --exit --timeout 10s >/dev/null 2>&1 || true
done
(cd "$WORK" && "$BM" detach --name ui-auto-start --size 90 30 \
  -e "PATH=$TMP/fakebin:/usr/bin:/bin" \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_FILE" \
  -- "$BM" interface >/dev/null) || fail "detach ui-auto-start failed"
expect ui-auto-start 'Agent access'
"$BM" send ui-auto-start -k Enter || fail "choose access (ui-auto-start) failed"
expect ui-auto-start 'idle · controller'
"$BM" send ui-auto-start '/exit' --enter || fail "exit ui-auto-start failed"
"$BM" wait ui-auto-start --exit --timeout 5000 >/dev/null || fail "ui-auto-start did not exit"

# 4. Esc during default-agent startup cancels and leaves interface idle.
for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
  "$BM" end "$id" >/dev/null 2>&1 || true
  "$BM" wait "$id" --exit --timeout 10s >/dev/null 2>&1 || true
done
"$BM" config set default-agent slow-demo >/dev/null || fail "set slow-demo default failed"
(cd "$WORK" && "$BM" detach --name ui-esc --size 90 30 \
  -e "PATH=$TMP/fakebin:/usr/bin:/bin" \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_FILE" \
  -- "$BM" interface >/dev/null) || fail "detach ui-esc failed"
expect ui-esc 'Agent access'
"$BM" send ui-esc -k Enter || fail "choose access (ui-esc) failed"
expect ui-esc 'Starting slow-demo'
"$BM" send ui-esc -k Escape || fail "send Esc during startup failed"
expect ui-esc 'Agent startup cancelled'
expect ui-esc 'idle · no agent'
"$BM" send ui-esc '/exit' --enter || fail "exit ui-esc failed"
"$BM" wait ui-esc --exit --timeout 5000 >/dev/null || fail "ui-esc did not exit"

# 5. Wizard default-agent selection saves default-agent.
"$BM" config unset default-agent >/dev/null || fail "unset default-agent failed"
(cd "$WORK" && "$BM" detach --name ui-wiz --size 90 30 \
  -e "PATH=$TMP/fakebin:/usr/bin:/bin" \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_FILE" \
  -e USER=reguser \
  -- "$BM" interface >/dev/null) || fail "detach ui-wiz failed"
expect ui-wiz 'idle · no agent'
"$BM" send ui-wiz '/wizard' --enter || fail "send /wizard failed"
expect ui-wiz 'Set up Backmux · Step 1 of 6'
"$BM" send ui-wiz -k Enter || fail "step 1 enter failed"
expect ui-wiz 'How will you use Backmux'
"$BM" send ui-wiz -k Enter || fail "step 2 (with agents) enter failed"
expect ui-wiz 'Default agent:'
# First installed agent is already preselected (never None when agents are installed).
"$BM" send ui-wiz -k Enter || fail "select default agent in wizard failed"
expect ui-wiz 'Your chat name'
"$BM" send ui-wiz -k Enter || fail "chat name enter failed"
expect ui-wiz 'Remote machines'
"$BM" send ui-wiz -k Enter || fail "remote enter failed"
expect ui-wiz 'What should bare backmux open'
"$BM" send ui-wiz -k Enter || fail "start enter failed"
expect ui-wiz 'Summary'
"$BM" send ui-wiz -k Enter || fail "summary save failed"
expect ui-wiz 'Setup saved'
# Saving the wizard starts the default agent, so the access screen opens; Esc starts none.
expect ui-wiz 'Agent access'
"$BM" send ui-wiz -k Escape || fail "close access screen (ui-wiz) failed"
expect ui-wiz 'No agent started'
saved_def="$("$BM" config get default-agent)" || fail "wizard did not save default-agent"
[ "$saved_def" = "slow-demo" ] || [ "$saved_def" = "reg-demo" ] \
  || fail "unexpected wizard default-agent: $saved_def"
"$BM" send ui-wiz '/exit' --enter || fail "exit ui-wiz failed"
"$BM" wait ui-wiz --exit --timeout 5000 >/dev/null || fail "ui-wiz did not exit"

# 6. Local `agy` on PATH wins over binary download for `antigravity-acp` and
# displays "Google Antigravity" without duplicating the raw registry ID.
for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
  "$BM" end "$id" >/dev/null 2>&1 || true
  "$BM" wait "$id" --exit --timeout 10s >/dev/null 2>&1 || true
done
{
  cat <<'EOF'
#!/usr/bin/env python3
import sys
if len(sys.argv) < 2 or sys.argv[1] != "acp":
    sys.exit(2)
del sys.argv[1]
EOF
  tail -n +2 "$FAKE"
} >"$TMP/fakebin/agy"
chmod +x "$TMP/fakebin/agy"
REG_AGY="$TMP/registry-agy.json"
cat >"$REG_AGY" <<EOF
{
  "version": "1.0.0-agy",
  "agents": [
    {
      "id": "antigravity-acp",
      "name": "Google Antigravity",
      "version": "1.5.2",
      "distribution": {
        "binary": {
          "$PLAT": {
            "archive": "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.5.2-linux-x86_64.zip",
            "cmd": "./agy_acp_server.par",
            "args": ["--uid="]
          }
        }
      }
    }
  ]
}
EOF
"$BM" config unset default-agent >/dev/null || fail "unset default-agent (agy) failed"
(cd "$WORK" && "$BM" detach --name ui-agy --size 90 30 \
  -e "PATH=$TMP/fakebin:/usr/bin:/bin" \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_AGY" \
  -- "$BM" interface >/dev/null) || fail "detach ui-agy failed"
expect ui-agy 'idle · no agent'
"$BM" send ui-agy '/agent' --enter || fail "send /agent (agy) failed"
expect ui-agy 'Google Antigravity'
screen="$("$BM" peek ui-agy)"
grep -q 'Google Antigravity  *installed' <<<"$screen" \
  || fail "local agy was not detected as installed: $screen"
if grep -q 'antigravity-acp' <<<"$screen"; then
  fail "picker leaked raw antigravity-acp id: $screen"
fi
"$BM" send ui-agy -k Enter || fail "select Google Antigravity failed"
expect ui-agy 'idle · controller'
"$BM" send ui-agy 'hello agy' --enter || fail "send prompt to agy failed"
expect ui-agy 'Fake reply to hello agy.'
"$BM" send ui-agy '/exit' --enter || fail "exit ui-agy failed"
"$BM" wait ui-agy --exit --timeout 5000 >/dev/null || fail "ui-agy did not exit"

echo "test_agent_registry: PASS"
