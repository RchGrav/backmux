"""Exercise project identity in a disposable Git repository and linked checkout."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

from mcp_driver import Client, binary, cli

# Select the human help reader in the test executable even when launched under a harness.
os.environ["BACKMUX_TEST_HELP_READER"] = "person"


def local(method, **args):
    reply = json.loads(cli("api", method, json.dumps(args)))
    assert reply["status"] == "ok", reply
    return reply["data"]


def git(folder, *args):
    subprocess.run(["git", "-C", folder, *args], check=True, timeout=10)


def search():
    page = local("history.search", query=marker)
    assert not page["warnings"], page
    return page["matches"]


def transcripts():
    meta = dict(type="session_meta", payload=dict(cwd=str(topic), id="linked"))
    event = dict(type="event_msg", payload=dict(type="user_message", message=marker))
    codex = home / ".codex/sessions/linked.jsonl"
    codex.parent.mkdir(parents=True, exist_ok=True)
    codex.write_text(json.dumps(meta) + "\n" + json.dumps(event) + "\n")
    gemini = home / ".gemini/tmp/test/chats/linked.json"
    gemini.parent.mkdir(parents=True, exist_ok=True)
    gemini.write_text(json.dumps(dict(
        sessionId="linked", projectHash=hashlib.sha256(os.fsencode(topic)).hexdigest(),
        messages=[dict(type="user", content=marker)],
    )))


home = Path.home().resolve()
main = home / "main"
topic = home / "topic"
manifest = Path(".backmux/project.toml")
marker = "projectworktreemarker"
main.mkdir()
git(main, "init", "-q")
(main / manifest).parent.mkdir()
(main / manifest).write_text('id = "shared-project"\nname = "My Project"\n')
git(main, "add", str(manifest))
git(main, "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "commit", "-qm", "test")
git(main, "worktree", "add", "-q", "-b", "test", topic)
os.chdir(topic)
info = local("project.current")
assert info["id"] == "shared-project" and info["root"] == str(topic), info
(topic / manifest).unlink()
inherited = local("project.current")
assert inherited["id"] == info["id"] and inherited["manifest"] == str(main / manifest)
(topic / manifest).write_bytes((main / manifest).read_bytes())
transcripts()
project_task = local("task.create", title="Verify worktree scope", select=True)["task"]
client = Client("--broker")
try:
    assert client.action("project.current")["data"] == info
    created = client.action("issue.create", title="Lost edits", priority="high")
    assert client.linked_action("issue.create", created, "issue.show", "project")["data"]["issue"]["state"] == "recorded"
    client.action("issue.update", id=1, action="investigate", note="Edits were omitted.")
    client.action("issue.update", id=1, action="propose", note="Track the input.")
    refusal = client.action("issue.update", id=1, action="approve", revision=1, expect="error")
    assert refusal["error"]["code"] == "review_required", refusal
    client.invalid(action="project.current", arguments={"cwd": str(main)})
    launched = client.action("process.launch", mode="pty", name="sharedhistory",
                             argv=[sys.executable, "-c", f"print('{marker}')"], cols=80, rows=24)
    cli("wait", launched["data"]["target"], "--exit", "--timeout", "15000")
    saved = local("script.run", source='project = project.current()["scope"]\n'
                                      'done = wait(target=inputs["execution"])\n'
                                      '[project, done["execution"]]',
                  inputs={"execution": launched["data"]["execution"]}, pause_before="wait")
finally:
    client.close()

# Launch a broker from outside the checkout with an explicit project cwd.
os.chdir(home)
fixture = Path(__file__).resolve().with_name("fake_acp_agent.py")
wire = home / "agent-input.jsonl"
broker = cli("acp", "--serve", "--cwd", str(topic), "--", sys.executable, str(fixture),
             "--log", str(wire))
client = Client("--control")
try:
    client.action("agent.attach", broker=broker)
    handle = client.action("agent.prompt", broker=broker, text="brokerworktree", expect="accepted")
    assert client.follow(handle["data"]["id"])["status"] == "ok"
    follow = client.action("agent.prompt", broker=broker, text="continued", expect="accepted")
    assert client.follow(follow["data"]["id"])["status"] == "ok"
    one, two = [json.loads(line)["prompt"] for line in wire.read_text().splitlines()]
    assert one[0]["text"] == "brokerworktree" and len(one) == 2, one
    assert "Record every issue you discover" in one[1]["text"] and "backmux help vault" in one[1]["text"]
    assert len(two) == 1 and two[0]["text"] == "continued", two
finally:
    client.close()
    cli("end", broker)

sub = main / "sub"
sub.mkdir()
os.chdir(sub)
other = local("project.current")
assert local("task.current")["task"] == project_task
assert "Lost edits" in cli("issue", "list", "--state", "proposed")
assert "Track the input." in cli("issue", "show", "1")
denied = subprocess.run([binary, "issue", "approve", "1", "1"],
                        env=dict(os.environ, BACKMUX_TEST_HELP_READER="agent"),
                        text=True, capture_output=True, timeout=10)
assert denied.returncode and "Ask the user" in denied.stderr, denied
direct = Client()
try:
    denied = direct.tool("issue", argv=["approve", "1", "1"])
    assert direct.error and "Ask the user" in denied, denied
finally:
    direct.close()
assert "approved" in cli("issue", "approve", "1", "1")
reviewer = Client("--broker")
try:
    reviewer.action("issue.update", id=1, action="start")
    reviewer.action("issue.update", id=1, action="verify", note="Verified two writes.")
    reviewer.action("issue.update", id=1, action="close", note="Included in build 42.")
    events = reviewer.action("issue.show", id=1)["data"]["events"]
    assert events[0]["actor"]["id"] != events[-1]["actor"]["id"]
    assert events[3]["task"] == project_task["id"]
finally:
    reviewer.close()
assert local("issue.list")["issues"] == []
assert "Lost edits" in cli("issue", "search", "two writes")
assert info["scope"] == other["scope"] and other["root"] == str(main), other
# Index conversations only. The recording must survive removal even if
# nobody queried it while the worktree existed.
before = local("history.search", query=marker, source="conversation")
assert {hit["session"] for hit in before["matches"]} == {"gemini:linked", "codex:linked"}, before
git(main, "worktree", "remove", topic)
resumed = local("script.resume", checkpoint=saved["checkpoint"])
assert resumed["value"] == [info["scope"], launched["data"]["execution"]], resumed
local("script.discard", checkpoint=saved["checkpoint"])
events = local("history.search", query="brokerworktree", session=f"backmux:{broker}:1")
assert events["matches"] and events["matches"][0]["process"] == broker, events
assert not local("history.search", query="Record every issue you discover", session=f"backmux:{broker}:1")["matches"]
hits = search()
assert len(hits) == 3 and all(h["cwd"] == str(topic) for h in hits), hits
occ = next(hit["occurrence"] for hit in hits if "occurrence" in hit)
assert marker in str(local("recording.reconstruct", occurrence=occ)["lines"])
for hit in before["matches"]:
    assert marker in str(local("history.read", session=hit["session"])["messages"])

topic.mkdir()
git(topic, "init", "-q")
(topic / manifest).parent.mkdir()
(topic / manifest).write_bytes((main / manifest).read_bytes())
os.chdir(topic)
reused = local("project.current")
assert local("task.current")["task"] is None
assert local("task.list")["tasks"] == []
assert local("issue.list", state="all")["issues"] == []
assert reused["scope"] != info["scope"] and reused["id"] == info["id"], reused
assert not search()
assert not local("history.search", query="brokerworktree")["matches"]
os.chdir(main)
assert search() == hits
assert local("issue.show", id=1)["issue"]["state"] == "closed"
print("linked worktree history checks passed")
