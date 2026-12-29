#!/usr/bin/env bash
set -Eeuo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$repo_root"

fail() {
  printf 'macos-ci: error: %s\n' "$*" >&2
  exit 1
}

capture() {
  local out="$1"
  shift
  "$@" >"$out" 2>&1
}

extract_call_id() {
  sed -n '/^[0-9a-f]\{12\}$/p' | head -n 1
}

run_native_smoke() {
  local tmp home out id
  tmp=$(mktemp -d)
  home="$tmp/home"
  mkdir -p "$home"
  env HOME="$home" ./backmux help >/dev/null

  out=$(env HOME="$home" ./backmux -d --name mac-smoke -- /bin/sh -c 'echo mac-smoke-line; sleep 2' 2>&1) || {
    printf '%s\n' "$out" >&2
    fail "macOS smoke launch failed"
  }
  id=$(printf '%s\n' "$out" | extract_call_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; fail "macOS smoke did not print the 12-hex process ID"; }

  sleep 0.2
  env HOME="$home" ./backmux logs -p "$id" >"$tmp/logs.out"
  grep -Fq 'mac-smoke-line' "$tmp/logs.out" || {
    cat "$tmp/logs.out" >&2
    fail "macOS smoke logs did not capture stdout"
  }
  env HOME="$home" ./backmux inspect "$id" >"$tmp/inspect.json"
  grep -Fq '"name": "mac-smoke"' "$tmp/inspect.json" || {
    cat "$tmp/inspect.json" >&2
    fail "macOS smoke inspect did not preserve the process name"
  }
  env HOME="$home" ./backmux list -a >"$tmp/list.out"
  grep -Eq '^BACKMUX ID[[:space:]]+USER[[:space:]]+TYPE[[:space:]]+SHELL[[:space:]]+COMMAND[[:space:]]+PID[[:space:]]+PORTS[[:space:]]+SAVED[[:space:]]+STATE[[:space:]]+NAME$' "$tmp/list.out" || {
    cat "$tmp/list.out" >&2
    fail "macOS smoke process table header is wrong"
  }

  # A saved process survives the sweep; delete removes it by name.
  env HOME="$home" ./backmux save mac-smoke 2>/dev/null
  env HOME="$home" ./backmux end mac-smoke >/dev/null 2>&1 || true
  env HOME="$home" ./backmux purge >/dev/null 2>&1 || fail "purge failed"
  env HOME="$home" ./backmux list all | grep -q ' mac-smoke$' ||
    fail "purge removed a saved process"
  env HOME="$home" ./backmux delete mac-smoke >/dev/null 2>&1 ||
    fail "delete of the saved process failed"
  rm -rf "$tmp"
}

# The screen verbs on a TTY process: -dt, wait --match, send, screenshot text and PNG,
# the saved final screen, and docker-wait exit codes.
run_screen_smoke() {
  local tmp home
  tmp=$(mktemp -d)
  home="$tmp/home"
  mkdir -p "$home"
  h() { env HOME="$home" ./backmux "$@"; }
  # shellcheck disable=SC2016
  h -dt --name scr -- /bin/sh -c 'stty -echo; echo ready; read -r l; echo "got:$l"; exit 3' >/dev/null ||
    fail "screen smoke: -dt launch failed"
  h wait scr --match ready --timeout 10000 || fail "screen smoke: wait --match ready failed"
  h send scr hello --enter --wait 300 --timeout 10000 >/dev/null 2>&1 || true
  h wait scr --timeout 10000 >"$tmp/code" || fail "screen smoke: exit wait failed"
  [ "$(cat "$tmp/code")" = 3 ] || fail "screen smoke: exit code $(cat "$tmp/code"), want 3"
  h screenshot scr >"$tmp/screen" || fail "screen smoke: screenshot of the ended process failed"
  grep -qx 'got:hello' "$tmp/screen" || { cat "$tmp/screen" >&2; fail "screen smoke: typed line missing"; }
  h screenshot scr --image "$tmp/scr.png" || fail "screen smoke: screenshot --image failed"
  head -c 8 "$tmp/scr.png" | od -An -c | grep -q 'P   N   G' || fail "screen smoke: image is not a PNG"
  rm -rf "$tmp"
}

[ "$(uname -s)" = Darwin ] || fail "expected Darwin runner, got $(uname -s)"

actual_arch=$(uname -m)
expected_arch="${BACKMUX_EXPECT_UNAME_M:-}"
if [ -n "$expected_arch" ] && [ "$actual_arch" != "$expected_arch" ]; then
  fail "expected runner arch $expected_arch, got $actual_arch"
fi

