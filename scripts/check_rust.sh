#!/bin/sh
# Use the same minimum as Cargo and respect cargo +toolchain builds.
set -eu
minimum=$(sed -n 's/^rust-version = "\([0-9.]*\)".*/\1/p' crates/backmux-app/Cargo.toml)
if [ -z "$minimum" ]; then
    echo 'backmux: Missing rust-version in crates/backmux-app/Cargo.toml.' >&2
    exit 1
fi
if [ "${1:-}" = --minimum ]; then
    printf "%s.0\n" "$minimum"
    exit 0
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
    cat >&2 <<EOF
The Monty packages in Cargo.lock require Rust $minimum.
If you need rustup, install it from https://rustup.rs/ and reopen your terminal.
In the Backmux directory, choose one command.

Keep your current default and build with Rust $minimum.0 alongside it.
  rustup toolchain install $minimum.0 --profile minimal --no-self-update && rustup run $minimum.0 make

Or update stable for all projects that use it and build Backmux.
  rustup update stable && rustup run stable make
EOF
    exit 1
fi
