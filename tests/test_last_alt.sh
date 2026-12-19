#!/usr/bin/env bash
# Keep the last alternate screen independently of how the PTY groups writes.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys"
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT

check_frame() {
    "$bm" screenshot "$name" --last-alt --json | python3 -c '
import json,sys
s=json.load(sys.stdin)
assert s["alt_screen"], s
assert s["lines"][0].startswith("latest"), s
assert s["cursor"]["col"] == 6, s["cursor"]
'
}

for mode in 1049 1047 47; do
    for group in batched split; do
        name="alt-$mode-$group"
        "$bm" detach --name "$name" --size 80 24 -- python3 -c '
import os, sys, tty
tty.setraw(0)
seq = b"\033[?" + sys.argv[1].encode()
enter, leave = seq+b"h\033[H", seq+b"l"
data = enter+b"earlier"+leave+enter+b"latest"
if sys.argv[2] == "split":
    os.write(1, data+leave[:-1])
    os.read(0, 1)
    data, leave = b"", leave[-1:]
os.write(1, data+leave+b"\033[Hnormal")
os.read(0, 1)
' "$mode" "$group" >/dev/null
        if [[ $group == split ]]; then
            # Seeing the text before the last byte forces two separate reads.
            "$bm" wait "$name" --match latest --timeout 5000
            "$bm" send "$name" x
        fi
        "$bm" wait "$name" --match normal --timeout 5000
        check_frame
        "$bm" send "$name" x
        "$bm" wait "$name" --exit --timeout 5000
        check_frame
    done
done
echo "Last alternate screen passed for batched and split transitions"
