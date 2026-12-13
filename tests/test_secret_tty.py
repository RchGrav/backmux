"""Exercise the interactive secret prompt with a disposable vault."""
import os
import pty
import select
import subprocess
import sys
import tempfile
import termios

bm = os.path.abspath(sys.argv[1])


def check_prompt(cancel):
    master, slave = pty.openpty()
    before = termios.tcgetattr(slave)
    process = subprocess.Popen([bm, "secret", "set", "mask-test"],
                               stdin=slave, stdout=slave, stderr=slave)

    def expect(data):
        received = b""
        while len(received) < len(data):
            assert select.select([master], [], [], 4)[0], "Prompt feedback timed out"
            received += os.read(master, 4096)
        assert received == data, "Unexpected output from masked prompt"

    try:
        expect(b"Enter value for mask-test: ")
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
        assert termios.tcgetattr(slave) == before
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
    assert subprocess.check_output([bm, "secret", "get", "mask-test"]) == b"paste-test-123"
    saved = subprocess.run([bm, "secret", "set", "mask-test"], input=b"original-value",
                           check=True, capture_output=True)
    assert not saved.stdout and not saved.stderr
    check_prompt(True)
    assert subprocess.check_output([bm, "secret", "get", "mask-test"]) == b"original-value"
