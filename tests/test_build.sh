# Sourced by test_backmux.sh. Compare the build inputs with the source
# tree independently of archive timestamps and any existing build.
test_build_nested_rust_sources() {
  local expected="$TEST_ROOT/expected" actual="$TEST_ROOT/actual"
  find crates/libth/build.rs crates/backmux/build.rs crates/libth/src crates/backmux/src crates/backmux-app/src -type f -name '*.rs' |
    LC_ALL=C sort >"$expected" || return 1
  MAKEFLAGS= make -s --no-print-directory -f Makefile -f - print-rust-inputs <<'MAKE' >"$actual.raw" || return 1
print-rust-inputs:
	@printf '%s\n' $(filter %.rs,$(APP_SRCS))
MAKE
  LC_ALL=C sort "$actual.raw" >"$actual" || return 1
  diff -u "$expected" "$actual"
}

# A separate tree protects the binary running this suite from a clean build.
test_build_artifact_coexistence() {
  local src="$TEST_ROOT/tree" jobs
  mkdir "$src" || return 1
  cp -R Makefile src include third_party scripts "$src/" || return 1
  mkdir -p "$src/.github/scripts" "$src/crates/libth" "$src/crates/backmux" && cp .github/scripts/resolve_version.sh "$src/.github/scripts/" || return 1
  cp -R crates/libth/include "$src/crates/libth/" || return 1 # th.h; the library itself is the one this tree built
  cp -R crates/backmux/include "$src/crates/backmux/" || return 1 # backmux_ffi.h
  # Two object sets from scratch, so: in parallel, unoptimized, and without
  # the outer build's flags (a sanitizer run passes them down in MAKEFLAGS).
  # What is tested is the artifacts' names, not their code; a sanitizer
  # build on a two-core runner outlasted the per-test timeout.
  jobs=$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)
  MAKEFLAGS= make -j"$jobs" -C "$src" backmux CFLAGS='-std=c11 -O0' LDFLAGS= STATIC_LDFLAGS= \
    EXTRA_CPPFLAGS=-DBACKMUX_TESTING VERSION=test TH_LIB="$PWD/target/release/libth.a" TH_SRCS= \
    APP_LIB="$PWD/target/release/libbackmux_app.a" APP_SRCS= >/dev/null || return 1
  [ -x "$src/backmux" ] || return 1
  MAKEFLAGS= make -j"$jobs" -C "$src" backmux-dynamic backmux-test CFLAGS='-std=c11 -O0' LDFLAGS= TEST_LDFLAGS= \
    EXTRA_CPPFLAGS=-DBACKMUX_TESTING VERSION=test TH_LIB="$PWD/target/release/libth.a" TH_SRCS= \
    APP_LIB="$PWD/target/release/libbackmux_app.a" APP_SRCS= >/dev/null || return 1
  [ -x "$src/backmux" ] && [ -x "$src/backmux-dynamic" ] && [ -x "$src/backmux-test" ]
}

test_build_rust_minimum() {
  local mock="$TEST_ROOT/rustc" output
  printf '%s\n' '#!/bin/sh' 'echo "rustc $MOCK_VERSION (fixture)"' >"$mock" || return 1
  chmod +x "$mock" || return 1
  if output=$(MAKEFLAGS= RUSTC="$mock" MOCK_VERSION=1.96.0 make -s backmux 2>&1); then
    echo "An unsupported compiler reached the build" >&2
    return 1
  fi
  [[ "$output" == *'Rust 1.98 or newer'*'1.96.0'* ]] || return 1
  [[ "$output" == *'https://rustup.rs/'* ]] || return 1
  [[ "$output" == *'rustup toolchain install 1.98.0 --profile minimal --no-self-update && rustup run 1.98.0 make'* ]] || return 1
  [[ "$output" == *'rustup update stable && rustup run stable make'* ]] || return 1
  MAKEFLAGS= RUSTC="$mock" MOCK_VERSION=1.98.0 make -s check-rust || return 1
  MAKEFLAGS= RUSTC="$mock" MOCK_VERSION=1.100.1 make -s check-rust
}
