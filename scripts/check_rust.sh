#!/bin/sh
# Use the same minimum as Cargo and respect cargo +toolchain builds.
set -eu
minimum=$(sed -n 's/^rust-version = "\([0-9.]*\)".*/\1/p' crates/backmux-app/Cargo.toml)
if [ -z "$minimum" ]; then
    echo 'backmux: Missing rust-version in crates/backmux-app/Cargo.toml.' >&2
    exit 1
fi
version=$("${RUSTC:-rustc}" "$@" --version 2>/dev/null || :)
if ! printf '%s\n' "$version" | awk -v minimum="$minimum" '
    $1 == "rustc" && $2 ~ /^[0-9]+\.[0-9]+\.[0-9]+/ {
        split(minimum, m, /[.]/)
        split($2, v, /[.]/)
        ok = v[1]+0 > m[1]+0 || (v[1]+0 == m[1]+0 && v[2]+0 >= m[2]+0)
    }
    END { exit !ok }
'; then
    echo "backmux: Rust $minimum or newer is required. Found ${version:-no working rustc}." >&2
    echo 'Install or update the stable toolchain (rustup update stable), then check rustc --version.' >&2
    exit 1
fi
