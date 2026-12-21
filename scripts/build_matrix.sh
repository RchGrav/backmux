#!/usr/bin/env bash
# Build and verify modular Backmux variants without editing Makefile.
#
# Canonical variants:
#   full   FEAT_AI=1 FEAT_WEB=1 FEAT_MONTY=1 FEAT_FX=1 FEAT_PLAYER=1
#   mux    FEAT_AI=0 FEAT_WEB=1 FEAT_MONTY=1 FEAT_FX=1 FEAT_PLAYER=1
#   slim   FEAT_AI=0 FEAT_WEB=0 FEAT_MONTY=0 FEAT_FX=0 FEAT_PLAYER=0
#
# Usage:
#   scripts/build_matrix.sh [--variant full|mux|slim|custom]
#                           [--with-{ai,web,monty,fx,player}]
#                           [--without-{ai,web,monty,fx,player}]
#                           [--target <triple>] [--out <dir>] [--size]
#                           [--print-flags] [--check]
set -euo pipefail
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"

VARIANT="full"
FEAT_AI=1
FEAT_WEB=1
FEAT_MONTY=1
FEAT_FX=1
FEAT_PLAYER=1
TARGET=""
OUT_DIR="dist/matrix"
PRINT_FLAGS=0
DO_CHECK=0
SIZE_OPT=0
EXPLICIT_FLAGS=0

set_variant() {
  case "$1" in
    full)
      VARIANT="full"
      FEAT_AI=1; FEAT_WEB=1; FEAT_MONTY=1; FEAT_FX=1; FEAT_PLAYER=1 ;;
    mux)
      VARIANT="mux"
      FEAT_AI=0; FEAT_WEB=1; FEAT_MONTY=1; FEAT_FX=1; FEAT_PLAYER=1 ;;
    slim)
      VARIANT="slim"
      FEAT_AI=0; FEAT_WEB=0; FEAT_MONTY=0; FEAT_FX=0; FEAT_PLAYER=0 ;;
    custom)
      VARIANT="custom" ;;
    *)
      echo "build_matrix: unknown variant '$1' (expected full|mux|slim|custom)" >&2
      exit 2 ;;
  esac
}

while [ $# -gt 0 ]; do
  case "$1" in
    --variant)
      [ $# -ge 2 ] || { echo "build_matrix: --variant needs a value" >&2; exit 2; }
      set_variant "$2"; shift 2 ;;
    --variant=*)
      set_variant "${1#--variant=}"; shift ;;
    --with-ai)        FEAT_AI=1; EXPLICIT_FLAGS=1; shift ;;
    --without-ai)     FEAT_AI=0; EXPLICIT_FLAGS=1; shift ;;
    --with-web)       FEAT_WEB=1; EXPLICIT_FLAGS=1; shift ;;
    --without-web)    FEAT_WEB=0; EXPLICIT_FLAGS=1; shift ;;
    --with-monty)     FEAT_MONTY=1; EXPLICIT_FLAGS=1; shift ;;
    --without-monty)  FEAT_MONTY=0; EXPLICIT_FLAGS=1; shift ;;
    --with-fx)        FEAT_FX=1; EXPLICIT_FLAGS=1; shift ;;
    --without-fx)     FEAT_FX=0; EXPLICIT_FLAGS=1; shift ;;
    --with-player)    FEAT_PLAYER=1; EXPLICIT_FLAGS=1; shift ;;
    --without-player) FEAT_PLAYER=0; EXPLICIT_FLAGS=1; shift ;;
    --target)
      [ $# -ge 2 ] || { echo "build_matrix: --target needs a triple" >&2; exit 2; }
      TARGET="$2"; shift 2 ;;
    --out)
      [ $# -ge 2 ] || { echo "build_matrix: --out needs a directory" >&2; exit 2; }
      OUT_DIR="$2"; shift 2 ;;
    --size)        SIZE_OPT=1; shift ;;
    --print-flags) PRINT_FLAGS=1; shift ;;
    --check)       DO_CHECK=1; shift ;;
    -h|--help)
      sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'
      exit 0 ;;
    *)
      echo "build_matrix: unknown option '$1'" >&2
      exit 2 ;;
  esac
done

if [ "$EXPLICIT_FLAGS" -eq 1 ] && [ "$VARIANT" != "custom" ]; then
  VARIANT="custom"
