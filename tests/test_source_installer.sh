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
import os, pty, select, signal, subprocess, sys, time
cmd = ["sh", sys.argv[1], "--local"]
p = subprocess.run(cmd, start_new_session=True, capture_output=True, timeout=15)
assert p.returncode and b"No interactive terminal" in p.stderr
assert b"rustup run 1.98.0 make" in p.stderr
assert not os.path.exists("backmux")

def answer(reply):
    # Only /dev/tty needs a terminal. Capture the prompt and build output
    # through pipes so a closed terminal cannot leave the reader spinning.
    master, slave = pty.openpty()
    slave_open = True
    child = """
import fcntl, os, sys, termios
os.setsid()
fcntl.ioctl(0, termios.TIOCSCTTY, 0)
os.execvp("sh", sys.argv[1:])
"""
    try:
        proc = subprocess.Popen([sys.executable, "-c", child, *cmd], stdin=slave,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        os.close(slave)
        slave_open = False
        prompt = b""
        deadline = time.monotonic() + 60.0
        while b"[y/N]" not in prompt:
            if proc.poll() is not None:
                break
            rem = deadline - time.monotonic()
            if rem <= 0:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                try:
                    proc.communicate(timeout=5)
                except subprocess.TimeoutExpired:
                    pass
                raise AssertionError(f"timed out waiting for [y/N] prompt; got: {prompt!r}")
            r, _, _ = select.select([master], [], [], min(rem, 0.25))
            if r:
                try:
                    chunk = os.read(master, 4096)
                except OSError:
                    break
                if not chunk:
                    break
                prompt += chunk
        if b"[y/N]" in prompt:
            os.write(master, reply + b"\n")
        try:
            _, output = proc.communicate(timeout=25)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                proc.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                pass
            raise
        assert b"[y/N]" in output or b"[y/N]" in prompt, (prompt, output)
        if reply:
            assert proc.returncode == 0, (prompt, output)
        return proc.returncode
    finally:
        if slave_open:
            os.close(slave)
        os.close(master)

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
