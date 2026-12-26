#!/usr/bin/env bash
# Pane history must not implicitly start screen recording.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys"
unset BACKMUX_COMPOSITOR_STREAM_SOCK BACKMUX_RECORD_COMPOSITOR BACKMUX_RECORD_COMPOSITOR_FX
mkdir -p "$root"/{run,sys}
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT
"$bm" config set wizard skipped
"$bm" config set fx on
"$bm" config set fx-attach off
"$bm" config set fx-location off
"$bm" config set slide off

check_capture() {
    local name=$1 expected=$2
    shift 2
    export BACKMUX_COMPOSITOR_REC_PATH="$root/$name.pinot"
    "$bm" detach --name "$name" --size 120 30 -- "$bm" shell "$@" /bin/sh
    "$bm" wait "$name" --match '≡' --timeout 6000
    "$bm" send "$name" -k C-Space r
    "$bm" wait "$name" --match "R Capture $expected" --timeout 6000 || {
        "$bm" screenshot "$name" --ruler
        exit 1
    }
    if [[ $expected == Screen ]]; then
        if "$bm" screenshot "$name" | grep -F 'R Capture Screen + effects'; then exit 1; fi
    fi
    if [[ $expected == Off ]]; then
        test ! -e "$BACKMUX_COMPOSITOR_REC_PATH"
    else
        test -d "$BACKMUX_COMPOSITOR_REC_PATH"
        test -n "$(find "$BACKMUX_COMPOSITOR_REC_PATH" -type f -size +0c -print -quit)"
    fi
}

check_capture initial Off
test -z "$(find "$root" -name compositor-latest.path -print -quit)"
check_capture visual 'Screen + effects' --record-compositor-fx
check_capture again Off
check_capture clean Screen --record-compositor
"$bm" config set record-compositor on
check_capture saved Screen
check_capture disabled Off --no-record-compositor
echo "Compositor recording defaults and overrides passed"
