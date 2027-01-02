#!/usr/bin/env bash
# Verify inert config compatibility for retired weather settings (zero network/threads).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys"
mkdir -p "$root"/{run,sys}
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT
"$bm" config set wizard skipped
for query in 'Cambridge, MA' 'New York' 02139 '40,-75' off auto; do
    "$bm" config set fx-location "$query"
    test "$("$bm" config get fx-location)" = "$query"
done
if "$bm" config set fx-location '30,181' >/dev/null 2>&1; then
    echo "expected invalid coordinates to be rejected" >&2
    exit 1
fi
"$bm" config set fx-location off
"$bm" config set fx-attach off
"$bm" config set slide off
"$bm" detach --size 120 26 --name host -- "$bm" shell /bin/sh
"$bm" wait host --regex '≡' --timeout 6000
if "$bm" screenshot host | grep -Eq 'Weather| WX |ALERT'; then exit 1; fi
echo "Retired weather config stubs passed"
