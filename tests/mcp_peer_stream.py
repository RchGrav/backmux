"""Drive real owner operations through one transport per reader."""
import os
from pathlib import Path
import signal

from mcp_driver import Client, cli


def read_until(client, job, cursor="1", marker=None):
    streams = {"stdout": "", "stderr": ""}
    identity = None
    while True:
        page = client.action("operation.read", id=job, cursor=cursor, wait_ms=5000)
        assert cursor != page["cursor"], page
        cursor = page["cursor"]
        for event in page["data"]["events"]:
            if event.get("phase") == "following":
                identity = event
                assert "id" not in event, event
            if "stream" in event:
                streams[event["stream"]] += event["text"]
        if marker and marker in streams["stdout"]:
            return streams, cursor, identity
        if page["data"]["state"] != "running" and not page["data"]["has_more"]:
            assert marker is None, page
            return streams, cursor, page["data"]["result"]


def follow(client, **args):
    job = client.action("logs.read", follow=True, expect="accepted", **args)["data"]
    assert job["machine"] == args.get("machine", "box"), job
    streams, cursor, identity = read_until(client, job["id"], marker="FIRST")
    assert streams == dict(stdout="FIRST\n", stderr=""), streams
    assert identity["machine"] == job["machine"], identity
    return job["id"], cursor, identity


def live_reads(client, env):
    legacy_owner(client)
    gate = Path(env["HOME"]) / "gate"
    os.mkfifo(gate)
    script = 'echo FIRST; printf split-; read -r line < "$1"; echo "$line"; echo detail >&2; exit 19'
    cli("vault", "create", "split-test", input="split-token")
    owner = Client("--control", env=env)
    try:
        launch = owner.action("process.launch", mode="job", name="runningjob",
                              argv=["sh", "-c", script, "sh", str(gate)])
        target = launch["data"]["target"]
    finally:
        owner.close()
    try:
        observing = client.action("process.observe", machine="box", target=target)["data"]
        expected = observing["execution"]
        tree = client.action("process.top", target="runningjob@box")
        assert tree["data"]["execution"] == expected and tree["data"]["machine"] == "box", tree
        assert client.linked_action("process.top", tree, "process.observe", "process")["data"] == observing
        sample = client.action("process.stats", machine="box", target=target,
                               background=True, expect="accepted")["data"]
        stats = client.follow(sample["id"])["data"]
        assert stats["execution"] == expected and stats["machine"] == "box", stats
        job, cursor, identity = follow(client, machine="box", target=expected)
        assert identity["execution"] == expected, identity
        client.action("operation.cancel", id=job)
        _, _, cancelled = read_until(client, job, cursor)
        assert cancelled["status"] == "cancelled" and cancelled["data"]["execution"] == expected, cancelled

        # Kill only the disposable transport started for this reader.
        command = ["env", *[f"{k}={env[k]}" for k in ("HOME", "BACKMUX_ACTOR_HOME", "PATH")],
                   "sh", "-c", 'echo "$$" > "$HOME/reader-pid"; exec sh -c "$1"', "read"]
        client.action("remote.add", machine="cut", command=command)
        job, cursor, _ = follow(client, machine="cut", target=target)
        pid = int((gate.parent / "reader-pid").read_text())
        assert os.getpgid(pid) == pid
        os.kill(pid, signal.SIGKILL)
        streams, _, lost = read_until(client, job, cursor)
        assert lost["error"]["code"] == "peer_unavailable", lost
        assert lost["data"]["execution"] == expected and not any(streams.values()), lost
        client.action("remote.rm", machine="cut")

        job, cursor, identity = follow(client, target="runningjob@box")
        assert identity["execution"] == expected, identity
        short = client.action("wait", machine="box", target=expected, when={"timeout_ms": 20},
                              background=True, expect="accepted")
        timeout = client.follow(short["data"]["id"])
        assert timeout["status"] == "timeout" and timeout["error"]["code"] == "timeout", timeout
        assert timeout["data"]["execution"] == expected and timeout["data"]["machine"] == "box", timeout
        assert timeout["data"]["target"] == f"{target}@box", timeout
        wait = client.action("wait", machine="box", target=expected, background=True, expect="accepted")
        wait_id = wait["data"]["id"]
        page = client.action("operation.read", id=wait_id, cursor="1", wait_ms=5000)
        assert page["data"]["events"][0]["phase"] == "waiting", page
        cli("rename", target, "renamedjob", env=env)
        gate.write_text("token\n")
        streams, _, done = read_until(client, job, cursor)
        assert streams == dict(stdout="[secret:split-test]\n", stderr="detail\n"), streams
        assert done["status"] == "ok" and done["data"]["execution"] == expected, done
        assert done["data"]["machine"] == "box" and done["data"]["stdout"] == "", done
        assert done["data"]["stdout_bytes"] == len("FIRST\n" + streams["stdout"]), done
        assert done["data"]["stderr_bytes"] == len(streams["stderr"]), done
        waited = client.follow(wait_id)
        assert waited["data"]["execution"] == expected and waited["data"]["exit_code"] == 19, waited
    finally:
        cli("vault", "delete", "split-test")


def legacy_owner(client):
    # Earlier owners returned an operation ID without a bound log identity.
    script = """read -r init
echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read -r ready
read -r call
echo '{"jsonrpc":"2.0","id":2,"result":{"structuredContent":{"status":"accepted","cursor":"1","data":{"id":"O1","state":"running"}}}}'
"""
    client.action("remote.add", machine="older", command=["sh", "-c", "; ".join(script.splitlines())])
    try:
        job = client.action("logs.read", target="samejob@older", follow=True, expect="accepted")
        result = client.follow(job["data"]["id"])
        assert result["error"]["code"] == "unsupported", result
    finally:
        client.action("remote.rm", machine="older")
