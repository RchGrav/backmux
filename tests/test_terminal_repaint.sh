#!/usr/bin/env bash
# A primary terminal can erase and repopulate scrollback on SIGWINCH.
set -euo pipefail
. "$PWD/tests/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_terminal_repaint: SKIP (requires Unix sockets)"
    exit 0
fi

root=$PWD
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

fail() { echo "test_terminal_repaint: FAIL: $*" >&2; exit 1; }
bm() { env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_TOKEN -u BACKMUX_RUN_ID "$BM" "$@"; }

mkdir -p "$tmp/project"
cd "$tmp/project"
git init -q
bm config set wizard skipped >/dev/null
bm config set chat-name tester >/dev/null
bm config set fx-location off >/dev/null
cat >"$tmp/show" <<'END'
#!/usr/bin/python3
import os, signal
def size(*args):
    width = os.get_terminal_size(0).columns
    print("\033[2J\033[3J\033[H", end="")
    for row in range(10980):
        print(f"width{width}-row{row:03}")
    print(f"prompt-{width}", flush=True)
# Darwin discards a default-ignored SIGWINCH even when it is blocked.
signal.signal(signal.SIGWINCH, lambda *_: None)
signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGWINCH})
size()
while True:
    signal.sigwait({signal.SIGWINCH})
    size()
END
chmod +x "$tmp/show"
bm detach --name host --size 110 35 -- "$BM" shell --name child "$tmp/show"
bm wait host --match prompt-110 --timeout 5000 || { bm screenshot host --ruler; bm screenshot child --ruler; exit 1; }
for width in 84 100; do
    bm resize host "$width" 29
    bm wait host --match "prompt-$width" --timeout 5000 || { bm screenshot host --ruler; bm screenshot child --ruler; exit 1; }
    # Hide only the disposable test recordings before opening history.
    if [ "$width" = 84 ]; then
        test -n "$(find "$tmp" \( -name '*.pinot' -o -name '*.th6' \) -print -quit)" || fail "missing test recording"
    fi
    find "$tmp" \( -name '*.pinot' -o -name '*.th6' \) -prune -exec mv '{}' '{}.hidden' \;
    bm send host --mouse scroll-up,10,4
    bm wait host --match "width$width-row10952" --timeout 2000 || { bm screenshot host --ruler; exit 1; }
    bm screenshot host | sed -n "2p"
    bm send host -k End
    bm wait host --match "prompt-$width" --timeout 3000
    bm send host -k S-PageUp -k Home
    bm wait host --match "width$width-row000" --timeout 3000 || { bm screenshot host --ruler; exit 1; }
    bm screenshot host | sed -n "1,4p"
    bm send host -k End
    bm wait host --match "prompt-$width" --timeout 3000
done
