"""Retained terminal history, including collisions from older Backmux builds."""

import fcntl
import json
import os
from pathlib import Path
import subprocess
import tempfile


def exercise(home):
    binary = Path(os.getenv("BACKMUX_TEST_BIN", "./backmux-test")).resolve()
    env = dict(HOME=str(home), XDG_STATE_HOME=str(home / ".local/state"),
               XDG_CONFIG_HOME=str(home / ".config"), TERM="xterm-256color",
               PATH=os.environ["PATH"])
    if "BACKMUX_CONSOLE_TRANSPORT" in os.environ:
        env["BACKMUX_CONSOLE_TRANSPORT"] = os.environ["BACKMUX_CONSOLE_TRANSPORT"]

    def run(*args, status=0):
        result = subprocess.run([binary, *args], cwd=home, env=env, text=True,
                                capture_output=True, timeout=15)
        assert result.returncode == status, (args, result)
        return result

    def detail(mid, status=0):
        request = json.dumps(dict(target="mailbox", id=mid))
        return json.loads(run("api", "message.received", request, status=status).stdout)

    run("config", "set", "wizard", "skipped")
    process = run("detach", "--name", "mailbox", "--", "cat").stdout.strip()
    try:
        store = home / ".local/state/backmux"
        history = store / f"{process}.msgs"
        # After ffffff the allocator must skip zero and one, then skip four
        # after the restart. The last row lacks its newline, as after a partial write.
        rows = [
            ("000000", "zero"), ("000001", "one"), ("000004", "four"),
            ("abcdef", "legacy A"), ("abcdef", "legacy B"), ("ffffff", "last"),
        ]
        history.write_text("\n".join(
            f"{mid} 10 0 - {text.encode().hex()}" for mid, text in rows
        ))
        history.chmod(0o600)
        for expected, body in (("000002", "two"), ("000003", "three"), ("000005", "five")):
            if expected == "000005":
                run("restart", "mailbox")
                assert run("inspect", "--format", "{{.Id}}", "mailbox").stdout.strip() == process
            got = run("msg", "mailbox", body).stdout.strip()
            assert got == expected, (got, expected)
            rows.append((got, body))
        listing = run("msg", "mailbox", "--received").stdout.splitlines()
        assert [s.split()[0] for s in listing] == [mid for mid, _ in rows], listing
        for mid, body in rows:
            if mid == "abcdef":
                continue
            result = run("msg", "mailbox", "--received", mid)
            assert result.stdout.splitlines()[-1] == body, result
            assert detail(mid)["data"]["message"]["text"] == body
        result = run("msg", "mailbox", "--received", "abcdef", status=1)
        assert "ambiguous" in result.stderr and not result.stdout, result
        assert detail("abcdef", status=1)["error"]["code"] == "ambiguous"

        # An unavailable history must not produce a successful delivery ID.
        with history.open("a") as locked:
            fcntl.flock(locked, fcntl.LOCK_EX)
            blocked = run("msg", "mailbox", "blocked", status=1)
            assert "cannot record message" in blocked.stderr and not blocked.stdout, blocked
        assert "blocked" not in run("msg", "mailbox", "--received").stdout

        # A replacement history must be indexed even while the broker runs.
        saved = history.with_suffix(".saved")
        history.rename(saved)
        history.write_text("000007 10 0 - 41\n000006 10 0 - 42\n")
        history.chmod(0o600)
        assert run("msg", "mailbox", "new file").stdout.strip() == "000008"
        assert detail("000008")["data"]["message"]["text"] == "new file"
    finally:
        run("kill", "mailbox")
        run("wait", "mailbox", "--exit", "--timeout", "5000")


if __name__ == "__main__":
    if os.geteuid() == 0:
        raise SystemExit("Run test_msg_terminal_delivery_ids through tests/test_backmux.sh as a test user.")
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp))
    print("PASS terminal message IDs, restart, retained collisions and full lookup")
