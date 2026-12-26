#!/usr/bin/env bash
# Build the release-artifact matrix locally and package each tarball, mirroring
# .github/workflows/release.yml so a contributor can reproduce and *test* real
# release artifacts without GitHub.
#
#   - On Linux (typically inside scripts/linux.sh's pinned CI container): builds
#     the native gnu static + dynamic binaries and, when zig is present, the full
#     musl cross matrix (amd64/arm64/armhf/mipsel/riscv64).
#   - On macOS: builds the native macOS binary. The cross targets that need a
#     different OS/arch come from `scripts/linux.sh release` or CI.
#
# Usage:
#   scripts/release_build.sh [--variant|--edition full|mux|medium|no-ai|slim|thin|custom] [--shims MODE] [--with-*|--without-*] [output_dir]
#   scripts/linux.sh release [output_dir]    # the Linux matrix, in-container
#
# Builds the native-arch Linux gnu static/dynamic tarballs and the musl matrix
# (or the native macOS tarball) the way release.yml does. Cross-arch GNU
# archives are also built when the GNU cross-compilers are installed. The
# combined install.sh and SHA256SUMS come from release.yml. Every
# tarball is packaged with .github/scripts/package_tarball.sh (the same script
# CI uses) and the binary is run-verified whenever its arch matches the host.
set -uo pipefail
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"

ver="$(bash .github/scripts/resolve_version.sh)"

if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  exact_tag="$(git describe --tags --exact-match --match 'v[0-9]*' HEAD 2>/dev/null || true)"
  if [ -n "$exact_tag" ] && [ -n "$(git status --porcelain --untracked-files=all)" ]; then
    echo "release_build: refusing to build clean release artifacts from dirty tagged worktree ($exact_tag)" >&2
    echo "release_build: commit or stash changes, then rerun from the clean tag/CI checkout" >&2
    exit 1
  fi
fi

variant_args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --variant|--edition)
      [ $# -ge 2 ] || { echo "release_build: $1 needs a value" >&2; exit 2; }
      variant_args+=("--variant" "$2"); shift 2 ;;
    --variant=*|--edition=*|--shims=*|--with-*|--without-*)
      variant_args+=("$1"); shift ;;
    --shims)
      [ $# -ge 2 ] || { echo "release_build: --shims needs a value" >&2; exit 2; }
      variant_args+=("--shims" "$2"); shift 2 ;;
    --)
      shift; break ;;
    -*)
      echo "release_build: unknown option '$1'" >&2; exit 2 ;;
    *)
      break ;;
  esac
done

VARIANT="full"
FEAT_AI=1
FEAT_WEB=1
FEAT_MONTY=1
FEAT_FX=1
FEAT_PLAYER=1
SHIMS="all"
make_shim_args=()
if [ "${variant_args[0]+x}" = x ]; then
  BUILD_SHIM=0
  REMOTE_BUILDS=""
  eval "$(bash scripts/build_matrix.sh "${variant_args[@]}" --print-flags)" || exit 2
  export BUILD_SHIM REMOTE_BUILDS
  make_shim_args=("BUILD_SHIM=${BUILD_SHIM}")
  if [ "$BUILD_SHIM" -eq 0 ]; then
    make_shim_args+=("REMOTE_BUILDS=${REMOTE_BUILDS}")
  fi
fi
export VARIANT FEAT_AI FEAT_WEB FEAT_MONTY FEAT_FX FEAT_PLAYER SHIMS

out="${1:-dist}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
os="$(uname -s)"
hostm="$(uname -m)"
pkg="./.github/scripts/package_tarball.sh"
log="${TMPDIR:-/tmp}/release_build.$$.log"

ok=0; fail=0; skip=0
section() { printf '\n----- %s -----\n' "$*"; }
show()    { file "$1" | sed 's/^/    /'; }
runv() { # binary
  local out
  out="${log}.run"
  if ./"$1" --version >"$out" 2>&1; then
    sed "s|^|    runs ($1): |" "$out"
    return 0
  fi
  printf '    RUN FAILED (%s):\n' "$1" >&2
  sed 's/^/      /' "$out" >&2
  return 1
}
emit() { # target  binary
  local src_name="backmux-${ver}-${1}.tar.xz"
  local dst_name="$src_name"
  [ "$VARIANT" = "full" ] || dst_name="backmux-${VARIANT}-${ver}-${1}.tar.xz"
  if "$pkg" "$1" "$ver" "$2" "$out" >/dev/null; then
    [ "$dst_name" = "$src_name" ] || mv -f "$out/$src_name" "$out/$dst_name"
    printf '    packaged: %s\n' "$dst_name"; ok=$((ok + 1))
  else
    printf '    PACKAGE FAILED: %s\n' "$1" >&2; fail=$((fail + 1))
  fi
}
bfail() { printf '    BUILD FAILED:\n'; tail -15 "$log" | sed 's/^/      /'; fail=$((fail + 1)); }
verify_emit() { # target binary should_run
  if [ "$3" = 1 ] && ! runv "$2"; then
    fail=$((fail + 1))
    return
  fi
  emit "$1" "$2"
}

