#!/usr/bin/env bash
# Build and verify modular Backmux editions without editing Makefile.
#
# Canonical editions (--variant / --edition):
#   full          FEAT_AI=1 FEAT_WEB=1 FEAT_MONTY=1 FEAT_FX=1 FEAT_PLAYER=1  (default shims: all)
#   mux|no-ai     FEAT_AI=0 FEAT_WEB=1 FEAT_MONTY=1 FEAT_FX=1 FEAT_PLAYER=1  (default shims: all)
#   medium        FEAT_AI=0 FEAT_WEB=1 FEAT_MONTY=0 FEAT_FX=1 FEAT_PLAYER=1  (default shims: host)
#   slim|thin     FEAT_AI=0 FEAT_WEB=0 FEAT_MONTY=0 FEAT_FX=0 FEAT_PLAYER=0  (default shims: none)
#
# Shim choices (--shims):
#   none | host | linux | darwin | macos | all | <os-arch>[,<os-arch>...]
#
# Usage:
#   scripts/build_matrix.sh [--variant|--edition full|mux|no-ai|medium|slim|thin|custom]
#                           [--shims none|host|linux|darwin|macos|all|csv]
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
SHIMS="all"
SHIMS_EXPLICIT=0
TARGET=""
OUT_DIR="dist/matrix"
PRINT_FLAGS=0
DO_CHECK=0
SIZE_OPT=0
EXPLICIT_FLAGS=0
MAKE_JOBS="${MAKE_JOBS:-2}"

set_variant() {
  case "$1" in
    full)
      VARIANT="full"
      FEAT_AI=1; FEAT_WEB=1; FEAT_MONTY=1; FEAT_FX=1; FEAT_PLAYER=1
      [ "$SHIMS_EXPLICIT" -eq 1 ] || SHIMS="all" ;;
    mux)
      VARIANT="mux"
      FEAT_AI=0; FEAT_WEB=1; FEAT_MONTY=1; FEAT_FX=1; FEAT_PLAYER=1
      [ "$SHIMS_EXPLICIT" -eq 1 ] || SHIMS="all" ;;
    no-ai)
      VARIANT="no-ai"
      FEAT_AI=0; FEAT_WEB=1; FEAT_MONTY=1; FEAT_FX=1; FEAT_PLAYER=1
      [ "$SHIMS_EXPLICIT" -eq 1 ] || SHIMS="all" ;;
    medium)
      VARIANT="medium"
      FEAT_AI=0; FEAT_WEB=1; FEAT_MONTY=0; FEAT_FX=1; FEAT_PLAYER=1
      [ "$SHIMS_EXPLICIT" -eq 1 ] || SHIMS="host" ;;
    slim)
      VARIANT="slim"
      FEAT_AI=0; FEAT_WEB=0; FEAT_MONTY=0; FEAT_FX=0; FEAT_PLAYER=0
      [ "$SHIMS_EXPLICIT" -eq 1 ] || SHIMS="none" ;;
    thin)
      VARIANT="thin"
      FEAT_AI=0; FEAT_WEB=0; FEAT_MONTY=0; FEAT_FX=0; FEAT_PLAYER=0
      [ "$SHIMS_EXPLICIT" -eq 1 ] || SHIMS="none" ;;
    custom)
      VARIANT="custom" ;;
    *)
      echo "build_matrix: unknown variant '$1' (expected full|mux|no-ai|medium|slim|thin|custom)" >&2
      exit 2 ;;
  esac
}

# Pass 1: apply preset (--variant/--edition) first so overrides always win regardless of flag order.
orig_args=("$@")
i=0
while [ $i -lt ${#orig_args[@]} ]; do
  a="${orig_args[$i]}"
  case "$a" in
    --variant|--edition)
      i=$((i + 1))
      [ $i -lt ${#orig_args[@]} ] || { echo "build_matrix: $a needs a value" >&2; exit 2; }
      set_variant "${orig_args[$i]}" ;;
    --variant=*|--edition=*)
      set_variant "${a#*=}" ;;
    -h|--help)
      sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'
      exit 0 ;;
  esac
  i=$((i + 1))
done

# Pass 2: apply explicit feature and shim overrides.
while [ $# -gt 0 ]; do
  case "$1" in
    --variant|--edition) shift 2 ;;
    --variant=*|--edition=*) shift ;;
    --shims)
      [ $# -ge 2 ] || { echo "build_matrix: --shims needs a value" >&2; exit 2; }
      SHIMS="$2"; SHIMS_EXPLICIT=1; shift 2 ;;
    --shims=*)
      SHIMS="${1#--shims=}"; SHIMS_EXPLICIT=1; shift ;;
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
    *)
      echo "build_matrix: unknown option '$1'" >&2
      exit 2 ;;
  esac
done

if [ "$EXPLICIT_FLAGS" -eq 1 ] && [ "$VARIANT" != "custom" ]; then
  VARIANT="custom"
fi

