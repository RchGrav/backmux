#!/usr/bin/env bash
# End-to-end verification for `backmux send --mux` keyboard/text/paste input (#163)
# and latched non-modal Help topics across pane/panel focus changes (#164).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_mux_keys_help: SKIP (requires Unix sockets)"
    exit 0
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$root/backmux-test}"
BM="$(cd "$(dirname "$BM")" && pwd)/$(basename "$BM")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm-mux-keys-help.XXXXXXXX")"
export HOME="$tmp" XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_AGENT_REGISTRY_FILE="$tmp/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_TOKEN BACKMUX_RUN_ID BACKMUX_PARENT BACKMUX_STORE BACKMUX_VIEW_SESSION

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

fail() { echo "test_mux_keys_help: FAIL: $*" >&2; exit 1; }
bm() { env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_TOKEN -u BACKMUX_RUN_ID "$BM" "$@"; }

wait_for() {
    bm wait host --match "$1" --timeout 5000 >/dev/null || {
        bm screenshot host --ruler >&2 || true
        fail "timed out waiting for '$1'"
    }
}

assert_mux_has() {
    local snap
    snap="$(bm screenshot --mux)" || fail "screenshot --mux failed"
    grep -qF -- "$1" <<<"$snap" || {
        printf '%s\n' "$snap" >&2
        fail "expected '$1' in screenshot --mux"
    }
}

assert_mux_lacks() {
    local snap
    snap="$(bm screenshot --mux)" || fail "screenshot --mux failed"
    if grep -qF -- "$1" <<<"$snap"; then
        printf '%s\n' "$snap" >&2
        fail "did not expect '$1' in screenshot --mux"
    fi
}

mkdir -p "$tmp/project"
cd "$tmp/project"
bm config set wizard skipped >/dev/null
bm config set slide off >/dev/null
bm config set fx-location off >/dev/null

bm detach --name host --size 120 34 -- "$BM" shell --name p1 /bin/sh >/dev/null
wait_for '┥ p1 ┝'
bm open --name p2 -- /bin/sh -c 'echo P2-READY; exec cat' >/dev/null
wait_for 'P2-READY'

# 1. Invalid key names are rejected before any terminal request is sent.
if bm send --mux -k NotARealKey 2>/dev/null; then
    fail "expected unknown key to fail"
fi

# 2. `backmux send --mux -k C-Space ?` opens Help directly on the prefix topic.
bm send --mux -k C-Space '?'
wait_for 'Press a key   Esc to dismiss'
assert_mux_has 'Second press sends Ctrl-Space'

# 3. Unfocusing Help by clicking another pane and opening Window Panel / scrollback
#    via `--mux` keeps Help latched on its opened topic instead of hijacking it.
bm send --mux --mouse click,5,4
wait_for 'Press Ctrl-Space + key'
assert_mux_has 'Second press sends Ctrl-Space'

bm send --mux -k C-Space w
wait_for 'Window Panel'
assert_mux_has 'Second press sends Ctrl-Space'
assert_mux_lacks 'Paste it at the selected subquad'

bm send --mux --mouse click,115,1
wait_for 'Press Ctrl-Space + key'
bm send --mux --keys 'C-Space PageUp'
assert_mux_has 'Second press sends Ctrl-Space'
assert_mux_lacks 'Scrollback - Select and copy text'
bm send --mux -k Escape
bm send --mux -k C-Space w
assert_mux_lacks 'Window Panel · zone'

# 4. Refocusing Help preserves its latched topic; Tab / S-Tab explicitly cycle topics;
#    Escape dismisses Help cleanly.
bm send --mux -k C-Space '?'
wait_for 'Press a key   Esc to dismiss'
assert_mux_has 'Second press sends Ctrl-Space'

bm send --mux -k Tab
wait_for 'Paste it at the selected subquad'
assert_mux_lacks 'Second press sends Ctrl-Space'

bm send --mux -k S-Tab
wait_for 'Second press sends Ctrl-Space'
assert_mux_lacks 'Paste it at the selected subquad'

bm send --mux -k Escape
assert_mux_lacks 'Press a key   Esc to dismiss'
assert_mux_lacks 'Second press sends Ctrl-Space'

# 5. Opening Help from Window Panel latches Window Panel's topic across pane clicks.
bm send --mux -k C-Space w
wait_for 'Window Panel'
bm send --mux '?'
wait_for 'Paste it at the selected subquad'
bm send --mux --mouse click,5,4
wait_for 'Press Ctrl-Space + key'
assert_mux_has 'Paste it at the selected subquad'
assert_mux_lacks 'Second press sends Ctrl-Space'
bm send --mux -k C-Space '?' -k Escape
assert_mux_lacks 'Paste it at the selected subquad'
bm send --mux -k C-Space w

# 6. Literal text, `--text`, `--enter`, and multi-chunk `--paste` (>64 bytes) work via `--mux`.
bm send --mux --mouse click,115,1
bm send --mux 'MUX_LIT_' --text '-DASH' --enter
bm wait p2 --match 'MUX_LIT_-DASH' --timeout 5000 >/dev/null || fail "literal/--text/--enter missing in p2"

long_paste='PASTE_CHUNK_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklmnopqrstuvwxyz_END'
bm send --mux --paste "$long_paste" -k Enter
bm wait p2 --match "$long_paste" --timeout 5000 >/dev/null || fail "chunked --paste missing in p2"

echo "test_mux_keys_help: PASS"
