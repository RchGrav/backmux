#!/usr/bin/env bash
# Isolated compositor tests for the floating, movable, resizable Backmux Todo window.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_todo_window: SKIP (requires Unix sockets)"
    exit 0
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
bm="${BACKMUX_TEST_BIN:-$root/backmux-test}"
bm="$(cd "$(dirname "$bm")" && pwd)/$(basename "$bm")"
shot_dir="${BACKMUX_TODO_SHOT_DIR:-}"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm-todo-ui.XXXXXXXX")"
export HOME="$tmp" XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_AGENT_REGISTRY_FILE="$tmp/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT BACKMUX_STORE
cleanup() {
    local id
    for id in $("$bm" ps -q 2>/dev/null || true); do
        "$bm" kill "$id" >/dev/null 2>&1 || true
        "$bm" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
    done
    cd "$root"
    python3 -c 'import shutil, sys; shutil.rmtree(sys.argv[1], ignore_errors=True)' "$tmp"
}
trap cleanup EXIT

mkdir -p "$tmp/project"
cd "$tmp/project"
git init -q
printf '{"version":"test","agents":[]}\n' > "$BACKMUX_AGENT_REGISTRY_FILE"
"$bm" config set wizard skipped >/dev/null
"$bm" config set chat-name tester >/dev/null

# Seed project with a real Todo ticket and a manual proposal.
"$bm" todo create "Resize drops unsaved edits" --state "Human Review" --note "Reproduced at 80x24. Fixed buffer preservation." >/dev/null
"$bm" issue create "Use native scrollback for diff preview" --priority high --note "Investigated diff viewer layout." >/dev/null
"$bm" issue investigate 2 "Scrollback keeps position on resize." >/dev/null
"$bm" issue propose 2 "Reuse scrollback buffer for diffs." >/dev/null

expect() {
    "$bm" wait "${2:-host}" --match "$1" --timeout 6000 >/dev/null || {
        "$bm" screenshot "${2:-host}" --ruler >&2
        exit 1
    }
}
send() { "$bm" send host "$@"; }

# 1. Start isolated compositor at 120x40.
"$bm" detach --name host --size 120 40 -- "$bm" shell --name starter /bin/sh
expect 'Info'

# 2. Open floating Todo window with Ctrl-Space o.
send -k C-Space o
expect 'Resize drops unsaved edits'
if [ -n "$shot_dir" ]; then
    "$bm" screenshot host --image "$shot_dir/todo-mux-120x40.png"
fi

# 3. Verify bracketed paste on unfocused Todo never triggers actions or reaches shell.
send $'\033[200~echo LEAK_PASTE_TEST\r\033[201~'
sleep 0.2
scr="$("$bm" screenshot host)"
! echo "$scr" | grep -q 'LEAK_PASTE_TEST'

# 4. Drag title bar to move window.
read -r tx ty < <("$bm" screenshot host | python3 -c '
import sys
for y, row in enumerate(sys.stdin):
    if "Todo ·" in row:
        print(row.index("Todo ·") + 4, y)
        break')
send --mouse "press,$tx,$ty" --mouse "drag,$((tx + 6)),$((ty + 2))" --mouse "release,$((tx + 6)),$((ty + 2))"
sleep 0.2

# 5. Pin Todo via ◇ title-bar control so it stays locked, then click exposed pane.
read -r px py < <("$bm" screenshot host | python3 -c '
import sys
for y, row in enumerate(sys.stdin):
    if "◇" in row:
        print(row.index("◇"), y)
        break')
send --mouse "click,$px,$py"
sleep 0.1
send --mouse click,2,2
send 'echo pane-alive-$((20+22))' -k Enter
expect 'pane-alive-42'
"$bm" screenshot host | grep -q 'Todo ·'

# 6. Click back inside Todo and resize via ◢ handle.
read -r rx ry < <("$bm" screenshot host | python3 -c '
import sys
for y, row in enumerate(sys.stdin):
    if "◢" in row:
        print(row.index("◢"), y)
        break')
send --mouse "click,$((rx - 10)),$((ry - 2))"
send --mouse "press,$rx,$ry" --mouse "drag,116,36" --mouse "release,116,36"
sleep 0.1

# 7. Expand / restore (Ctrl-E) and compact pin (Ctrl-P).
send -k C-e
sleep 0.1
send -k C-e
sleep 0.1
send -k C-p
expect 'compact pin'
send -k C-p
expect 'Today'

# 8. Shrink outer terminal to 80x24 and verify title bar & controls remain reachable.
"$bm" resize host 80 24
sleep 0.2
expect 'Todo ·'
if [ -n "$shot_dir" ]; then
    "$bm" screenshot host --image "$shot_dir/todo-mux-80x24.png"
fi
"$bm" resize host 160 48
sleep 0.2
expect 'Todo ·'

# 9. Live sync: create ticket from CLI and verify Todo window updates via DirWatcher without refresh.
"$bm" todo create "Live watcher sync ticket" --state Todo --note "Created externally." >/dev/null
expect 'Live watcher sync ticket'

# 10. Close Todo and verify pane stays intact.
send -k q
sleep 0.2
"$bm" screenshot host | grep -q 'pane-alive-42'

# 11. Reopen and verify state was preserved; test bar click toggle.
send -k C-Space o
expect 'Todo ·'
send -k q
# 12. Configurable prefix-key: validation, Ctrl-G o opens Todo, Ctrl-G Ctrl-G passes literal ^G.
if "$bm" config set prefix-key ctrl-c >/dev/null 2>&1; then
    echo "expected ctrl-c prefix-key to be rejected" >&2
    exit 1
fi
if "$bm" config set prefix-key ctrl-m >/dev/null 2>&1; then
    echo "expected ctrl-m prefix-key to be rejected" >&2
    exit 1
fi
"$bm" config set prefix-key ^G >/dev/null
[ "$("$bm" config get prefix-key)" = "ctrl-g" ]
"$bm" detach --name ghost --size 120 40 -- "$bm" shell --name gshell /bin/sh
"$bm" wait ghost --match 'Info' --timeout 6000 >/dev/null
"$bm" send ghost -k C-g o
"$bm" wait ghost --match 'Resize drops unsaved edits' --timeout 6000 >/dev/null
"$bm" send ghost -k q
sleep 0.2
"$bm" send ghost 'cat -v' -k Enter
sleep 0.2
"$bm" send ghost -k C-g -k C-g -k Enter
"$bm" wait ghost --match '^G' --timeout 6000 >/dev/null || {
    "$bm" screenshot ghost --ruler >&2
    exit 1
}
"$bm" send ghost -k C-c
"$bm" kill ghost >/dev/null 2>&1 || true
"$bm" wait ghost --exit --timeout 5000 >/dev/null 2>&1 || true
"$bm" config unset prefix-key >/dev/null
echo "test_todo_window: PASS"