version=$(bash .github/scripts/resolve_version.sh --base)
cc_bin="${CC:-clang}"
cargo_profile="${CARGO_PROFILE:-dev-fast}"
th_target="${TH_TARGET:-}"

make_args=(
  "CC=${cc_bin}"
  "CARGO_PROFILE=${cargo_profile}"
  STATIC_LDFLAGS=
  TH_CARGOFLAGS=--lib
  'CFLAGS=-std=c11 -Wall -Wextra -Wpedantic -Werror -O2'
)
if [ -n "$th_target" ]; then
  make_args+=("TH_TARGET=${th_target}")
fi

jobs=$(sysctl -n hw.ncpu 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)
if [ "${BACKMUX_SKIP_REBUILD:-0}" != 1 ]; then
  # Preserve warm incremental C/Rust objects; never run an unconditional make clean.
  make -j"$jobs" "${make_args[@]}"
fi

file_out=$(file ./backmux)
printf '%s\n' "$file_out"
printf '%s\n' "$file_out" | grep -Fq 'Mach-O' || fail "backmux is not a Mach-O binary"
case "$actual_arch" in
  arm64) printf '%s\n' "$file_out" | grep -Fq 'arm64' || fail "arm64 runner did not build arm64 binary" ;;
  x86_64) printf '%s\n' "$file_out" | grep -Fq 'x86_64' || fail "x86_64 runner did not build x86_64 binary" ;;
  *) fail "unsupported macOS runner arch: $actual_arch" ;;
esac

./backmux help system | grep -Fq 'macOS: /var/db/backmux' || fail "macOS system store help is missing"
./backmux --version | grep -Eq "^(v?${version}|${version}-|dev|[0-9a-f]{7,40}).*$" || fail "unexpected version output"
run_native_smoke
run_screen_smoke

# Pure C unit test (no Rust prerequisites); honors CC/CARGO_PROFILE/STATIC_LDFLAGS=.
make -j"$jobs" screen-test "${make_args[@]}"
echo "Checking version selection"
bash tests/test_version_makefile.sh
echo "Checking release installation"
bash tests/test_release_installer.sh

tmpdir=$(mktemp -d)
trap 'rm -rf "$tmpdir"' EXIT

default_out="$tmpdir/install-default.out"
capture "$default_out" env BACKMUX_VERSION="$version" BACKMUX_INSTALL_DRY_RUN=1 sh install.sh
case "$actual_arch" in
  arm64) grep -Fq "artifact: backmux-${version}-macos-arm64.tar.xz" "$default_out" || fail "default installer did not select arm64 macOS artifact" ;;
  x86_64) grep -Fq "artifact: backmux-${version}-macos-x86_64.tar.xz" "$default_out" || fail "default installer did not select x86_64 macOS artifact" ;;
esac

system_out="$tmpdir/install-system.out"
capture "$system_out" env BACKMUX_VERSION="$version" BACKMUX_INSTALL_DRY_RUN=1 sh install.sh --system
grep -Fq 'mode:     system' "$system_out" || fail "system dry-run did not select system mode"
grep -Fq 'install:  /usr/local/bin/backmux' "$system_out" || fail "system dry-run did not target /usr/local/bin"

arm_out="$tmpdir/install-arm64.out"
capture "$arm_out" env BACKMUX_VERSION="$version" BACKMUX_INSTALL_DRY_RUN=1 BACKMUX_INSTALL_TEST_OS=Darwin BACKMUX_INSTALL_TEST_ARCH=arm64 sh install.sh
grep -Fq "artifact: backmux-${version}-macos-arm64.tar.xz" "$arm_out" || fail "arm64 installer simulation selected wrong artifact"

x64_out="$tmpdir/install-x86_64.out"
capture "$x64_out" env BACKMUX_VERSION="$version" BACKMUX_INSTALL_DRY_RUN=1 BACKMUX_INSTALL_TEST_OS=Darwin BACKMUX_INSTALL_TEST_ARCH=x86_64 sh install.sh
grep -Fq "artifact: backmux-${version}-macos-x86_64.tar.xz" "$x64_out" || fail "x86_64 installer simulation selected wrong artifact"

bad_out="$tmpdir/install-bad-arch.out"
if env BACKMUX_VERSION="$version" BACKMUX_INSTALL_DRY_RUN=1 BACKMUX_INSTALL_TEST_OS=Darwin BACKMUX_INSTALL_TEST_ARCH=armv7l sh install.sh >"$bad_out" 2>&1; then
  fail "unsupported macOS arch dry-run unexpectedly succeeded"
fi
grep -Fq 'unsupported macOS architecture' "$bad_out" || fail "unsupported macOS arch error was unclear"

printf 'macos-ci: %s checks passed for %s\n' "$version" "$actual_arch"