fi

compute_flags() {
  local app_feats=""
  [ "$FEAT_AI" -eq 1 ]     && app_feats="${app_feats:+$app_feats,}ai"
  [ "$FEAT_WEB" -eq 1 ]    && app_feats="${app_feats:+$app_feats,}web"
  [ "$FEAT_MONTY" -eq 1 ]  && app_feats="${app_feats:+$app_feats,}monty"
  [ "$FEAT_FX" -eq 1 ]     && app_feats="${app_feats:+$app_feats,}fx"
  [ "$FEAT_PLAYER" -eq 1 ] && app_feats="${app_feats:+$app_feats,}player"
  if [ -n "$app_feats" ]; then
    APP_CARGOFLAGS="--no-default-features --features $app_feats"
  else
    APP_CARGOFLAGS="--no-default-features --features api-core"
  fi
  if [ "$FEAT_PLAYER" -eq 1 ]; then
    LIBTH_CARGOFLAGS="--no-default-features --features log-filter,player"
  else
    LIBTH_CARGOFLAGS="--no-default-features --features log-filter"
  fi
}

if [ "$PRINT_FLAGS" -eq 1 ]; then
  compute_flags
  printf 'VARIANT=%q\n' "$VARIANT"
  printf 'FEAT_AI=%s\n' "$FEAT_AI"
  printf 'FEAT_WEB=%s\n' "$FEAT_WEB"
  printf 'FEAT_MONTY=%s\n' "$FEAT_MONTY"
  printf 'FEAT_FX=%s\n' "$FEAT_FX"
  printf 'FEAT_PLAYER=%s\n' "$FEAT_PLAYER"
  printf 'APP_CARGOFLAGS=%q\n' "$APP_CARGOFLAGS"
  printf 'LIBTH_CARGOFLAGS=%q\n' "$LIBTH_CARGOFLAGS"
  exit 0
fi

build_one() {
  local name="$1"
  set_variant "$name"
  compute_flags
  local tdir="target/matrix/$name"
  local odir="obj/matrix/$name"
  local gdir="gen/matrix/$name"
  local tflag=""
  local lib_prefix="$tdir/release"
  if [ -n "$TARGET" ]; then
    tflag="--target $TARGET"
    lib_prefix="$tdir/$TARGET/release"
  fi
  local cargo_env=(env -u CFLAGS)
  if [ "$SIZE_OPT" -eq 1 ]; then
    cargo_env+=(
      CARGO_PROFILE_RELEASE_OPT_LEVEL=z
      CARGO_PROFILE_RELEASE_LTO=fat
      CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
    )
  fi
  echo "=== Building variant '$name' (APP: $APP_CARGOFLAGS | LIBTH: $LIBTH_CARGOFLAGS) ==="
  # shellcheck disable=SC2086
  "${cargo_env[@]}" cargo build --locked --release --target-dir "$tdir" -p libth $tflag $LIBTH_CARGOFLAGS
  # shellcheck disable=SC2086
  "${cargo_env[@]}" cargo build --locked --release --target-dir "$tdir" -p backmux-app $tflag $APP_CARGOFLAGS
  test -f "$lib_prefix/libth.a"
  test -f "$lib_prefix/libbackmux_app.a"
  local make_extra=()
  [ -n "$TARGET" ] && make_extra+=("TH_TARGET=$TARGET")
  make -j4 "${odir}/bin/backmux" BUILD_SHIM=0 \
    TH_TARGET_DIR="$tdir" OBJ="$odir" GEN="$gdir" \
    APP_SRCS= CORE_SRCS= TH_SRCS= "${make_extra[@]}"
  mkdir -p "$OUT_DIR"
  cp "${odir}/bin/backmux" "$OUT_DIR/backmux-$name.tmp"
  chmod +x "$OUT_DIR/backmux-$name.tmp"
  mv -f "$OUT_DIR/backmux-$name.tmp" "$OUT_DIR/backmux-$name"
  local sz
  sz=$(wc -c < "$OUT_DIR/backmux-$name" | tr -d ' ')
  printf 'built %s/backmux-%s: %s bytes\n' "$OUT_DIR" "$name" "$sz"
}

