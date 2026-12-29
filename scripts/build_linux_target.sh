#!/usr/bin/env bash
# Build and package one Linux release target with matching C and Rust ABIs.
set -euo pipefail
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"

if [[ $# != 3 ]]; then
  echo "usage: $0 <target> <version> <output-dir>" >&2
  exit 2
fi

target=$1
version=$2
out=$3
case "$target" in
  linux-amd64-gnu-*) gcc=x86_64-linux-gnu; rust_arch=x86_64; qemu=x86_64 ;;
  linux-arm64-gnu-*) gcc=aarch64-linux-gnu; rust_arch=aarch64; qemu=aarch64 ;;
  linux-armhf-gnu-*) gcc=arm-linux-gnueabihf; rust_arch=armv7; qemu=arm ;;
  linux-amd64-musl-static) zig=x86_64; rust_arch=x86_64; qemu=x86_64 ;;
  linux-arm64-musl-static) zig=aarch64; rust_arch=aarch64; qemu=aarch64 ;;
  linux-armhf-musl-static) zig=arm; rust_arch=armv7; qemu=arm ;;
  linux-mipsel-musl-static) zig=mipsel; rust_arch=mipsel; qemu=mipsel ;;
  linux-riscv64-musl-static) zig=riscv64; rust_arch=riscv64gc; qemu=riscv64 ;;
  *) echo "Unsupported Linux release target: $target" >&2; exit 2 ;;
esac

cc=cc
binary=backmux
static=-static
rust_target=
cargo=cargo
cargo_flags=
extra_libraries=
runner=()
host=$(uname -m)
case "$target" in
  *-gnu-static|*-gnu-dynamic)
    if [[ $host != "$qemu" && ! ( $host == armv7l && $qemu == arm ) ]]; then
      cc="$gcc-gcc"
      rust_target="$rust_arch-unknown-linux-gnu"
      if [[ $qemu == arm ]]; then rust_target+=eabihf; fi
    fi
    if [[ $target == *-dynamic ]]; then
      binary=backmux-dynamic
      static=
      runner=(-L "/usr/$gcc")
    fi
    ;;
  *-musl-static)
    export BACKMUX_ZIG_TARGET="$zig-linux-musl"
    rust_target="$rust_arch-unknown-linux-musl"
    extra_libraries=-lunwind
    if [[ $qemu == arm ]]; then
      BACKMUX_ZIG_TARGET+=eabihf
      rust_target+=eabihf
    fi
    compiler_dir=$(mktemp -d)
    trap 'rm -rf "$compiler_dir"' EXIT
    cc="$compiler_dir/zig-cc"
    {
      printf '%s\n' '#!/bin/sh'
      if [[ $rust_arch == mipsel ]]; then
        printf '%s\n' 'exec zig cc -target "$BACKMUX_ZIG_TARGET" -mcpu=mips32r2+soft_float "$@"'
      else
        printf '%s\n' 'exec zig cc -target "$BACKMUX_ZIG_TARGET" "$@"'
      fi
    } >"$cc"
    chmod +x "$cc"
    # cc-rs otherwise adds a Clang --target argument that Zig cannot parse.
    export CRATE_CC_NO_DEFAULTS=1
    export "CFLAGS_${rust_target//-/_}=-Oz -fPIC -ffunction-sections -fdata-sections"
    ;;
  *) echo "Unsupported Linux release target: $target" >&2; exit 2 ;;
esac

if [[ $rust_arch == mipsel ]]; then
  # Rust distributes no standard library for this target. Build it from rust-src.
  nightly=nightly-2026-06-15
  if ! rustup run "$nightly" rustc --version >/dev/null 2>&1; then
    rustup toolchain install "$nightly" --profile minimal --component rust-src --no-self-update
  fi
  cargo="cargo +$nightly"
  cargo_flags='-Z build-std=std,panic_abort -Z build-std-features='
  cargo "+$nightly" metadata --locked --format-version 1 --filter-platform "$rust_target" |
    python3 scripts/mips_monty.py "$compiler_dir"
  cargo_flags+=" --config $compiler_dir/config.toml"
elif [[ -n $rust_target ]]; then
  rustup target add "$rust_target"
fi

if [[ -n $rust_target ]]; then
  export "CC_${rust_target//-/_}=$cc"
  export "CARGO_TARGET_$(printf '%s' "$rust_target" | tr 'a-z-' 'A-Z_')_LINKER=$cc"
fi
cargo_flags="${cargo_flags:+$cargo_flags }--lib"


# BUILD_SHIM=0: the binary embeds the shims in remote-builds/ (the release
# workflow's shims job builds them), not one built with this target's flags.
# Only clear size-profile C objects (which vary by target CC); keep unrelated
# obj/ trees and Cargo's target/release-size cache intact across targets.
rm -rf obj/profiles/size gen/profiles/size
make -j"${JOBS:-$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}" "$binary" CC="$cc" CARGO="$cargo" TH_TARGET="$rust_target" \
  TH_CARGOFLAGS="$cargo_flags" TH_EXTRA_LIBS="$extra_libraries" \
  STATIC_LDFLAGS="$static" RELEASE_SIZE=1 BUILD_SHIM=0

file "$binary"
if [[ $host == "$qemu" || ( $host == armv7l && $qemu == arm ) ]]; then
  runner=()
elif command -v "qemu-$qemu" >/dev/null 2>&1; then
  runner=("qemu-$qemu" "${runner[@]}")
else
  runner=(false)
  printf 'Skipped runtime check for %s. Install qemu-%s to run it.\n' "$target" "$qemu"
fi
if [[ ${runner[0]:-} != false ]]; then
  expected=$(make -s print-version)
  actual=$("${runner[@]}" "./$binary" --version)
  [[ $actual == "$expected" ]] || { printf 'Expected %s, got %s\n' "$expected" "$actual" >&2; exit 1; }
fi

bash .github/scripts/package_tarball.sh "$target" "$version" "$binary" "$out"
