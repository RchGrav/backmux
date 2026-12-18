# Contributing to Backmux

Rust owns application startup and the compositor event loop. C11 implements
the command parser, process runtime and console operations. Follow the
[ownership rules](AGENTS.md#application-ownership) when adding features.
See [Build and install from source](docs/install.md#manual-build).
The terminal history library, libth, is its own repository
([RchGrav/libth](https://github.com/RchGrav/libth)), checked out at
`crates/libth` as a git submodule. To change libth, commit and push the
change in that repository, then commit the new submodule commit in Backmux.
Validate changes
with checks that exercise the affected behavior. Product wording follows
[AGENTS.md](AGENTS.md), the [glossary](docs/glossary.md), and
[help maintenance](docs/help.md).

## Checks

| You want | Run | What it does |
| --- | --- | --- |
| The full local check (macOS or Linux) | `make ci` | Runs `scripts/ci.sh`: version-sync check, default-link and dynamic `-Werror` builds, `make test`, ASan/UBSan, cppcheck (if installed), and the layer lint. A missing tool is reported as SKIPPED, never passed. Refuses to run as root. |
| Linux results from any host | `scripts/linux.sh` | Builds `docker/Dockerfile.linux-ci` with Apple `container`, Docker, or Podman (first found), copies your working tree into the container, and runs `scripts/ci.sh` there as the non-root `ci` user. Your tree is not changed. |
| The privilege-delegation lane | `scripts/linux.sh root` | Runs `scripts/test_root.sh` in the container as the non-root `ci` user with passwordless sudo. Tests elevate one at a time, and `BACKMUX_REQUIRE_ROOT_TESTS=1` turns any skip into a failure. On a Linux host with passwordless sudo, `bash scripts/test_root.sh` runs it directly. |
| Source checks | `make lint` | Checks layer dependencies and first-party file sizes. |

GitHub CI runs the same build, sanitizer, cppcheck, and lint commands as
separate jobs, and adds lanes `make ci` does not have. See
[docs/CI-PARITY.md](docs/CI-PARITY.md) for every lane.

On macOS, `make ci` is the only place the `__APPLE__` code is sanitized, and
GitHub's macOS job does not run `tests/test_backmux.sh`. Linux runtime paths require Linux, through `scripts/linux.sh` or a Linux
host. cppcheck runs locally wherever it is installed. Before a release,
run `make ci` on a Mac and the Linux checks as well.

## Release builds

Run `scripts/release_build.sh` to write optimized archives into `dist/`.
On macOS it builds for the host architecture. On Linux it builds the native
glibc packages and uses installed cross-compilers for the other glibc targets.
Install Zig 0.13.0 for the musl packages. The release script uses Rustup to
install matching Rust targets. The MIPS build compiles the standard library
from a pinned nightly toolchain because Rust does not distribute that target.
Install Python 3 for the MIPS build. The build uses a temporary copy of
Monty 1.7.0 with a OnceLock hash cache because MIPS32 lacks 64-bit atomics.
The override leaves the Cargo registry and builds for other platforms unchanged.
Install QEMU user-mode emulators to run cross-built binaries before packaging.

Run `scripts/linux.sh release` to build Linux archives in a container with
Zig and the GNU cross-compilers for arm64 and armhf. Release scripts refuse
dirty tagged checkouts. They strip the packaged binaries and use `xz` to
compress the archives. Install `xz` before running the scripts on your host.

From a clean checkout of the matching remote branch, run
`scripts/deploy.sh vX.Y.Z` to test and publish a release. Pass `--dry-run` to
check the branch and tag before deploying. The GitHub workflow builds every
target, prepares the versioned installer and checksums, and publishes the
assets. The deploy script waits for the workflow and tests the published
installer in a temporary directory.

## Tests

- `tests/test_backmux.sh` is the black-box regression suite. It runs the built
  binary and checks stdout, stderr, exit codes, and the filesystem.
  `BACKMUX_TEST_ONLY='<regex>'` runs only the tests whose function name or
  description match. Tests run in parallel, one per CPU by default;
  `BACKMUX_TEST_JOBS=N` sets the number, and `BACKMUX_TEST_JOBS=1` runs them
  one at a time with live output. A run as root, where tests share one test
  user's home, is always one at a time. Before the summary, the runner lists
  the 10 slowest tests; `BACKMUX_TEST_SLOWEST=N` changes the number, and 0
  turns the list off. In a parallel run, the times include waiting for a
  CPU. The runner is `tests/lib_runner.sh`.
- `tests/screen_test.c` unit-tests the terminal screen, snapshots, input
  encoding, and the chat compositor (`make screen-test`).
- `tests/marks_test.c` unit-tests the combining characters a cell holds:
  stacked marks, the 30-character limit, the tables that store them, and
  their snapshot format (`make marks-test`).
- `tests/test_040_dockerish.sh` checks the Docker-style command surface against
  `backmux-test` (`make test-040`).
- `tests/test_version_makefile.sh` and `tests/test_release_installer.sh` cover
  version resolution and `install.sh`.
- `make test` runs all of the above.
- Some suite tests drive real terminal programs: tmux, whiptail, vim, micro,
  and python3 (Debian/Ubuntu: `apt install tmux whiptail vim-tiny micro
  python3`). A test whose program is missing reports SKIP. Install them all,
  because a skipped test provides no validation. The Linux CI image includes
  these dependencies; hosted Linux test jobs install the terminal programs.

Conventions:

- A test that needs something absent (a root actor, `setsid`) calls
  `skip "<reason>"`. It is reported as SKIP, not as a PASS that tested
  nothing. `BACKMUX_REQUIRE_ROOT_TESTS=1` turns every skip into a failure;
  `scripts/test_root.sh` sets it.
- Assert the specific observable: exact exit code, file mode and owner,
  exact output, not just "exit 0". Add a negative test for every refusal
  path.
- Security-sensitive changes (store layout and modes, sudo routing, the
  signal path, console sockets, message-text sanitizing) need a test that fails
  if the invariant regresses. See `test_system_store_*`,
  `test_*_sudo_provenance`, `test_signal_*`, and `test_msg_*` for the pattern.

## Architecture

Source is layered under `src/`, with public headers in `include/backmux/`:

`core`/`screen` → `platform` → `store` → `term` → `console` → `access` →
`runtime` → `cli`/`main`

A lower layer never includes a higher layer's header; `make lint` enforces
this. Internal symbols use the `backmux_` prefix.
