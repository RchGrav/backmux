#!/usr/bin/env bash
# Native panes must use one recording writer across playback and export.
set -euo pipefail
. "$PWD/tests/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_pinot_capture: SKIP (requires Unix sockets)"
    exit 0
fi

root=$PWD
BM="${BACKMUX_TEST_BIN:-$root/backmux-test}"
BM="$(cd "$(dirname "$BM")" && pwd)/$(basename "$BM")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm-pinot.XXXXXXXX")"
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

fail() { echo "test_pinot_capture: FAIL: $*" >&2; exit 1; }
bm() { env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_TOKEN -u BACKMUX_RUN_ID "$BM" "$@"; }

mkdir -p "$tmp/project"
cd "$tmp/project"
git init -q
bm config set wizard skipped >/dev/null
bm config set chat-name tester >/dev/null
bm config set fx-location off >/dev/null
bm detach --name fixture --size 80 12 -- /bin/sh -c 'echo BEGIN; sleep 0.3; echo FINISH'
bm wait fixture --exit --timeout 5000
store="$XDG_STATE_HOME/backmux"
test -z "$(find "$store" -name '*.th6*' -print -quit)" || fail "found Format 6 capture"
recording=$(find "$store" -type d -name '*.pinot' -print -quit)
test -n "$recording" || fail "no Pinot recording"
bm holder inspect "$recording"
bm export fixture "$tmp/archive.pinot"
bm holder inspect "$tmp/archive.pinot"
bm export fixture "$tmp/output.txt"
grep -q BEGIN "$tmp/output.txt" && grep -q FINISH "$tmp/output.txt" || fail "missing transcript"
bm detach --size 80 12 --name viewer -- "$BM" manager play fixture
bm wait viewer --match PAUSED --timeout 5000
bm send viewer -k End
bm wait viewer --match FINISH --timeout 3000
bm screenshot viewer --ruler

# Immediate exit must still flush the ordered pointer reports in that beat.
bm detach --name clicks --size 80 16 -- python3 -c '
import os, tty
tty.setraw(0)
os.write(1,b"\033[?1003h\033[?1006h\033[HReady")
data=b""
while data.count(b"M")+data.count(b"m") < 5:
    data+=os.read(0,4096)
'
for run in 1 2; do
    if [ "$run" = 2 ]; then bm manager relaunch clicks; fi
    bm wait clicks --match Ready --timeout 5000
    bm send clicks --mouse press,5,3 --mouse release,5,3 --mouse press,11,6 \
        --mouse release,11,6 --mouse move,19,8
    bm wait clicks --exit --timeout 5000
    bm manager export clicks html "$tmp/clicks$run.html" "$run"
    node - "$tmp/clicks$run.html" "$root" <<'JS'
const [file,root]=process.argv.slice(2);
const page=require(root+'/tests/html_page.js')(file,root+'/crates/libth/web');
const reports=[];
for (const block of page.recording.arch.blocks) for (const rec of block.map.values())
    for(const op of rec.ops) if(op.reports)
        for(let i=0;i<op.reports.length;i+=8){
            const b=op.reports;
            reports.push([b[i],b[i+1],b[i+4]+256*b[i+5],b[i+6]+256*b[i+7]]);
        }
const assert=require('node:assert/strict');
assert.deepEqual(reports,[[1,0,5,3],[2,0,5,3],[1,0,11,6],[2,0,11,6],[0,3,19,8]]);
const p=page.recording.pointerAt(page.head.to);
assert.deepEqual([p.x,p.y,p.held],[19.5,8.5,0]);
JS
done

if [ -n "${CHROMIUM:-}" ]; then
    bm detach --name gaps --size 80 12 -- /bin/sh -c 'echo BEGIN; sleep 4; echo MIDDLE; sleep 4; echo FINISH'
    bm wait gaps --exit --timeout 14000
    bm export gaps "$tmp/gaps.html"
    node "$root/tests/check_pinot_idle.cjs" "$tmp/gaps.html"
fi
