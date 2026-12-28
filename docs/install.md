# Installing Backmux

[Docs index](index.md) | [Repository README](../README.md)

The release workflow builds artifacts for Linux and macOS. The installer detects your platform and picks the matching artifact. It checks the artifact against the release `SHA256SUMS` and validates the archive layout. Then it installs the `backmux` binary and runs it once to verify it. It refuses to install when the checksum is missing, malformed, or wrong.

## One-line install

```sh
curl -LsSf https://github.com/RchGrav/backmux/releases/latest/download/install.sh | sh
```

If the system has `wget` instead of `curl`:

```sh
wget -qO- https://github.com/RchGrav/backmux/releases/latest/download/install.sh | sh
```

The installer needs `curl` or `wget`, `sha256sum` or `shasum`, `tar`, `awk`,
`sed`, and `mktemp`. Release archives use XZ compression. With GNU `tar`,
install `xz` first if it is missing. macOS `tar` reads XZ directly.

## Where it installs

- Root installs to `/usr/local/bin`.
- A normal user installs to `/usr/local/bin` when it is writable, otherwise to `$HOME/.local/bin`.
- `BACKMUX_INSTALL_DIR` installs to that directory instead.

Force a system install from a normal shell. This targets `/usr/local/bin` and runs `sudo` only when the current process cannot write there:

```sh
curl -LsSf https://github.com/RchGrav/backmux/releases/latest/download/install.sh | sh -s -- --system
```

`BACKMUX_INSTALL_SYSTEM=1` does the same. `BACKMUX_INSTALL_DIR` cannot be combined with `--system`.

The binary gets mode `0755`. A root or sudo install to `/usr/local/bin` sets ownership to uid 0, gid 0 (`root:root` on Linux, `root:wheel` on macOS) where the platform allows it.

## PATH

If the install directory is not on `PATH`, the installer prints:

```text
run now: <dir>/backmux --help
or export: PATH=<dir>:$PATH
```

For a normal user it also appends a `# backmux installer` block that adds the directory to `PATH` in future shells. The block goes to `$BACKMUX_PROFILE` if set, otherwise `~/.zshrc` (zsh), `~/.bashrc` (bash), or `~/.profile`. It is skipped when `BACKMUX_ENV_FILE` is set, when `BACKMUX_UPDATE_PROFILE` is not `1`, or when the profile already has the marker.

## Script and CI handoff

A child process cannot change its parent shell's `PATH`. In scripts, ask for a handoff file and source it:

```sh
curl -LsSf https://github.com/RchGrav/backmux/releases/latest/download/install.sh |
  BACKMUX_ENV_FILE="$PWD/.backmux-env" sh
. "$PWD/.backmux-env"

"$BACKMUX_BIN" --version
```

The handoff file contains:

```sh
export BACKMUX_BIN='/absolute/path/to/backmux'
export PATH='/install/dir':"$PATH"
```

When stdout is not a terminal, the installer also prints one line on stdout: `BACKMUX_BIN=<absolute path>`. All other output goes to stderr.

A custom directory works the same way:

```sh
curl -LsSf https://github.com/RchGrav/backmux/releases/latest/download/install.sh |
  BACKMUX_INSTALL_DIR="$PWD/.bin" \
  BACKMUX_ENV_FILE="$PWD/.backmux-env" \
  sh
. "$PWD/.backmux-env"
```

## Uninstall

The installer also uninstalls. Add `--uninstall` (or `-u`) with the same `--system` flag or `BACKMUX_INSTALL_DIR` the install used. Every install prints the exact command.

```sh
curl -LsSf https://github.com/RchGrav/backmux/releases/latest/download/install.sh | sh -s -- --uninstall
curl -LsSf https://github.com/RchGrav/backmux/releases/latest/download/install.sh | sh -s -- --uninstall --system
```

This removes the binary and the `# backmux installer` PATH block. The block is removed from the profile chosen by the current `$SHELL` (or `BACKMUX_PROFILE`). Backmux state (your processes, logs, and records) is kept. Remove it by hand if you mean to:

- user processes: `~/.local/state/backmux`
- root-managed processes: `/var/lib/backmux` on Linux, `/var/db/backmux` on macOS

## Pinned version

By default the installer uses the latest GitHub release. Each release's own `install.sh` defaults to that release, so pin a version by fetching it:

```sh
curl -LsSf https://github.com/RchGrav/backmux/releases/download/vX.Y.Z/install.sh | sh
```