check_sbom() {
  local label="$1" flags="$2"
  shift 2
  local tree
  # shellcheck disable=SC2086
  tree=$(cargo tree --locked -p backmux-app --edges normal $flags --prefix none)
  local bad
  for bad in "$@"; do
    if printf '%s\n' "$tree" | grep -Eq "^${bad} v"; then
      echo "SBOM FAIL ($label): forbidden crate '$bad' present" >&2
      exit 1
    fi
  done
  printf 'SBOM PASS (%s): zero forbidden crates (%s)\n' "$label" "$*"
}

check_cross_attach() {
  local bin_a="$1" bin_b="$2" label="$3"
  local tmp
  tmp=$(mktemp -d "${TMPDIR:-/tmp}/bm-xvar.XXXXXX")
  local rc=0
  (
    export HOME="$tmp" XDG_RUNTIME_DIR="$tmp/run" XDG_STATE_HOME="$tmp/state" XDG_CONFIG_HOME="$tmp/config"
    mkdir -p "$XDG_RUNTIME_DIR" "$XDG_STATE_HOME" "$XDG_CONFIG_HOME"
    "$bin_a" detach --name xvar --size 80 24 -- /bin/sh >/dev/null
    if ! "$bin_b" ps 2>&1 | grep -q xvar; then
      echo "CROSS-ATTACH FAIL ($label): $bin_b ps did not see xvar" >&2
      exit 1
    fi
    "$bin_b" send xvar $'echo XVAR_CROSS_OK\r' >/dev/null
    "$bin_b" wait xvar --match XVAR_CROSS_OK --timeout 5000 >/dev/null
    if ! "$bin_b" screenshot xvar 2>&1 | grep -q XVAR_CROSS_OK; then
      echo "CROSS-ATTACH FAIL ($label): $bin_b screenshot missed XVAR_CROSS_OK" >&2
      exit 1
    fi
    "$bin_b" kill xvar >/dev/null 2>&1 || true
    "$bin_b" wait xvar --timeout 5000 >/dev/null 2>&1 || true
    "$bin_a" purge all >/dev/null 2>&1 || true
  ) || rc=$?
  rm -rf "$tmp"
  if [ "$rc" -ne 0 ]; then
    exit "$rc"
  fi
  printf 'CROSS-ATTACH PASS (%s)\n' "$label"
}

if [ "$DO_CHECK" -eq 1 ]; then
  for v in full mux slim; do
    build_one "$v"
  done

  echo "=== Variant sizes ==="
  for v in full mux slim; do
    sz=$(wc -c < "$OUT_DIR/backmux-$v" | tr -d ' ')
    printf '  %-6s %10s bytes\n' "$v" "$sz"
  done

  echo "=== SBOM checks ==="
  check_sbom "mux" "--no-default-features --features web,monty,fx,player" \
    rusqlite liquid serde_yaml_ng shlex
  check_sbom "slim" "--no-default-features --features api-core" \
    rusqlite liquid serde_yaml_ng shlex axum tokio reqwest rustls instant-acme monty resvg

  echo "=== Runtime --version & disabled-command checks ==="
  for v in full mux slim; do
    "$OUT_DIR/backmux-$v" --version
  done
  for v in mux slim; do
    out=$("$OUT_DIR/backmux-$v" mcp ls 2>&1) && { echo "FAIL: $v mcp ls succeeded" >&2; exit 1; }
    printf '%s\n' "$out" | grep -qi "not enabled" || { echo "FAIL: $v mcp ls msg: $out" >&2; exit 1; }
    printf 'DISABLED PASS (%s mcp ls): %s\n' "$v" "$out"
  done
  out=$("$OUT_DIR/backmux-slim" web status 2>&1) && { echo "FAIL: slim web status succeeded" >&2; exit 1; }
  printf '%s\n' "$out" | grep -qi "not enabled" || { echo "FAIL: slim web status msg: $out" >&2; exit 1; }
  printf 'DISABLED PASS (slim web status): %s\n' "$out"

  echo "=== Cross-variant compatibility checks ==="
  check_cross_attach "$OUT_DIR/backmux-slim" "$OUT_DIR/backmux-full" "slim->full"
  check_cross_attach "$OUT_DIR/backmux-full" "$OUT_DIR/backmux-slim" "full->slim"
  echo "=== ALL MATRIX CHECKS PASSED ==="
  exit 0
fi

build_one "$VARIANT"
