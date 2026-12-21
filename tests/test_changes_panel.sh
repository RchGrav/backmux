#!/usr/bin/env bash
# Drive the floating Agents panel Changes tab through a terminal after ACP removal (BM-61).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_changes_panel: SKIP (requires Unix sockets)"
    exit 0
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
bm="${BACKMUX_TEST_BIN:-$root/backmux-test}"
bm="$(cd "$(dirname "$bm")" && pwd)/$(basename "$bm")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm-panel.XXXXXXXX")"
export HOME="$tmp" XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_AGENT_REGISTRY_FILE="$tmp/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT BACKMUX_STORE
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
mkdir "$tmp/project"
cd "$tmp/project"
printf '{"version":"test","agents":[]}\n' > "$BACKMUX_AGENT_REGISTRY_FILE"
expect() {
    "$bm" wait host --match "$1" --timeout 6000 >/dev/null || {
        "$bm" screenshot host --ruler >&2
        exit 1
    }
}
send() { "$bm" send host "$@"; }
"$bm" config set wizard skipped
"$bm" config set chat-name tester
"$bm" detach --name host --size 120 40 -- "$bm" shell --name starter /bin/sh
expect starter
send -k C-Space A
expect 'Agents'
send -k Tab
expect 'Changes'
expect 'No agent file changes recorded in this store yet.'
# Drag the resize handle to widen the floating window, then verify close.
read -r x y < <("$bm" screenshot host | python3 -c '
import sys
for y, row in enumerate(sys.stdin):
    if "◢" in row:
        print(row.index("◢"), y)
        break')
send --mouse "press,$x,$y" --mouse drag,110,34 --mouse release,110,34
expect 'Changes'
send -k Tab
expect 'NAME'
send -k Escape
expect starter
echo "test_changes_panel: PASS"
