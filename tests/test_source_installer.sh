#!/usr/bin/env bash
# Exercise the release script without downloading Rust or touching the user's installation.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
bash .github/scripts/prepare_installer.sh v1.2.3 "$tmp/dist"
script="$tmp/dist/install-source.sh"
sh "$script" --help | grep -q 'from v1.2.3'
mkdir -p "$tmp"/{bin,home,src/{scripts,crates/{backmux-app,libth}}}
cp scripts/check_rust.sh "$tmp/src/scripts/"
cp crates/backmux-app/Cargo.toml "$tmp/src/crates/backmux-app/"
touch "$tmp/src/crates/libth/Cargo.toml"
cd "$tmp/src"
export HOME="$tmp/home" PATH="$tmp/bin:$PATH"
unset RUSTC RUSTUP_TOOLCHAIN MAKEFLAGS MFLAGS
cat >"$tmp/bin/rustc" <<'EOF'
#!/bin/sh
echo "rustc ${SELECTED:-1.97.0} (fixture)"
EOF
cat >"$tmp/bin/cargo" <<'EOF'
#!/bin/sh
exit 0
EOF
cat >"$tmp/bin/rustup" <<'EOF'
#!/bin/sh
echo "$*" >>"$HOME/actions"
case "$*" in
    'run 1.98.0 cargo --version') test -f "$HOME/installed" ;;
    'toolchain install 1.98.0 --profile minimal --no-self-update') touch "$HOME/installed" ;;
    'run 1.98.0 make '*) export SELECTED=$2; shift 2; exec "$@" ;;
    *) exit 2 ;;
esac
EOF
chmod +x "$tmp/bin/"*
cat >Makefile <<'EOF'
check-rust:
	@sh scripts/check_rust.sh
backmux: check-rust
	@printf '%s\n' '#!/bin/sh' 'echo fixture' >backmux
	@chmod +x backmux
install: backmux
	@mkdir -p "$(BINDIR)"
	@cp backmux "$(BINDIR)/"
EOF
# No controlling terminal must never consent to an installation.
python3 - "$script" <<'PY'
import os, pty, signal, subprocess, sys
cmd = ["sh", sys.argv[1], "--local"]
p = subprocess.run(cmd, start_new_session=True, capture_output=True, timeout=15)
assert p.returncode and b"No interactive terminal" in p.stderr
assert b"rustup run 1.98.0 make" in p.stderr
assert not os.path.exists("backmux")

def answer(reply):
    pid, fd = pty.fork()
    if not pid:
        signal.alarm(15)
        os.execvp("sh", cmd)
    try:
        output = b""
        while b"[y/N]" not in output:
            output += os.read(fd, 4096)
        os.write(fd, reply + b"\n")
        return os.waitpid(pid, 0)[1]
    finally:
        os.close(fd)

assert answer(b"") != 0
assert not os.path.exists(os.path.expanduser("~/installed"))
assert answer(b"y") == 0
assert os.path.exists(os.path.expanduser("~/installed"))
PY
test -f "$HOME/installed"
# The same build can reuse an existing secondary compiler, then use a newer default.
rm "$HOME/actions"
sh "$script" --local
if grep -q "^toolchain install" "$HOME/actions"; then exit 1; fi
cmp backmux "$HOME/.local/bin/backmux"
grep -q '^run 1.98.0 make install ' "$HOME/actions"
rm "$HOME/actions"
SELECTED=1.100.1 sh "$script" --local
test ! -e "$HOME/actions"
test "$(rustc --version)" = 'rustc 1.97.0 (fixture)'
if sh "$script" --bad-flag 2>/dev/null; then exit 1; fi
echo "PASS: source installer, pinned release, compiler selection and noninteractive refusal"