rename_variant_tarball() { # target
  local src_name="backmux-${ver}-${1}.tar.xz"
  local dst_name="backmux-${VARIANT}-${ver}-${1}.tar.xz"
  if [ "$VARIANT" != "full" ] && [ -f "$out/$src_name" ]; then
    mv -f "$out/$src_name" "$out/$dst_name"
    printf '    packaged: %s\n' "$dst_name"
  fi
}

case "$os" in
Darwin)
  section "macOS native ($hostm, variant=$VARIANT)"
  make clean >/dev/null
  if make CC=clang RELEASE_SIZE=1 STATIC_LDFLAGS='' ${make_shim_args[@]+"${make_shim_args[@]}"} \
       CFLAGS='-std=c11 -Wall -Wextra -Wpedantic -Werror -O2' >"$log" 2>&1; then
    show backmux; verify_emit "macos-$hostm" backmux 1
  else bfail; fi
  ;;
Linux)
  case "$hostm" in
  aarch64) gnu_arch=arm64 ;;
  x86_64)  gnu_arch=amd64 ;;
    armv7l)  gnu_arch=armhf ;;
  *)       gnu_arch="$hostm" ;;
  esac

  section "Linux gnu native ($hostm -> $gnu_arch) static"
  make clean >/dev/null
  if make backmux STATIC_LDFLAGS='-static' RELEASE_SIZE=1 ${make_shim_args[@]+"${make_shim_args[@]}"} >"$log" 2>&1; then
    show backmux; verify_emit "linux-$gnu_arch-gnu-static" backmux 1
  else bfail; fi

  section "Linux gnu native ($gnu_arch) dynamic"
  make clean >/dev/null
  if make backmux-dynamic STATIC_LDFLAGS='' RELEASE_SIZE=1 ${make_shim_args[@]+"${make_shim_args[@]}"} >"$log" 2>&1; then
    show backmux-dynamic; verify_emit "linux-$gnu_arch-gnu-dynamic" backmux-dynamic 1
  else bfail; fi

  if command -v zig >/dev/null 2>&1; then
    for arch in amd64 arm64 armhf mipsel riscv64; do
      target="linux-$arch-musl-static"
      section "$target"
      if bash scripts/build_linux_target.sh "$target" "$ver" "$out" >"$log" 2>&1; then
        tail -3 "$log"
        rename_variant_tarball "$target"
        ok=$((ok + 1))
      else bfail; fi
    done
  else
    section "Linux musl matrix"
    echo "    SKIPPED: zig not found — run 'scripts/linux.sh release' (its image ships pinned zig)"
    skip=$((skip + 1))
  fi

  for pair in amd64:x86_64-linux-gnu arm64:aarch64-linux-gnu armhf:arm-linux-gnueabihf; do
    arch=${pair%%:*}
    compiler=${pair#*:}
    [ "$arch" != "$gnu_arch" ] || continue
    if ! command -v "$compiler-gcc" >/dev/null 2>&1; then
      printf '    SKIPPED: %s-gcc is unavailable\n' "$compiler"
      skip=$((skip + 2))
      continue
    fi
    for link in static dynamic; do
      target="linux-$arch-gnu-$link"
      section "$target"
      if bash scripts/build_linux_target.sh "$target" "$ver" "$out" >"$log" 2>&1; then
        tail -3 "$log"
        rename_variant_tarball "$target"
        ok=$((ok + 1))
      else bfail; fi
    done
  done
  ;;
*)
  echo "release_build: unsupported OS '$os'" >&2
  exit 1
  ;;
esac

rm -f "$log" "${log}.run"
section "artifacts in $out"
if [ "$VARIANT" = "full" ]; then
  ls -la "$out"/backmux-"$ver"-*.tar.xz 2>/dev/null | awk '{print "   ", $NF, $5"B"}'
else
  ls -la "$out"/backmux-"$VARIANT"-"$ver"-*.tar.xz 2>/dev/null | awk '{print "   ", $NF, $5"B"}'
fi
printf '\n===== release build: %d ok, %d failed, %d skipped =====\n' "$ok" "$fail" "$skip"
[ "$fail" -eq 0 ]
