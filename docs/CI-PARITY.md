# CI parity contract

[Docs index](index.md) | [Contributing](../CONTRIBUTING.md)

Backmux's tests run in lanes split by speed tier and privilege model. A root
run can hide bugs that only ordinary users hit, and a plain user run skips the
root tests, so each lane covers what the others cannot while keeping PR feedback
within a 5-minute warm budget.

## Local lanes

### Fast iteration lane: `make test-fast` / `scripts/ci.sh --fast`

```sh
make test-fast          # lint + parallel C & Rust unit tests (<= 90s target)
bash scripts/ci.sh --fast
```

Use this during day-to-day development. It uses the `CARGO_PROFILE=dev-fast`
profile (`opt-level=1`, `lto=false`, `codegen-units=16`) and runs version sync,
lints (`<= 2s`), `libth` tests/clippy, modular SBOM checks, and `make -j test-fast`
without destructive mid-script `make clean` calls.

### Normal full lane: `scripts/ci.sh`

```sh
bash scripts/ci.sh     # same as: make ci
```

Run it as a normal user. It refuses UID 0, because a root run can mask bugs
that only exist for ordinary users. It runs, in order:

1. the version-sync check (`scripts/check_version_sync.sh`);
2. a default-link build (static on Linux, dynamic on macOS) and a dynamic
   build, both with `-Werror` and `CARGO_PROFILE=dev-fast`;
3. `make -j test` (parallelized C unit tests and standalone test scripts),
   which includes `test-040`;
4. `make -j test` under ASan/UBSan (`SAN=1`, isolated `obj-san`/`obj-test-san`
   directories), if the compiler supports it;
5. parallel `cppcheck -j"$(nproc)"`, if installed;
6. the layer-dependency, file-size, and architecture-invariant lints
   (`make lint`);
7. `libth` tests/clippy and modular `mux`/`slim` SBOM checks.

A step the local toolchain cannot run is reported as SKIPPED, never passed.

### Privilege-delegation lane: `scripts/test_root.sh`

```sh
bash scripts/test_root.sh
```

Run it as a normal user with passwordless sudo; it refuses UID 0. The suite
elevates only the tests that model root behavior. This keeps the
`SUDO_UID`/`SUDO_USER` provenance those tests check, and keeps the
normal-user assertions meaningful. It sets `BACKMUX_REQUIRE_ROOT_TESTS=1`, so a
skipped root test fails the lane.

Optional acceleration flags used by CI:

- `BACKMUX_PREBUILT_TEST_BIN=/abs/path/to/backmux-test`: reuses a prebuilt
  `backmux-test` binary without recompiling Rust or C in the temp workspace.
- `BACKMUX_ROOT_ONLY=1`: scopes execution to privilege-sensitive tests (used by
  PR/push Tier 2; default `0` runs the full suite for nightly and releases).

Do not replace this lane with `sudo make test`. A whole-suite root run sees
no invoking user, so it cannot test provenance.

`scripts/linux.sh` runs both local lanes inside the CI image:
`scripts/linux.sh` for the normal lane, `scripts/linux.sh root` for this one.

## GitHub CI lanes (`.github/workflows/ci.yml`)

GitHub CI uses a lightweight `changes` job (pure `git diff`) to split work into
a fast blocking **Tier 1** PR gate (hard budget: `<= 5 min` warm) and a
conditional **Tier 2** heavy regression and cross-platform matrix. Docs-only
changes run `lint` alone.

### Tier 1 — Fast blocking PR gate

| Job | Trigger | What it runs |
| --- | --- | --- |
| `lint` | Always (sole job on docs-only PRs) | `make lint` and `bash scripts/check_version_sync.sh`. |
| `rust-checks` | `rust \|\| libth \|\| ci` | Cached `cargo test --locked` (`libth`, `backmux-app`, `backmux`), `clippy -D warnings`, and `mux`/`slim` SBOM checks. |
| `web-checks` | `web \|\| ci` | Cached `cd web && npm ci && npm test && npm run check && npm run lint`. |
| `build-linux` | `c_src \|\| rust \|\| libth \|\| ci` | Cached (`Swatinem/rust-cache@v2` + `ccache`) single-pass `CARGO_PROFILE=dev-fast` `-Werror` build of `backmux`, `backmux-dynamic`, `backmux-test`, `backmux-shim`, `viewer-demo`, `th6_text`, `stream_probe`, and `terminal-history`, uploaded as short-lived artifacts (`retention-days: 1`). |
| `fast-tests` | `needs: [changes, build-linux]` | Downloads prebuilt artifacts (zero Rust recompile), runs all 10 C unit tests in parallel, `test_static_resolver.sh`, `BACKMUX_IDLE_WAIT_S=2 test_events_step2.sh`, `test_040_dockerish.sh`, and version/installer checks when `installer \|\| ci`. |
| `static-analysis` | `c_src \|\| ci` | Parallel `cppcheck -j"$(nproc)"` across `src/`. |

### Tier 2 — Heavy regression & cross-platform matrix

Runs automatically on `push` to `main`/`dev`, `workflow_dispatch`, or PRs
labeled `full-ci` (skipped on routine PR iterations unless labeled `full-ci`).

