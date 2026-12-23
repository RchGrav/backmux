"""Exercise the interactive secret prompt with a disposable vault."""
import os
from pathlib import Path
import pty
import select
import subprocess
import sys
import tempfile
import termios

bm = os.path.abspath(sys.argv[1])


def normalize_termios(attrs):
    # Darwin can report PENDIN (0x20000000) in lflag after restoring termios.
    out = list(attrs)
    out[3] &= ~getattr(termios, "PENDIN", 0)
    return out


def check_prompt(cancel, name="mask-test", empty=False, operation="create"):
    master, slave = pty.openpty()
    before = termios.tcgetattr(slave)
    process = subprocess.Popen([bm, "vault", operation, name],
                               stdin=slave, stdout=slave, stderr=slave)

    def expect(data):
        received = b""
        while len(received) < len(data):
            assert select.select([master], [], [], 4)[0], "Prompt feedback timed out"
            received += os.read(master, 4096)
        assert received == data, "Unexpected output from masked prompt"

    try:
        expect(f"Enter value for {name}: ".encode())
        if empty:
            os.write(master, b"\r")
            expect(b"\r\nbackmux: No value entered. Nothing was saved.\r\n")
            assert process.wait(timeout=4) != 0
            assert normalize_termios(termios.tcgetattr(slave)) == normalize_termios(before)
            return
        os.write(master, b"abc")
        expect(b"***")
        os.write(master, b"\x15")
        expect(b"\b \b" * 3)
        os.write(master, "paste-test-123é".encode())
        expect(b"*" * 15)
        os.write(master, b"\x7f")
        expect(b"\b \b")
        if cancel:
            process.send_signal(2)
        else:
            os.write(master, b"\r")
        expect(b"\r\n" if cancel else "\r\nSaved 14 characters · *********t-123\r\n".encode())
        assert (process.wait(timeout=4) != 0) == cancel
        assert normalize_termios(termios.tcgetattr(slave)) == normalize_termios(before)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        os.close(master)
        os.close(slave)


with tempfile.TemporaryDirectory() as root:
    os.environ.update(HOME=root, XDG_STATE_HOME=root + "/state",
                      XDG_CONFIG_HOME=root + "/config",
                      BACKMUX_TEST_SYSTEM_STATE_DIR=root + "/system")
    check_prompt(False)
    vault = Path(root, "state/backmux/vault")
    original = vault.read_bytes()
    saved = subprocess.run([bm, "vault", "update", "mask-test"], input=b"original-value",
                           check=True, capture_output=True)
    assert not saved.stdout and not saved.stderr
    updated = vault.read_bytes()
    assert original != updated
    check_prompt(True, operation="update")
    assert vault.read_bytes() == updated

    # A key pasted as a label must never reach the prompt or a diagnostic.
    mistaken = "sk-or-v1-" + "0" * 64
    for label in [mistaken, "invalid name", "bad\x1b[2J"]:
        result = subprocess.run([bm, "vault", "create", label], input=b"", capture_output=True)
        assert result.returncode != 0
        assert label.encode() not in result.stdout + result.stderr
        assert b"backmux vault create openrouter" in result.stderr
    assert subprocess.check_output([bm, "vault", "list"]) == b"mask-test\t********-value\n"
    check_prompt(False, "openrouter", empty=True)
    assert subprocess.check_output([bm, "vault", "list"]) == b"mask-test\t********-value\n"
    check_prompt(False, "openrouter")
    saved = vault.read_bytes()
    check_prompt(False, "openrouter", empty=True, operation="update")
    assert vault.read_bytes() == saved
