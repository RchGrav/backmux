#!/usr/bin/env bash
# Drive the Agents panel through a terminal with a local change log.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_changes_panel: SKIP (agent brokers require Unix sockets)"
    exit 0
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
bm="${BACKMUX_TEST_BIN:-$root/backmux-test}"
bm="$(cd "$(dirname "$bm")" && pwd)/$(basename "$bm")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm-panel.XXXXXXXX")"
export HOME="$tmp" XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_ACP_REGISTRY_FILE="$tmp/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT BACKMUX_STORE
cleanup() {
    local id
    # The test fixture contains just the fields read by the Changes panel.
    if [ -f "$XDG_STATE_HOME/backmux/123456abcdef.json" ]; then
        rm -- "$XDG_STATE_HOME/backmux/123456abcdef.json"
    fi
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
printf '{"version":"test","agents":[]}\n' > "$BACKMUX_ACP_REGISTRY_FILE"
store="$XDG_STATE_HOME/backmux"
mkdir -p "$store/logs"
path="src/a-long-directory-name/and-another-long-directory-name/test-modules/browser/fixtures/component/review.rs"
mkdir -p "$(dirname "$path")"
printf 'unchanged\nnew first\nnew second\n' > "$path"
python3 - "$store" "$path" <<'PY'
import json, sys
from pathlib import Path

store, path = sys.argv[1:]
broker = "123456abcdef"
record = dict(id=broker, name="demo", argv=["backmux", "acp", "_serve", "--agent", "codex-acp", "--cwd", str(Path.cwd()), "--", "demo"])
Path(store, broker + ".json").write_text(json.dumps(record))
with Path(store, "logs", broker + ".acp.1").open("w") as log:
    for i, word in enumerate(["first", "second", "failed"]):
        call = dict(sessionUpdate="tool_call", toolCallId=str(i), kind="edit", status="pending",
                    rawInput=dict(path=path if i < 2 else "failed", old_text="old "+word, new_text="new "+word))
        update = dict(sessionUpdate="tool_call_update", toolCallId=str(i), status="completed",
                      rawOutput=dict(success=i < 2))
        for seq, event in enumerate([call, update], start=2*i+1):
            msg = dict(method="session/update", params=dict(sessionId="s", update=event))
            print(json.dumps(dict(dir="a2c", seq=seq, ts_ms=100, msg=msg)), file=log)
PY
expect() {
    "$bm" wait host --match "$1" --timeout 6000 >/dev/null || {
        "$bm" screenshot host --ruler >&2
        exit 1
    }
}
send() { "$bm" send host "$@"; }
"$bm" config set wizard skipped
"$bm" config set chat-name tester
"$bm" detach --name host --size 200 50 -- "$bm" shell --name starter /bin/sh
expect starter
send -k C-Space A
expect 'Changes (1)'
send -k Tab
expect 'Codex'
send -k Enter
expect 'Changes · demo via Codex'
expect '▸ …'
expect 'review.rs'
# Drag the visible handle beyond the default width, then verify the saved size.
read -r x y < <("$bm" screenshot host | python3 -c '
import sys
for y, row in enumerate(sys.stdin):
    if "◢" in row:
        print(row.index("◢"), y)
        break')
send --mouse "press,$x,$y" --mouse drag,197,47 --mouse release,197,47
expect "▸ $path"
send -k Enter
expect 'old first'
expect 'new second'
send b
expect 'old second'
send a
expect 'new first'
send -k BSpace
expect "▸ $path"
send -k Escape -k C-Space A -k Tab -k Enter
expect "▸ $path"
# The full path remains accessible when only the filename fits in the list.
send --mouse press,197,47 --mouse drag,89,23 --mouse release,89,23
expect 'v 1/'
send v
expect 'v 2/'
expect 'review.rs'
# Append a full-text diff, a metadata-only operation and a confirmed move.
python3 - "$store/logs/123456abcdef.acp.1" <<'PY'
import json, sys
event = dict(sessionUpdate="tool_call", toolCallId="more", kind="edit", status="completed", content=[
    dict(type="diff", path="full.txt", oldText="previous line", newText="next line"),
    dict(type="diff", changes=[dict(path="asset.bin", operation="modify", fileType="binary")])])
msg = dict(method="session/update", params=dict(sessionId="s", update=event))
with open(sys.argv[1], "a") as log:
    print(json.dumps(dict(dir="a2c", seq=7, ts_ms=110, msg=msg)), file=log)
    command = "cd /fixture && git mv before after && test -f after"
    event = dict(sessionUpdate="tool_call", toolCallId="move", kind="execute", status="completed",
                 rawInput=dict(commands=[command]), rawOutput=[dict(query=command, success=True)])
    msg = dict(method="session/update", params=dict(sessionId="s", update=event))
    print(json.dumps(dict(dir="a2c", seq=8, ts_ms=111, msg=msg)), file=log)
PY
expect 'Changes (4)'
expect 'reported'
send -k Down -k Enter
expect 'previous line'
expect 'next line'
send -k BSpace -k Down -k Enter
expect 'without a usable'
send -k BSpace -k Down
expect 'Moved'
expect '/fixture/before → /fixture/after'
send -k Enter
expect 'without a usable'
expect '/fixture/before → /fixture/after'
echo "test_changes_panel: PASS"
