#!/usr/bin/env bash
# Drive the native Ctrl-Space A Agents panel (Profiles, By Harness / By Model pivot,
# [Custom] Monty recipe hook, pin/focus, profile CRUD, and shell-hosted native launch).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_agents_panel: SKIP (requires Unix sockets)"
    exit 0
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
bm="${BACKMUX_TEST_BIN:-$root/backmux-test}"
bm="$(cd "$(dirname "$bm")" && pwd)/$(basename "$bm")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm-panel.XXXXXXXX")"
export HOME="$tmp" XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_AGENT_REGISTRY_FILE="$tmp/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT
cleanup() {
    local id
    for id in $("$bm" ps -q); do
        "$bm" kill "$id" >/dev/null 2>&1 || true
        "$bm" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
    done
    cd "$root"
    python3 -c 'import shutil, sys; shutil.rmtree(sys.argv[1])' "$tmp"
}
trap cleanup EXIT
mkdir -p "$tmp/bin" "$tmp/project" "$tmp/.codex"
printf '{}' > "$tmp/.codex/auth.json"
cd "$tmp/project"
git init -q
printf '{"version":"test","agents":[]}\n' > "$BACKMUX_AGENT_REGISTRY_FILE"
cat > "$tmp/bin/agy" <<'SH'
#!/bin/sh
echo "FAKE_AGY_NATIVE_READY"
sleep 20
SH
chmod +x "$tmp/bin/agy"
export PATH="$tmp/bin:$PATH"
expect() {
    "$bm" wait "${2:-host}" --match "$1" --timeout 6000 >/dev/null || {
        "$bm" screenshot "${2:-host}" --ruler >&2
        exit 1
    }
}
send() { "$bm" send host "$@"; }
global_is() { test "$("$bm" config get default-agent)" = "$1"; }
"$bm" config set wizard skipped
"$bm" config set chat-name tester
"$bm" config set default-agent antigravity-acp
"$bm" detach --name host --size 120 40 -- "$bm" shell --name starter /bin/sh
expect starter
send -k C-Space A
expect 'Global agent Google Antigravity'
check_labels() {
    local screen
    screen="$("$bm" screenshot host --text)"
    if grep -q -- '-acp' <<<"$screen"; then
        printf 'Registry ID in agent display:\n%s\n' "$screen" >&2
        exit 1
    fi
}
check_labels
global_is antigravity-acp
# Verify multi-angle pivot (By Harness -> By Model -> Profiles) and [Custom] hook.
send v
expect 'By Harness'
expect 'OAuth account'
send v
expect 'By Model'
send v
expect 'Global agent Google Antigravity'
send x
expect 'Custom recipe'
# Pin Agents before clicking the exposed shell, then keep draft while shell runs.
send --mouse press,20,4 --mouse drag,28,7 --mouse release,28,7
pin_xy="$("$bm" screenshot host --text --ruler | python3 -c '
import sys
for i, line in enumerate(sys.stdin):
    if i >= 2 and "Agents" in line and "◇" in line:
        body = line.split("|", 1)[1] if "|" in line else line
        col = body.index("◇")
        print(f"{col},{i-2}")
        break
')"
[ -n "$pin_xy" ] && send --mouse "click,$pin_xy"
send --mouse click,4,2 --mouse move,30,12
send 'echo focus-$((40+2))' -k Enter
expect 'focus-42'
expect 'Global agent Google Antigravity'
send --mouse click,28,7 e
expect 'Save profile from'
check_labels
send -k Enter -k C-u review
send --mouse click,4,2 'echo draft-$((40+3))' -k Enter
expect 'draft-43' starter
send --mouse click,28,7 er -k Enter s
expect 'reviewer is now the global agent (previously Google Antigravity)'
global_is profile:reviewer
send -k Escape
"$bm" config set default-agent antigravity-acp
send -k C-Space A
expect 'Global agent Google Antigravity'
send -k Down e
expect '[x] Start automatically'
send -k Enter -k C-u second -k Enter s
expect 'second is now the global agent (previously Google Antigravity)'
global_is profile:second
send -k Up g
expect 'reviewer is now the global agent (previously second)'
global_is profile:reviewer
send -k Down g
expect 'second is now the global agent (previously reviewer)'
global_is profile:second
send r
expect 'Rename agent'
send -k C-u final -k Enter
expect 'final is now the global agent (previously second)'
global_is profile:final
python3 - "$XDG_STATE_HOME/backmux/inference/agents.json" <<'PY'
import json, os, sys
profiles = json.load(open(sys.argv[1]))["profiles"]
assert [p["name"] for p in profiles] == ["reviewer", "final"], profiles
for p in profiles:
    assert p["harness"] == "antigravity-acp" and p["connection"]["mode"] == "direct"
    assert "cwd" not in p or p["cwd"] == os.getcwd(), p
PY
# Launch saved profile `final` natively inside a shell-hosted pane (no ACP interface).
send -k Enter
expect 'FAKE_AGY_NATIVE_READY'
send -k C-Space A
expect 'Global agent final'
send g
expect 'Cleared global agent final'
if "$bm" config get default-agent 2>/dev/null; then exit 1; fi
send d
expect "Deleted saved agent 'final'"
echo "test_agents_panel: PASS"