Or pass a version to any installer, as an argument or as `BACKMUX_VERSION`. Values with and without the leading `v` are equivalent:

```sh
curl -LsSf https://github.com/RchGrav/backmux/releases/latest/download/install.sh | sh -s -- 1.0.0
```

## Environment reference

| Variable | Effect |
| --- | --- |
| `BACKMUX_VERSION` | Version or tag to install. A version argument overrides it. |
| `BACKMUX_INSTALL_SYSTEM` | `1`, `yes`, `true`, or `on` behaves like `--system`. |
| `BACKMUX_INSTALL_DIR` | Install into this directory. Not allowed with `--system`. |
| `BACKMUX_FLAVOR` | Linux artifact: `gnu-static`, `gnu-dynamic`, or `musl-static`. |
| `BACKMUX_ENV_FILE` | Write the handoff file here. Also skips the profile update. |
| `BACKMUX_UPDATE_PROFILE` | Default `1`. Any other value skips the profile update. |
| `BACKMUX_PROFILE` | Profile file to update or clean, instead of the shell's default. |
| `BACKMUX_INSTALL_DRY_RUN` | `1` prints the detection and plan, then exits without changes. |
| `BACKMUX_INSTALLER_VERSION` | Default version when neither an argument nor `BACKMUX_VERSION` is given. A release's `install.sh` sets it to that release; otherwise `latest`. |
| `BACKMUX_REPO_OWNER`, `BACKMUX_REPO_NAME` | GitHub repository to install from. Default `RchGrav/backmux`. |
| `BACKMUX_GITHUB_BASE`, `BACKMUX_GITHUB_API` | GitHub web and API base URLs. Default `https://github.com` and `https://api.github.com`. |

## Selection logic

The installer detects:

- operating system: Linux or macOS.
- CPU architecture: `amd64`, `arm64`, `armhf`, `mipsel`, or `riscv64`.
- Linux libc: `gnu` or `musl`.

There is no native Windows artifact. Use the installer inside WSL.

Default artifact choices:

| Detected target | Artifact choice |
| --- | --- |
| macOS arm64 | `macos-arm64` |
| macOS x86_64 | `macos-x86_64` |
| Linux amd64 glibc | `linux-amd64-gnu-static` |
| Linux amd64 musl | `linux-amd64-musl-static` |
| Linux arm64 glibc | `linux-arm64-gnu-static` |
| Linux arm64 musl | `linux-arm64-musl-static` |
| Linux armhf glibc | `linux-armhf-gnu-static` |
| Linux armhf musl | `linux-armhf-musl-static` |
| Linux mipsel | `linux-mipsel-musl-static` |
| Linux riscv64 | `linux-riscv64-musl-static` |

The installer stops with an error when the platform is unsupported, or when it cannot detect libc on amd64, arm64, or armhf.

### Linux artifact families

Artifact names give the libc and the link mode separately:

- `linux-*-gnu-static`: uses built-in glibc lookups for `/etc/hosts` and DNS. It skips host NSS plug-ins to prevent startup crashes when their glibc differs. Choose `gnu-dynamic` for mDNS, LDAP or other host plug-ins.
- `linux-*-gnu-dynamic`: dynamically linked against the host glibc, so it uses the host's NSS and glibc security updates. Available for amd64, arm64, and armhf.
- `linux-*-musl-static`: statically linked with musl. It has no runtime library dependencies, so it suits minimal containers, rescue systems, and copying one binary between Linux systems.

Static builds (`gnu-static` and `musl-static`) look up accounts in `/etc/passwd` only, because glibc cannot reliably load NSS modules into a static binary. Accounts that exist only in LDAP, SSSD, or NIS are not found. Use `gnu-dynamic` on such hosts.

On glibc hosts the installer defaults to `gnu-static`. Choose another artifact with `BACKMUX_FLAVOR`:

```sh
BACKMUX_FLAVOR=musl-static sh install.sh
BACKMUX_FLAVOR=gnu-dynamic sh install.sh
```

mipsel and riscv64 have only `musl-static`. Any other `BACKMUX_FLAVOR` fails on those.

## Checksum and archive validation

Every release includes a `SHA256SUMS` asset. The installer reads the checksum only from that file. If `SHA256SUMS` is missing, or has no valid 64-hex SHA-256 entry for the selected artifact, installation stops before extraction.