| Job | What it runs |
| --- | --- |
| `linux-e2e-shard` (`1/3`, `2/3`, `3/3`) | Downloads prebuilt `backmux-test` (zero Rust recompile), runs sharded `BACKMUX_TEST_SHARD` `tests/test_backmux.sh`, plus parallel `make test-scripts BACKMUX_SKIP_BUILD=1` on shard `1/3`. |
| `linux-clang-build` | Cached `CC="ccache clang"` `CARGO_PROFILE=dev-fast` `-Werror` build of `backmux`, `backmux-dynamic`, and `backmux-test`. |
| `privilege-delegation` | Downloads prebuilt `backmux-test` (zero Rust recompile), runs `BACKMUX_PREBUILT_TEST_BIN=... BACKMUX_ROOT_ONLY=1 bash scripts/test_root.sh`. |
| `fifo-console` | Downloads prebuilt `backmux-test` (zero Rust recompile), runs console/transport tests under `BACKMUX_CONSOLE_TRANSPORT=fifo` and `LD_PRELOAD=socket-ban.so`. |
| `sanitizers` | Cached `SAN=1 CARGO_PROFILE=dev-fast` build with ASan/UBSan running C unit tests and `tests/test_backmux.sh`. |
| `macos-runtime` (`arm64`, `x86_64`) | Cached `CARGO_PROFILE=dev-fast` macOS build and `.github/scripts/test_macos_ci.sh`. On self-hosted `mac-studio-arm64`, `x86_64` cross-compiles natively (`CC="clang -arch x86_64" TH_TARGET=x86_64-apple-darwin`) and verifies runtime under `arch -x86_64` (`max-parallel: 1`). PRs use GitHub-hosted `macos-15` / `macos-15-intel`. |

## Nightly exhaustive lane (`.github/workflows/nightly.yml`)

Runs daily at `07:00 UTC` (`0 7 * * *`) and on manual dispatch with full idle
waits (`BACKMUX_IDLE_WAIT_S=10`):

- `linux-full-e2e` (all 3 shards + full standalone scripts + C unit tests);
- `root-runner` (full `make test` as root with `SUDO_*` stripped);
- `privilege-delegation` (full `BACKMUX_ROOT_ONLY=0` `scripts/test_root.sh`
  against prebuilt `backmux-test`);
- `fifo-console` (full unfiltered `test_backmux.sh` + `test-scripts` under
  `BACKMUX_CONSOLE_TRANSPORT=fifo`, plus full `test_backmux.sh` under
  `socket-ban.so`);
- `sanitizers` (full `make test` under `SAN=1` ASan/UBSan);
- `macos-runtime` (`arm64` and `x86_64` on `mac-studio-arm64`).

## Parity gaps between `make ci` and GitHub CI

A passing local `make ci` run does not cover every GitHub CI job:

- **Compiler coverage:** `scripts/ci.sh` builds with one compiler (`CC`,
  defaulting to `cc`). On a Linux host without `clang`, `make ci` tests GCC
  only and misses Clang-only `-Werror` diagnostics.
- **Operating system coverage:** `scripts/ci.sh` tests only the host
  operating system. A Linux run misses macOS arm64 and x86_64 builds and
  platform `#ifdef` paths.
- **Privilege and transport lanes:** `make ci` does not run
  `privilege-delegation`, `root-runner` (`sudo env -u SUDO_* make test`),
  or `fifo-console` (`BACKMUX_CONSOLE_TRANSPORT=fifo` and `socket-ban.so`).
- **Static analysis versions:** Local `cppcheck` can be older than the
  version on GitHub Actions runners. Keep the `cppcheck` flags aligned across
  `scripts/ci.sh` and `.github/workflows/ci.yml`.

## Release gate (`.github/workflows/release.yml`)

Release publication depends on both test jobs succeeding:

1. `test`: cached `CARGO_PROFILE=dev-fast` build + `test_static_resolver.sh` +
   `make -j test` as the non-root runner; uploads prebuilt test binaries;
2. `privilege-delegation-test` (`needs: [test]`): downloads the prebuilt
   `backmux-test` binary and runs `BACKMUX_PREBUILT_TEST_BIN=... bash scripts/test_root.sh`
   with zero Rust recompile.

The release workflow also requires all 11 Linux and both macOS `RELEASE_SIZE=1`
artifacts:

- `shims` caches Cargo dependencies in `target/shims` (`Swatinem/rust-cache@v2`)
  and builds the four embedded shims (`scripts/build_remote_builds.sh`).
- `build-linux` caches Cargo dependencies in `target/release-size` per target
  and caches Zig `0.13.0` (`actions/cache@v4`) for the musl targets.
- `build-macos` runs serially (`max-parallel: 1`) on `mac-studio-arm64` with
  per-arch `Swatinem/rust-cache@v2` (`target/release-size`), cross-compiling
  `macos-x86_64` natively (`CC="clang -arch x86_64" TH_TARGET=x86_64-apple-darwin`)
  and verifying runtime under `arch -x86_64` with `BACKMUX_SKIP_REBUILD=1`.

On a release tag, the workflow publishes the archives, installer, and checksum
manifest, then verifies that the published installer downloads and runs the
matching Linux binary.

## Build profile check

On Linux, initialize the libth submodule before running `python3 tests/check_build_profiles.py`.
The check builds both profiles in a temporary copy.
It compares the static, dynamic and test executables with each profile's cached binaries.
It also compares each embedded shim with the stripped local shim.
The check fails if a cached switch runs the C compiler, linker or Cargo.

## Static analysis parity

`cppcheck` versions differ between local machines and GitHub runners. Keep the
`cppcheck` command aligned in `scripts/ci.sh` and `.github/workflows/ci.yml`
(both using `-j"$(nproc)"`); tool versions can still affect results. Add any
targeted suppression in both places, with its reason in the commit message.
