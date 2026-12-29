#!/usr/bin/env bash
# Check actual bottom-bar labels and hit targets in isolated nested consoles.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_bar_controls: SKIP (requires Unix sockets)"
    exit 0
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$root/backmux-test}"
BM="$(cd "$(dirname "$BM")" && pwd)/$(basename "$BM")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm-controls.XXXXXXXX")"
export HOME="$tmp" XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_AGENT_REGISTRY_FILE="$tmp/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_TOKEN BACKMUX_RUN_ID BACKMUX_PARENT BACKMUX_STORE

cleanup() {
    local id
    for id in $("$BM" ps -q 2>/dev/null || true); do
        "$BM" kill "$id" >/dev/null 2>&1 || true
        "$BM" wait "$id" --exit --timeout 4000 >/dev/null 2>&1 || true
    done
    cd "$root"
    python3 -c 'import shutil, sys; shutil.rmtree(sys.argv[1], ignore_errors=True)' "$tmp"
}
trap cleanup EXIT

fail() { echo "test_bar_controls: FAIL: $*" >&2; exit 1; }
bm() { env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_TOKEN -u BACKMUX_RUN_ID "$BM" "$@"; }

mkdir -p "$tmp/project"
cd "$tmp/project"
git init -q
bm config set wizard skipped >/dev/null
bm config set chat-name tester >/dev/null
bm config set fx-location off >/dev/null
bm config set agents fakeagent >/dev/null
bm config set bar-layout 'L:windows,zones;R:server,records,stats' >/dev/null
printf '#!/bin/sh\nexec /bin/sh\n' > "$tmp/fakeagent"
chmod +x "$tmp/fakeagent"

for size in '80 24' '120 40'; do
    read -r cols rows <<<"$size"
    target="host$cols"
    program=/bin/sh
    if [[ $cols == 120 ]]; then program="$tmp/fakeagent"; fi
    bm detach --name "$target" --size "$cols" "$rows" -- "$BM" shell --name "pane$cols" "$program" >/dev/null
    wait_for() {
        bm wait "$target" --match "$1" --timeout 5000 >/dev/null ||
            { bm screenshot "$target" --ruler >&2; fail "missing $1 at $size"; }
    }
    wait_for ' Server '
    if [[ $cols == 120 ]]; then wait_for ' Chat '; fi
    bar=$(bm screenshot "$target" | tail -1)
    printf '%s %s\n' "$size" "$bar"
    [[ $bar != *DRAIN* && $bar != *Weather* ]] || fail "$bar"
    if [[ $cols == 80 ]]; then [[ $bar != *' Chat '* ]] || fail "chat shown for ordinary shell"; fi
    if [[ $cols == 120 ]]; then
        bm send "$target" --mouse "click,6,$((rows-1))" >/dev/null
        wait_for 'chat ->'
        bm send "$target" --mouse "click,6,$((rows-1))" >/dev/null
    fi
    x=$(python3 -c 'import sys; print(sys.argv[1].index("Server")+1)' "$bar")
    bm send "$target" --mouse "click,$x,$((rows-1))" >/dev/null
    wait_for 'Server — Web & ACME'
    bm send "$target" -k Escape >/dev/null
    bm send "$target" --mouse "click,2,$((rows-1))" >/dev/null
    wait_for 'Weather'
    bm send "$target" --text w >/dev/null
    wait_for 'Local weather'
    bm send "$target" -k Escape >/dev/null
    bm send "$target" --mouse "click,2,$((rows-1))" >/dev/null
    wait_for 'Buttons...'
    bm send "$target" --text b >/dev/null
    wait_for 'Chat (auto with agents)'
    wait_for 'Drain (water scenes)'
    bm send "$target" -k Up -k Up -k Space -k Escape >/dev/null
    wait_for ' Weather '
    if [[ $cols == 120 ]]; then
        bm send "$target" --mouse "click,2,$((rows-1))" >/dev/null
        wait_for 'Buttons...'
        bm send "$target" --text b >/dev/null
        wait_for 'Button Manager'
        bm send "$target" -k Down -k Space -k Space -k Escape >/dev/null
        bm wait "$target" --match ' Server ' --timeout 5000 >/dev/null
        bm detach --name restored --size 100 30 -- "$BM" shell --name again "$tmp/fakeagent" >/dev/null
        bm wait restored --match ' Server ' --timeout 5000 >/dev/null
        restored=$(bm screenshot restored | tail -1)
        [[ $restored != *' Chat '* && $restored == *' Weather '* ]] || fail "$restored"
    fi
    bm config set bar-layout 'L:windows,zones;R:server,records,stats' >/dev/null
done

# Moving, resizing and reopening Records preserve the user's dimensions.
bm send "$target" -k C-Space -k r
wait_for 'Rec size'
id=$(bm inspect --format '{{.Id}}' pane120)
bytes=$(python3 - "$XDG_STATE_HOME/backmux" "$id" <<'PYBYTES'
import pathlib, sys
root, ident = pathlib.Path(sys.argv[1]), sys.argv[2]
parts = [root / (ident + '.runs')]
pinot_dir = root / (ident + '.pinot')
if pinot_dir.is_dir():
    parts.extend(p for p in pinot_dir.rglob('*') if p.is_file())
stats = [p.stat() for p in parts if p.is_file()]
print(sum({(s.st_dev, s.st_ino): s.st_blocks * 512 for s in stats}.values()))
PYBYTES
)
[[ $bytes -gt 0 ]] || fail "missing recording for pane120"
wait_for "Rec $bytes B"
bm send "$target" --mouse press,23,8 --mouse drag,12,3 --mouse release,12,3
bm send "$target" --mouse press,93,24 --mouse drag,114,31 --mouse release,114,31
check_frame() {
    bm wait "$target" --idle 100 --timeout 4000 >/dev/null
    bm screenshot "$target" | python3 -c '
import sys
lines = sys.stdin.read().splitlines()
assert lines[3].index("Record Manager ·") == 5, lines[3]
assert lines[31].index("◢") == 114, lines[31]
' || { bm screenshot "$target" --ruler >&2; fail "Records geometry"; }
}
check_frame
bm send "$target" -k Tab
check_frame
bm send "$target" -k Escape -k C-Space -k r
check_frame
bm send "$target" --mouse click,107,3 --mouse click,1,35
check_frame
# Unpin Records and click the single pane: Records stays where the user placed it (row 3), never auto-dodging or auto-shelving.
bm send "$target" --mouse click,107,3 --mouse click,1,35
bm wait "$target" --idle 150 --timeout 4000 >/dev/null
read -r sx sy < <(bm screenshot "$target" | python3 -c '
import sys
rows = sys.stdin.read().splitlines()
assert "Record Manager" in rows[3], f"expected Records to stay at row 3, got:\n{rows[0]}\n{rows[3]}"
print(rows[3].index("−"), 3)')
# Click '−' to shelve Records -> 1-click ' Records ' pill appears on the left side of the bar.
bm send "$target" --mouse "click,$sx,$sy"
x=""
for _ in $(seq 1 40); do
    bar=$(bm screenshot "$target" | tail -1)
    if x=$(python3 -c 'import sys; i = sys.argv[1].index(" Records "); assert i < 50; print(i+2)' "$bar" 2>/dev/null); then
        break
    fi
    bm wait "$target" --idle 50 --timeout 200 >/dev/null || true
done
[ -n "$x" ] || { bm screenshot "$target" --ruler >&2; fail "missing left-side shelved Records pill: $bar"; }
bm send "$target" --mouse "click,$x,39"
check_frame
