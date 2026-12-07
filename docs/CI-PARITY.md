# CI parity contract

[Docs index](index.md) | [Contributing](../CONTRIBUTING.md)

Backmux's tests run in lanes split by privilege model. A root run can hide
bugs that only ordinary users hit, and a plain user run skips the root
tests, so each lane covers what the others cannot.

## Local lanes

### Normal lane: `scripts/ci.sh`

```sh
bash scripts/ci.sh     # same as: make ci
```

Run it as a normal user. It refuses UID 0, because a root run can mask bugs
that only exist for ordinary users. It runs, in order:

1. the version-sync check (`scripts/check_version_sync.sh`);
2. a default-link build (static on Linux, dynamic on macOS) and a dynamic
   build, both with `-Werror`;
3. `make test`, which includes `test-040`;
4. `make test` under ASan/UBSan, if the compiler supports it;
5. cppcheck, if installed;
6. the layer-dependency lint (`scripts/lint_layers.sh`).

A step the local toolchain cannot run is reported as SKIPPED, never passed.

### Privilege-delegation lane: `scripts/test_root.sh`

```sh
bash scripts/test_root.sh
```

Run it as a normal user with passwordless sudo; it refuses UID 0. The suite
elevates only the tests that model root behavior. This keeps the
`SUDO_UID`/`SUDO_USER` provenance those tests check, and keeps the
normal-user assertions meaningful. It sets `BACKMUX_REQUIRE_ROOT_TESTS=1`, so a
skipped root test fails the lane. It builds in a private temp copy, so the
source tree is never changed.

Do not replace this lane with `sudo make test`. A whole-suite root run sees
no invoking user, so it cannot test provenance.

`scripts/linux.sh` runs both local lanes inside the CI image:
`scripts/linux.sh` for the normal lane, `scripts/linux.sh root` for this one.

## GitHub CI lanes (`.github/workflows/ci.yml`)

| Job | What it runs |
| --- | --- |
| `build-and-test` (gcc, clang) | Static and dynamic `-Werror` builds, then `make test`, as the non-root runner. |
| `privilege-delegation-test` | `bash scripts/test_root.sh`. |
| `root-runner` | `make test` as root with the `SUDO_*` variables removed. The suite then acts as a throwaway user per test. |
| `fifo-console` | `make test` with `BACKMUX_CONSOLE_TRANSPORT=fifo`, then `tests/test_backmux.sh` with Unix sockets denied through an `LD_PRELOAD` shim, so the FIFO fallback runs for real. |
| `macos-runtime` (arm64, x86_64) | `.github/scripts/test_macos_ci.sh`: a `-Werror` clang build, launch and screen smoke tests, `screen-test`, the version and installer tests, and installer dry runs. It does not run `tests/test_backmux.sh`. |
| `sanitizers` | `make test` under ASan/UBSan with gcc. |
| `static-analysis` | cppcheck. |
| `layer-dependencies` | `make lint`. Checks layer dependencies and first-party file sizes. |

The build, sanitizer, cppcheck, and lint jobs share their check commands
with `scripts/ci.sh`; they do not invoke that script. The version-sync
check is included in the local script, not the CI workflow. Root-runner,
FIFO, and macOS checks are separate lanes and are not included in `make ci`.

The workflow runs on pushes and pull requests targeting `main`, and on
manual dispatch.

## Release gate (`.github/workflows/release.yml`)

Release publication depends on both test jobs succeeding:

1. `test`: `make test` as the non-root runner;
2. `privilege-delegation-test`: `scripts/test_root.sh`.

The release workflow also requires all 11 Linux and both macOS artifacts.
The `shims` job first builds the four shims that `--host` copies to a remote
machine (`scripts/build_remote_builds.sh`: Linux x86_64 and aarch64 on
Ubuntu, both macOS shims on one Mac). Every Linux and macOS build downloads
them into `remote-builds/`, builds with `BUILD_SHIM=0`, and fails unless the
binary embeds all four. Each Linux build runs a version check, using QEMU
when it cross-compiles.
Both macOS jobs run the platform smoke tests. On a release tag, the workflow
publishes the archives, installer, and checksum manifest. It then verifies
that the published installer downloads and runs the matching Linux binary.

## Static analysis parity

cppcheck versions differ between local machines and GitHub runners. Keep the
cppcheck command identical in `scripts/ci.sh` and `.github/workflows/ci.yml`,
to keep the checks aligned; tool versions can still affect results. Add any targeted suppression in
both places, with its reason in the commit message.
