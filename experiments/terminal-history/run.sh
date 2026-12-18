#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cargo build --locked --release -p libth
target=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
rustc --edition=2021 -C panic=abort -O experiments/terminal-history/main.rs \
    --extern "th=$target/release/libth.rlib" -L "dependency=$target/release/deps" -o "$out/probe"
"$out/probe" "$out" "$@"

if [[ " $* " == *" --capture "* && " $* " == *" --strict "* ]]; then
    if (( EUID == 0 )); then
        echo "Skipping isolated HOME storage checks as root" >&2
    else
        python3 experiments/terminal-history/storage.py "$out/probe"
    fi
fi
