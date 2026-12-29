#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
# Let Cargo select libth and its exact transitive dependencies together.
# Keep the outer C test flags out of Rust dependencies, as in the Makefile.
unset CFLAGS
CARGO_PROFILE="${CARGO_PROFILE:-dev-fast}"
cargo_profile_dir="$CARGO_PROFILE"
[ "$CARGO_PROFILE" = "dev" ] && cargo_profile_dir="debug"
target=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
probe="$target/$cargo_profile_dir/examples/terminal-history"
if [ "${BACKMUX_SKIP_BUILD:-0}" != "1" ] || [ ! -x "$probe" ]; then
    cargo build --locked --profile "$CARGO_PROFILE" -p backmux --example terminal-history
fi
"$probe" "$out" "$@"

if [[ " $* " == *" --capture "* && " $* " == *" --strict "* ]]; then
    if (( EUID == 0 )); then
        echo "Skipping isolated HOME storage checks as root" >&2
    else
        python3 experiments/terminal-history/storage.py "$probe"
    fi
fi
