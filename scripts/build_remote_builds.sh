#!/usr/bin/env bash
# Build the shims that a --host launch copies to a remote machine (src/shim,
# runtime/remote_builds.c): a static release build of backmux-shim for each
# system and processor, compressed into remote-builds/<os>-<arch>.gz. The
# next make embeds every file there beside this machine's own shim, so a
# backmux built after this can start processes on those machines.
#
# usage: scripts/build_remote_builds.sh [<os>-<arch>...]
#   linux-x86_64 linux-aarch64   (default on Linux; cross-compiled as needed)
#   darwin-aarch64 darwin-x86_64 (on macOS only; the default is the Mac's own)
#
# Each build is made in a copy of this tree, so the tree's own objects stay
# as they are, and a copy never embeds other builds.
set -euo pipefail
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"

host_arch=$(uname -m)
case "$host_arch" in arm64) host_arch=aarch64 ;; amd64) host_arch=x86_64 ;; esac
targets=("$@")
if [[ ${#targets[@]} == 0 ]]; then
  case "$(uname -s)" in
    Linux) targets=(linux-x86_64 linux-aarch64) ;;
    Darwin) targets=("darwin-$host_arch") ;;
    *) echo "build_remote_builds.sh: no default targets for $(uname -s)" >&2; exit 2 ;;
  esac
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p remote-builds

for target in "${targets[@]}"; do
  arch=${target#*-}
  cc=cc
  strip=strip
  rust=
  static=-static
  case "$target" in
    linux-x86_64 | linux-aarch64)
      [[ $(uname -s) == Linux ]] || { echo "$target: build it on Linux" >&2; exit 2; }
      if [[ $arch != "$host_arch" ]]; then
        cc=$arch-linux-gnu-gcc
        strip=$arch-linux-gnu-strip
        rust=$arch-unknown-linux-gnu
        export "CC_${rust//-/_}=$cc"
        export "CARGO_TARGET_$(echo "$rust" | tr 'a-z-' 'A-Z_')_LINKER=$cc"
      fi
      ;;
    darwin-x86_64 | darwin-aarch64)
      [[ $(uname -s) == Darwin ]] || { echo "$target: build it on macOS" >&2; exit 2; }
      static= # macOS has no static libc; libSystem is on every Mac
      if [[ $arch != "$host_arch" ]]; then
        mac_arch=$arch
        [[ $arch == aarch64 ]] && mac_arch=arm64
        cc="cc -arch $mac_arch"
        rust=$arch-apple-darwin
      fi
      ;;
    *) echo "build_remote_builds.sh: unknown target $target" >&2; exit 2 ;;
  esac
  [[ -z $rust ]] || rustup target add "$rust" >/dev/null 2>&1 || true
  tree="$work/$target"
  mkdir -p "$tree"
  rsync -a --exclude /obj --exclude /obj-test --exclude /target --exclude /gen --exclude /remote-builds \
    --exclude /.git --exclude /.claude --exclude /dist --exclude /backmux --exclude /backmux-test \
    --exclude /backmux-dynamic --exclude /backmux-shim ./ "$tree/"
  echo "Building $target..."
  jobs="${JOBS:-$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)}"
  make -C "$tree" -j"$jobs" backmux-shim CC="$cc" TH_TARGET="$rust" \
    TH_TARGET_DIR="$PWD/target/shims" \
    STATIC_LDFLAGS="$static" RELEASE_SIZE=1 >"$work/$target.log" 2>&1 || { tail -30 "$work/$target.log" >&2; exit 1; }
  $strip "$tree/backmux-shim" 2>/dev/null || true
  gzip -9 -n -c "$tree/backmux-shim" >"remote-builds/$target.gz.tmp"
  mv "remote-builds/$target.gz.tmp" "remote-builds/$target.gz"
  echo "  remote-builds/$target.gz: $(wc -c <"remote-builds/$target.gz") bytes"
done
