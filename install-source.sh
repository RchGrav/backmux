#!/bin/sh
# Build a fresh copy by default. Only --local executes code in the current directory.
set -eu
ref=dev
local_build=no
prefix="$HOME/.local"

note() { printf '%s\n' "$*" >&2; }
stop() { note "Backmux source installer: $*"; exit 1; }
confirm() {
    printf '%s [y/N] ' "$1" >&2
    if ! ( : </dev/tty ) 2>/dev/null; then
        note "No interactive terminal. Run the commands above or rerun in a terminal."
        return 1
    fi
    read -r answer </dev/tty || return 1
    case "$answer" in y|Y|yes|Yes|YES) return 0 ;; *) return 1 ;; esac
}

case "${1:-}" in
    --help|-h)
        cat <<EOF
Usage: sh install-source.sh [--local]
Build Backmux from $ref in a temporary directory and install it in $prefix/bin.
Use --local in a trusted Backmux checkout to build its current files instead.
The installer asks before adding Rust. It leaves your default compiler unchanged.
EOF
        exit 0 ;;
    --local) local_build=yes; shift ;;
esac
[ "$#" -eq 0 ] || stop "Run sh install-source.sh --help for usage."
case "$(uname -s)" in
    Darwin) tools='Run xcode-select --install and finish the installation.' ;;
    Linux)
        tools='Install Git, GNU Make, Bash, a C11 compiler and libc development files.'
        if command -v apt-get >/dev/null; then
            tools='Run sudo apt-get update && sudo apt-get install build-essential git bash'
        elif command -v dnf >/dev/null; then
            tools='Run sudo dnf install gcc make git bash glibc-static'
        fi ;;
    *) stop "Use Linux, macOS or Windows Subsystem for Linux." ;;
esac
for tool in git bash make cc install; do
    command -v "$tool" >/dev/null || stop "Missing $tool. $tools"
done
make --version | grep -q 'GNU Make' || stop "This build requires GNU Make. $tools"
tmp=$(mktemp -d) || stop "Check free space and permissions in your temporary directory."
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
printf '%s\n' '#include <stdio.h>' 'int main(void) { return 0; }' >"$tmp/check.c"
cc -std=c11 "$tmp/check.c" -o "$tmp/check" || stop "The C compiler could not link a test program. $tools"

if [ "$local_build" = no ]; then
    note "Downloading Backmux $ref and its terminal history library, libth."
    git clone --quiet --branch "$ref" --recurse-submodules https://github.com/RchGrav/backmux.git "$tmp/backmux" ||
        stop "Check access to github.com. Run git --version and retry the installer."
    cd "$tmp/backmux"
elif [ ! -f scripts/check_rust.sh ] || [ ! -f crates/backmux-app/Cargo.toml ]; then
    stop "Run sh install-source.sh --local from the root of a Backmux checkout."
elif [ ! -f crates/libth/Cargo.toml ]; then
    note "The libth submodule is missing. To fetch it, run git submodule update --init --recursive"
    confirm "Fetch libth now?" || exit 1
    git submodule update --init --recursive || stop "Check your Git connection and retry the command above."
fi
[ -f crates/libth/Cargo.toml ] || stop "Run git submodule update --init --recursive in your checkout."
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    [ "$(git rev-parse HEAD:crates/libth)" = "$(git -C crates/libth rev-parse HEAD)" ] ||
        stop "libth differs from the recorded revision. Check git -C crates/libth status before running git submodule update --init --recursive."
fi

# Scope compiler selection to the build, including Cargo launched inside make.
build() { make "$@"; }
if ! sh scripts/check_rust.sh 2>"$tmp/rust-error" || ! cargo --version >/dev/null 2>&1; then
    version=$(sh scripts/check_rust.sh --minimum)
    if command -v rustup >/dev/null && rustup run "$version" cargo --version >/dev/null 2>&1; then
        note "Using the installed Rust $version for this build."
    else
        cat "$tmp/rust-error" >&2
        command -v rustup >/dev/null || stop "Install Rust and Cargo from https://rustup.rs/ and reopen your terminal."
        note "To add Rust and Cargo manually, run rustup toolchain install $version --profile minimal --no-self-update"
        confirm "Install Rust $version alongside your existing compiler for this build?" || exit 1
        rustup toolchain install "$version" --profile minimal --no-self-update ||
            stop "Check access to static.rust-lang.org and retry the command above."
    fi
    build() { rustup run "$version" make "$@"; }
fi
build check-rust || stop "Check rustc --version and any RUSTC override."
note "Building Backmux. Cargo downloads dependencies on the first build."
build backmux || stop "The build failed before installation. Check the first error above. For download errors, check access to crates.io and retry."
./backmux --version || stop "The new binary could not start. Installation stopped."
note "Installing $prefix/bin/backmux for this user."
build install PREFIX="$prefix" BINDIR="$prefix/bin" DESTDIR= ||
    stop "Check permissions with ls -ld \"$prefix\" \"$prefix/bin\"."
cmp ./backmux "$prefix/bin/backmux" || stop "The installed file differs from the build."
"$prefix/bin/backmux" --version
if [ "$(command -v backmux || :)" != "$prefix/bin/backmux" ]; then
    note 'To use this build in your shell, run export PATH="$HOME/.local/bin:$PATH"'
fi
note "Run backmux help to get started."
