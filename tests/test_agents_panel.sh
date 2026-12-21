#!/usr/bin/env bash
# Drive the Agents panel through a terminal with a local simulated harness.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_agents_panel: SKIP (agent brokers require Unix sockets)"
    exit 0
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
bm="${BACKMUX_TEST_BIN:-$root/backmux-test}"
bm="$(cd "$(dirname "$bm")" && pwd)/$(basename "$bm")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm-panel.XXXXXXXX")"
export HOME="$tmp" XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_ACP_REGISTRY_FILE="$tmp/registry.json"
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
mkdir "$tmp/bin" "$tmp/project"
cd "$tmp/project"
printf '{"version":"test","agents":[]}\n' > "$BACKMUX_ACP_REGISTRY_FILE"
cat > "$tmp/bin/agy" <<'PY'
#!/usr/bin/env python3
import sys
assert sys.argv[1] == "acp"
sys.argv = [sys.argv[0]] + sys.argv[2:]
PY
cat "$root/tests/fake_acp_agent.py" >> "$tmp/bin/agy"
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
# Pin Agents before clicking the exposed shell (BM-35 auto-shelves unpinned
# floaters that obstruct a single pane), then move the pointer back over the panel.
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
send --mouse click,28,7 -k Escape
send -k C-Space /
expect 'Launch Agent'
send -k i
expect 'idle · controller'
expect 'Agent via Google Antigravity · Connected'
check_labels
send -k C-Space c
expect 'Select recipient'
"$bm" wait host --regex '[a-z_]+ +Agent via Antigra' --timeout 6000 >/dev/null
check_labels
send -k Escape -k C-Space w
expect 'Window Panel'
# The seven-column program strip shows the harness of the attached broker.
expect 'Antigr…'
send -k Escape
send -k C-Space A
expect 'Global agent Google Antigravity'
send e
expect 'Save profile from'
expect 'Launch policy   default'
check_labels
# Keep a partially edited profile while the shell has the keyboard.
send -k Enter -k C-u review
send --mouse click,4,2 'echo draft-$((40+3))' -k Enter
expect 'draft-43' starter
send --mouse click,28,7 er -k Enter s
expect "Saved profile 'reviewer'"
global_is antigravity-acp
send g
expect 'reviewer is now the global agent (previously Google Antigravity)'
global_is profile:reviewer
send -k Down g
expect '[x] Start automatically'
send -k Enter -k C-u second -k Enter s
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
    assert p["cwd"] == os.getcwd() and p["policy"] == "default"
PY
# Saving and selecting profiles must leave the original broker alone.
"$bm" list --json | python3 -c 'import json, sys; assert sum(p["type"]=="Service" for p in json.load(sys.stdin)) == 1'
"$bm" detach --name next-ui --size 100 28 -- "$bm" interface
expect 'Starting final' next-ui
expect 'idle · controller' next-ui
"$bm" interface -p 'profile check' </dev/null | grep -F 'Fake reply to profile check.'
send g
expect 'Cleared global agent final'
if "$bm" config get default-agent 2>/dev/null; then exit 1; fi
"$bm" detach --name empty-ui --size 80 24 -- "$bm" interface
expect 'idle · no agent' empty-ui
send g
expect 'final is now the global agent'
send d
expect 'Cleared global agent final'
if "$bm" config get default-agent 2>/dev/null; then exit 1; fi
expect 'idle · controller' next-ui
echo "test_agents_panel: PASS"
