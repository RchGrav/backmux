#!/usr/bin/env bash
# Root's own use of Backmux (the root CI lane): a launch into the system store
# gets HOME from the account, the chat name can be set before root has a
# personal store, and a native PTY process runs in the system store.
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
    echo "=== test_root.sh: SKIP (runs as root only) ==="
    exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
BM="$(cd "$(dirname "$BM")" && pwd)/$(basename "$BM")"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-root-test.XXXXXX")"
export HOME="$TMP/home" BACKMUX_TEST_SYSTEM_STATE_DIR="$TMP/system"
unset XDG_STATE_HOME XDG_CONFIG_HOME BACKMUX_ID BACKMUX_NAME
mkdir -p "$HOME"
cleanup() {
    for id in $("$BM" ps 2>/dev/null | awk 'NR > 1 { print $1 }'); do "$BM" end "$id" >/dev/null 2>&1 || true; done
    rm -rf "$TMP"
}
trap cleanup EXIT
fail() { echo "test_root: FAIL: $*" >&2; exit 1; }

# 1. A root launch starts from a clean environment that still has HOME.
want="$(getent passwd 0 | cut -d: -f6)"
"$BM" detach --name home-check -- sh -c 'echo "HOME=[$HOME]"; exec sleep 30' >/dev/null || fail "detach failed"
"$BM" wait home-check --match 'HOME=[' --timeout 5000 >/dev/null || fail "home-check printed nothing"
"$BM" screenshot home-check | grep -qF "HOME=[$want]" || fail "HOME is not $want: $("$BM" screenshot home-check | head -1)"

# 2. The chat name can be set before root's personal store exists.
"$BM" config set chat-name roottest >/dev/null || fail "config set chat-name failed"
[ "$("$BM" config get chat-name)" = "roottest" ] || fail "chat-name was not saved"
"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"

# 3. Root's native PTY process runs in the system store and supports wait/send/screenshot.
"$BM" detach --name rootagent -- /bin/sh -c 'echo ROOT-READY; read -r line; echo "GOT:$line"; exec sleep 30' >/dev/null || fail "detach rootagent failed"
"$BM" wait rootagent --match 'ROOT-READY' --timeout 8000 >/dev/null || fail "rootagent did not start: $("$BM" screenshot rootagent)"
"$BM" send rootagent 'ok' --enter >/dev/null
"$BM" wait rootagent --match 'GOT:ok' --timeout 8000 >/dev/null || fail "rootagent did not receive input: $("$BM" screenshot rootagent)"

echo "test_root: PASS (clean launch HOME, chat-name without a store, native PTY in system store)"
