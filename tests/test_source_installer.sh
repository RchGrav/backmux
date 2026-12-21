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
    # through pipes and drain master so macOS XNU ttydrain() cannot stall exit.
    master, slave = pty.openpty()
    slave_open = True
    master_open = True
    proc = None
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
        err_fd = proc.stderr.fileno()
        out_fd = proc.stdout.fileno()
        open_fds = [err_fd, out_fd, master]
        err_buf = b""
        sent = False
        deadline = time.monotonic() + 25.0
        while err_fd in open_fds or out_fd in open_fds:
            rem = deadline - time.monotonic()
            if rem <= 0:
                if master_open:
                    os.close(master)
                    master_open = False
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except (ProcessLookupError, PermissionError):
                    proc.kill()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    pass
                raise AssertionError(f"timed out waiting for installer; stderr={err_buf!r}")
            r, _, _ = select.select(open_fds, [], [], min(rem, 0.25))
            for fd in r:
                try:
                    chunk = os.read(fd, 4096)
                except OSError:
                    chunk = b""
                if not chunk:
                    open_fds.remove(fd)
                elif fd == err_fd:
                    err_buf += chunk
                    if not sent and b"[y/N]" in err_buf:
                        os.write(master, reply + b"\n")
                        sent = True
        if master_open:
            os.close(master)
            master_open = False
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                proc.kill()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                pass
            raise AssertionError(f"timed out waiting for installer exit; stderr={err_buf!r}")
        assert b"[y/N]" in err_buf, err_buf
        if reply:
            assert proc.returncode == 0, err_buf
        return proc.returncode
    finally:
        if slave_open:
            os.close(slave)
        if master_open:
            os.close(master)
        if proc is not None:
            if proc.stdout is not None:
                proc.stdout.close()
            if proc.stderr is not None:
                proc.stderr.close()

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