normalize_shim_token() {
  local tok="${1// /}"
  tok="${tok%.gz}"
  local os="${tok%%-*}"
  local arch="${tok#*-}"
  case "$os" in macos|darwin) os="darwin" ;; linux) os="linux" ;; *) echo "build_matrix: unsupported shim OS in '$1'" >&2; exit 2 ;; esac
  case "$arch" in arm64|aarch64) arch="aarch64" ;; amd64|x86_64) arch="x86_64" ;; *) echo "build_matrix: unsupported shim arch in '$1'" >&2; exit 2 ;; esac
  printf '%s-%s' "$os" "$arch"
}

resolve_remote_builds_dir() {
  if [ -n "${REMOTE_BUILDS_DIR:-}" ]; then
    printf '%s' "$REMOTE_BUILDS_DIR"
    return 0
  fi
  if [ -d "remote-builds" ]; then
    printf '%s' "remote-builds"
    return 0
  fi
  local main_wt
  main_wt=$(git worktree list --porcelain 2>/dev/null | awk '/^worktree /{print $2; exit}')
  if [ -n "$main_wt" ] && [ -d "$main_wt/remote-builds" ]; then
    printf '%s' "$main_wt/remote-builds"
    return 0
  fi
  printf '%s' "remote-builds"
}

resolve_shims() {
  local mode="${1:-none}"
  local out=""
  local rb_dir
  rb_dir=$(resolve_remote_builds_dir)
  BUILD_SHIM_VAL=0
  case "$mode" in
    none)
      RESOLVED_SHIMS=""
      ;;
    all)
      for f in "$rb_dir"/*.gz; do
        [ -f "$f" ] && out="${out:+$out }$f"
      done
      if [ -z "$out" ]; then
        echo "build_matrix: --shims all requested, but $rb_dir/*.gz is empty" >&2
        exit 2
      fi
      RESOLVED_SHIMS="$out"
      ;;
    linux)
      for f in "$rb_dir"/linux-*.gz; do
        [ -f "$f" ] && out="${out:+$out }$f"
      done
      if [ -z "$out" ]; then
        echo "build_matrix: --shims linux requested, but no $rb_dir/linux-*.gz archives exist" >&2
        exit 2
      fi
      RESOLVED_SHIMS="$out"
      ;;
    darwin|macos)
      for f in "$rb_dir"/darwin-*.gz; do
        [ -f "$f" ] && out="${out:+$out }$f"
      done
      if [ -z "$out" ]; then
        echo "build_matrix: --shims $mode requested, but no $rb_dir/darwin-*.gz archives exist" >&2
        exit 2
      fi
      RESOLVED_SHIMS="$out"
      ;;
    host)
      local hos harch
      hos=$(uname -s | tr A-Z a-z)
      harch=$(uname -m)
      [ "$harch" = "arm64" ] && harch="aarch64"
      [ "$harch" = "amd64" ] && harch="x86_64"
      local f="$rb_dir/${hos}-${harch}.gz"
      if [ -f "$f" ]; then
        RESOLVED_SHIMS="$f"
      else
        BUILD_SHIM_VAL=1
        RESOLVED_SHIMS=""
      fi
      ;;
    *)
      local IFS=','
      for raw in $mode; do
        local norm f
        norm=$(normalize_shim_token "$raw")
        f="$rb_dir/${norm}.gz"
        if [ ! -f "$f" ]; then
          echo "build_matrix: missing shim archive '$f' (available: $(ls "$rb_dir"/*.gz 2>/dev/null | xargs))" >&2
          exit 2
        fi
        out="${out:+$out }$f"
      done
      if [ -z "$out" ]; then
        echo "build_matrix: empty --shims specification" >&2
        exit 2
      fi
      RESOLVED_SHIMS="$out"
      ;;
  esac
}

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
  resolve_shims "$SHIMS"
}

if [ "$PRINT_FLAGS" -eq 1 ]; then
  compute_flags
  printf 'VARIANT=%q\n' "$VARIANT"
  printf 'FEAT_AI=%s\n' "$FEAT_AI"
  printf 'FEAT_WEB=%s\n' "$FEAT_WEB"
  printf 'FEAT_MONTY=%s\n' "$FEAT_MONTY"
  printf 'FEAT_FX=%s\n' "$FEAT_FX"
  printf 'FEAT_PLAYER=%s\n' "$FEAT_PLAYER"
  printf 'SHIMS=%q\n' "$SHIMS"
  printf 'BUILD_SHIM=%s\n' "$BUILD_SHIM_VAL"
  printf 'REMOTE_BUILDS=%q\n' "$RESOLVED_SHIMS"
  printf 'APP_CARGOFLAGS=%q\n' "$APP_CARGOFLAGS"
  printf 'LIBTH_CARGOFLAGS=%q\n' "$LIBTH_CARGOFLAGS"
  exit 0
fi

build_one() {
  local name="$1"
  local label="${2:-$name}"
  set_variant "$name"
  compute_flags
  local tdir="target/matrix/$label"
  local odir="obj/matrix/$label"
  local gdir="gen/matrix/$label"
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
  # Pass BUILD_SHIM and REMOTE_BUILDS explicitly on make's command line (Makefile uses :=).
  local make_shims=("BUILD_SHIM=${BUILD_SHIM_VAL}")
  if [ "$BUILD_SHIM_VAL" -eq 1 ]; then
    local hos harch
    hos=$(uname -s | tr A-Z a-z)
    harch=$(uname -m)
    [ "$harch" = "arm64" ] && harch="aarch64"
    [ "$harch" = "amd64" ] && harch="x86_64"
    make_shims+=("REMOTE_BUILDS=${gdir}/shim/${hos}-${harch}.gz")
  else
    make_shims+=("REMOTE_BUILDS=${RESOLVED_SHIMS}")
  fi
  echo "=== Building '$label' (edition=$VARIANT shims=$SHIMS | APP: $APP_CARGOFLAGS | LIBTH: $LIBTH_CARGOFLAGS) ==="
  # shellcheck disable=SC2086
  "${cargo_env[@]}" cargo build --locked --release --target-dir "$tdir" -p libth $tflag $LIBTH_CARGOFLAGS
  # shellcheck disable=SC2086
  "${cargo_env[@]}" cargo build --locked --release --target-dir "$tdir" -p backmux-app $tflag $APP_CARGOFLAGS
  test -f "$lib_prefix/libth.a"
  test -f "$lib_prefix/libbackmux_app.a"
  local make_extra=()
  [ -n "$TARGET" ] && make_extra+=("TH_TARGET=$TARGET")
  make -j"$MAKE_JOBS" "${odir}/bin/backmux" "${make_shims[@]}" \
    TH_TARGET_DIR="$tdir" OBJ="$odir" GEN="$gdir" \
    APP_SRCS= CORE_SRCS= TH_SRCS= "${make_extra[@]}"
  mkdir -p "$OUT_DIR"
  cp "${odir}/bin/backmux" "$OUT_DIR/backmux-$label.tmp"
  chmod +x "$OUT_DIR/backmux-$label.tmp"
  mv -f "$OUT_DIR/backmux-$label.tmp" "$OUT_DIR/backmux-$label"
  local sz
  sz=$(wc -c < "$OUT_DIR/backmux-$label" | tr -d ' ')
  printf 'built %s/backmux-%s: %s bytes\n' "$OUT_DIR" "$label" "$sz"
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
  if [ "$rc" -ne 0 ]; then exit "$rc"; fi
  printf 'CROSS-ATTACH PASS (%s)\n' "$label"
}

if [ "$DO_CHECK" -eq 1 ]; then
  SHIMS_EXPLICIT=0
  for v in full mux medium thin; do
    build_one "$v" "$v"
  done
  SHIMS="linux-aarch64"; SHIMS_EXPLICIT=1
  build_one thin thin-arm64shim

  echo "=== Edition sizes ==="
  for v in full mux medium thin thin-arm64shim; do
    sz=$(wc -c < "$OUT_DIR/backmux-$v" | tr -d ' ')
    printf '  %-16s %10s bytes\n' "$v" "$sz"
  done

  echo "=== SBOM checks ==="
  check_sbom "mux" "--no-default-features --features web,monty,fx,player" \
    rusqlite liquid serde_yaml_ng shlex
  check_sbom "medium" "--no-default-features --features web,fx,player" \
    rusqlite liquid serde_yaml_ng shlex monty
  check_sbom "thin" "--no-default-features --features api-core" \
    rusqlite liquid serde_yaml_ng shlex axum tokio reqwest rustls instant-acme monty resvg

  echo "=== Runtime --version & disabled-command checks ==="
  for v in full mux medium thin; do
    "$OUT_DIR/backmux-$v" --version
  done
  for v in mux medium thin; do
    out=$("$OUT_DIR/backmux-$v" mcp ls 2>&1) && { echo "FAIL: $v mcp ls succeeded" >&2; exit 1; }
    printf '%s\n' "$out" | grep -qi "not enabled" || { echo "FAIL: $v mcp ls msg: $out" >&2; exit 1; }
    printf 'DISABLED PASS (%s mcp ls): %s\n' "$v" "$out"
  done
  out=$("$OUT_DIR/backmux-thin" web status 2>&1) && { echo "FAIL: thin web status succeeded" >&2; exit 1; }
  printf '%s\n' "$out" | grep -qi "not enabled" || { echo "FAIL: thin web status msg: $out" >&2; exit 1; }
  printf 'DISABLED PASS (thin web status): %s\n' "$out"

  echo "=== Cross-edition compatibility checks ==="
  check_cross_attach "$OUT_DIR/backmux-thin" "$OUT_DIR/backmux-full" "thin->full"
  check_cross_attach "$OUT_DIR/backmux-full" "$OUT_DIR/backmux-thin" "full->thin"
  check_cross_attach "$OUT_DIR/backmux-medium" "$OUT_DIR/backmux-full" "medium->full"
  check_cross_attach "$OUT_DIR/backmux-full" "$OUT_DIR/backmux-medium" "full->medium"
  echo "=== ALL MATRIX CHECKS PASSED ==="
  exit 0
fi

build_one "$VARIANT"
