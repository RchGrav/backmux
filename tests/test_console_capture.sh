#!/usr/bin/env bash
# Verify legacy compositor screen-capture flags remain accepted as inert no-ops
# (per-pane canonical Pinot v8 recording is the sole recording path).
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
"$bm" config set record-compositor on
test "$("$bm" config get record-compositor)" = on
export BACKMUX_COMPOSITOR_REC_PATH="$root/retired.pinot"
"$bm" detach --name captest --size 100 26 -- "$bm" shell --record-compositor --record-compositor-fx /bin/sh
"$bm" wait captest --match '≡' --timeout 6000
test ! -e "$BACKMUX_COMPOSITOR_REC_PATH"
echo "Retired compositor capture flags accepted cleanly as no-ops"
