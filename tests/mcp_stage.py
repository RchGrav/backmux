"""Run in the disposable account and store from test_policy_extra.sh."""
import json
from pathlib import Path
import subprocess
import tempfile

from mcp_driver import Client, binary, cli


def refuse(reason, *args):
    p = subprocess.run([binary, *args], capture_output=True, text=True, timeout=15)
    assert p.returncode and reason in p.stderr, (p, reason)


def launch(client, project, script):
    command = ["/bin/sh", "-ec", script + "\nexec python3 -B agent.py"]
    reply = client.action("agent.start", cwd=str(project), stage=True, command=command)
    return reply["data"]["broker"]


def exercise(client, project):
    (project / "agent.py").write_bytes(Path(__file__).with_name("fake_acp_agent.py").read_bytes())
    subprocess.run(["git", "init", "-q", str(project)], check=True)
    original = project / "before"
    original.write_text("original")
    removed = project / "remove"
    removed.write_text("old")
    refuse("local sandbox", "acp", "--serve", "--stage", "--no-sandbox",
           "--cwd", str(project), "--", "/bin/true")
    (project / "src").mkdir()
    refuse("project root", "acp", "--serve", "--stage", "--cwd", str(project / "src"),
           "--", "/bin/true")
    agent = launch(client, project, """
if [ -e nested/file ]; then
    echo restarted >>before
else
    git status --short >/dev/null
    echo private >before
    rm remove
    mkdir nested
    printf 'a\\000b' >nested/file
fi""")
    for attempt in range(2):
        if attempt:
            cli("start", agent)
        reader = Client("--control")
        try:
            assert reader.action("agent.attach", broker=agent)["data"]["session"] == "fake-session-1"
        finally:
            reader.close()
        assert cli("msg", agent, "check staged project")
        refuse("Stop the broker", "sandbox", "review", agent)
        assert original.read_text() == "original" and removed.exists()
        assert not (project / "nested").exists()
        cli("end", agent)
    review = json.loads(cli("sandbox", "review", agent))
    assert [(c["action"], c["path"]) for c in review["changes"]] == [
        ("modify", "before"), ("delete", "remove"), ("create", "nested"),
        ("create", "nested/file")], review
    revision = review["revision"]
    preview = json.loads(cli("sandbox", "review", agent, "before"))
    assert preview["revision"] == revision
    assert preview["changes"][0]["preview"] == {
        "before": "original", "after": "private\nrestarted\n"}
    refuse("changed project path", "sandbox", "review", agent, "../outside")
    refuse("UTF-8", "sandbox", "review", agent, "nested/file")
    original.write_text("external")
    refuse("project changed", "sandbox", "apply", agent, revision)
    assert original.read_text() == "external"
    original.write_text("original")
    refuse("current revision", "sandbox", "apply", agent, "stale")
    assert removed.exists()
    other = launch(client, project, "echo other >before")
    assert client.action("agent.attach", broker=other)["data"]["session"] == "fake-session-1"
    refuse("Another stage", "sandbox", "apply", agent, revision)
    cli("end", other)
    assert json.loads(cli("sandbox", "discard", other))["discarded"]
    assert original.read_text() == "original"
    result = json.loads(cli("sandbox", "apply", agent, revision))
    assert result["cleanup_error"] is None, result
    assert original.read_text() == "private\nrestarted\n"
    assert not removed.exists()
    assert (project / "nested/file").read_bytes() == b"a\x00b"
    refuse("No staged project", "sandbox", "review", agent)


client = Client("--control")
try:
    with tempfile.TemporaryDirectory(dir=Path.home(), prefix="stage,:") as folder:
        exercise(client, Path(folder))
finally:
    client.close()