The archive must hold the `backmux` executable at its root. The installer rejects archives that have no root-level `backmux` file, have a symlink in its place, or contain absolute or `..` paths. It does not search the archive for a binary elsewhere, so a malformed archive fails instead of installing the wrong file.

## Install an archive manually

1. Download your `.tar.xz` file and `SHA256SUMS` from the same release.
2. Run `sha256sum FILE` on Linux or `shasum -a 256 FILE` on macOS.
   Compare the result with the entry for that file in `SHA256SUMS`.
3. When the checksum matches, run `tar -xf FILE` in an empty directory.
4. Run `./backmux --version`. Move `backmux` to a directory on `PATH`
   to make the command available from any directory.

## Guided source install

The source installer builds Backmux and replaces `$HOME/.local/bin/backmux`.
It leaves your shell profile unchanged. The first build needs network access
for libth and Cargo dependencies. Existing sessions keep their current executable.

To build the latest published release, run the following command in a terminal.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/latest/download/install-source.sh | sh
```

The release installer downloads its matching tag into a temporary directory.
The copy of the script on the development branch downloads `dev`.
To build your own checkout, including local changes, run this command from its root instead.

```sh
sh install-source.sh --local
```

The installer checks the build tools and offers to fetch a missing libth submodule.
If your compiler is too old, it looks for Rust 1.98.0 alongside it.
If needed, it asks before using rustup to install that version.
It selects the compiler for this build only. Press Enter to decline and stop.
Without a terminal the installer stops at a question and prints recovery instructions.
After installation, run `backmux --version`. If your shell finds a different copy,
run `export PATH="$HOME/.local/bin:$PATH"` and check again.

## Manual build

Install a C11 compiler, GNU Make, Bash, Git and **Rust 1.98 or newer**
with Cargo. Check `rustc --version` before building. The locked Monty
dependencies require 1.98. If you need Rust, follow the [rustup installation
instructions](https://rustup.rs/). Reopen your terminal after installation.

Allow network access for the recursive clone and first build. Git fetches
[libth](https://github.com/RchGrav/libth), the terminal history library,
at the revision Backmux records. Cargo downloads dependencies pinned by
`Cargo.lock` into its local cache. The first build compiles those dependencies
as well as Backmux.

```sh
git clone --recurse-submodules --branch dev https://github.com/RchGrav/backmux.git
cd backmux
make
./backmux --version
```

These commands build the development branch. To build a release, replace
`dev` with its tag. In an existing checkout with an empty `crates/libth`,
run `git submodule update --init --recursive` before `make`.
Run `make check-rust` to check the submodule manifest and compiler version
without compiling.

### If your Rust compiler is too old

If you use rustup, choose one command below. Run it in the Backmux directory
in place of `make`. Both commands build `./backmux`.

**Keep your default compiler.** Install Rust 1.98.0 alongside it and use
that version for this build.

```sh
rustup toolchain install 1.98.0 --profile minimal --no-self-update && rustup run 1.98.0 make
```

**Update stable.** This updates Rust for every project that uses the
stable toolchain. The build uses stable even if the directory selects another version.

```sh
rustup update stable && rustup run stable make
```

For later builds, use `rustup run 1.98.0 make` or `rustup run stable make`
if plain `make` still selects the older compiler. Use the same prefix for
installation, for example `rustup run 1.98.0 make install PREFIX="$HOME/.local"`.

### Install a local build

Install the binary into your user directory with `make install PREFIX="$HOME/.local"`.
Add `$HOME/.local/bin` to `PATH` if your shell cannot find `backmux`.
For staged packaging, set `DESTDIR` to a temporary root directory.

On the development branch, use `make RELEASE_SIZE=1` for a compact build.
Use `make install RELEASE_SIZE=1 PREFIX="$HOME/.local"` to install that build.
Plain `make` selects the default build again.
Each profile keeps its compiled objects, generated files, executable and local shim.
Switching profiles reuses the cached files when the build inputs have not changed.

On Linux, `make` links with `STATIC_LDFLAGS=-static` by default. With glibc this gives a GNU static binary with the `/etc/passwd`-only lookup described above. For a dynamic glibc build, run `make STATIC_LDFLAGS=` or `make backmux-dynamic`. For a musl static build, use a musl-targeting compiler and keep static linking. On macOS, `make` links dynamically.

Use [Contributing](../CONTRIBUTING.md#release-builds) for cross-compilation and release builds.

## Continue

[Back to docs index](index.md)
