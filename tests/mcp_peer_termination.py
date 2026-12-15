"""Check delivery and recovery for execution-specific requests to registered owners."""
import json
import os
from pathlib import Path
import select

from mcp_driver import Client, cli


def peer_termination(client, env):
    owner = Client("--control", env=env)
    try:
        started = owner.action("process.launch", mode="pty", name="peerstop", argv=[
            "sh", "-c", "trap 'echo STOPPING; read release; exit 23' TERM; echo LISTENING; read line"
        ])
        saved = started["data"]["execution"]
        cli("wait", "peerstop", "--match", "LISTENING", "--timeout", "5s", env=env)
        observed = client.action("process.observe", target="peerstop@box")
        assert observed["data"]["execution"] == saved
        early_cancel(client, saved)
        missing = client.action("process.end", target=saved, machine="no-such-owner", expect="error")
        assert missing["error"]["code"] == "peer_unavailable" and missing["data"]["execution"] == saved
        job = client.linked_action("process.observe", observed, "process.stop", "execution",
                                   background=True, expect="accepted")["data"]
        assert job["execution"] == saved and job["machine"] == "box", job
        cli("wait", "peerstop", "--match", "STOPPING", "--timeout", "5s", env=env)
        cancel = client.action("operation.cancel", id=job["id"])
        assert cancel["data"]["cancel_requested"], cancel
        assert dict(phase="terminating", machine="box", execution=saved) in cancel["data"]["events"]
        cli("send", "peerstop", "release", "--enter", env=env)
        result = client.follow(job["id"])
        assert result["status"] == "ok" and result["data"]["execution"] == saved, result
        done = client.linked_action("process.stop", result, "wait", "execution", when={"timeout_ms":5000})
        assert done["data"]["exit_code"] == 23 and done["data"]["machine"] == "box", done

        second = owner.action("process.start", target="peerstop")["data"]["execution"]
        assert saved != second
        for action in ("process.end", "process.stop", "process.kill"):
            stale = client.linked_action("process.observe", observed, action, "execution", expect="error")
            assert stale["error"]["code"] == "run_changed" and stale["data"]["execution"] == saved, stale
            assert stale["next"]["arguments"] == dict(machine="box", target=saved), stale
            wrong = client.action(action, target=saved, expect="error")
            assert wrong["error"]["code"] == "store_changed" and wrong["data"]["execution"] == saved
        assert owner.action("process.observe", target="peerstop")["data"]["state"] == "running"
        killed = client.action("process.kill", target="peerstop@box")
        assert killed["data"]["execution"] == second and killed["data"]["machine"] == "box", killed
        done = client.linked_action("process.kill", killed, "wait", "execution", when={"timeout_ms":5000})
        assert done["data"]["exit_code"] == 137, done
        inactive = client.action("process.end", machine="box", target=second)
        assert inactive["data"]["already_inactive"], inactive
        lost_receipt(client, saved, second)
    finally:
        owner.close()


def early_cancel(client, reference):
    ready = Path.home() / "stop-ready"
    os.mkfifo(ready)
    fd = os.open(ready, os.O_RDWR | os.O_NONBLOCK)
    script = 'read -r init; echo init > "$1"; exec sleep 30'
    client.action("remote.add", machine="slowstop", command=["sh", "-c", script, "peer", str(ready)])
    try:
        job = client.action("process.end", machine="slowstop", target=reference,
                            background=True, expect="accepted")["data"]
        assert select.select([fd], [], [], 6)[0]
        client.action("operation.cancel", id=job["id"])
        result = client.follow(job["id"])
        assert result["status"] == "cancelled" and result["data"]["execution"] == reference, result
    finally:
        os.close(fd)
        client.action("remote.rm", machine="slowstop")


def lost_receipt(client, wanted, replacement):
    # A missing acknowledgement and a receipt for another launch both leave the outcome unknown.
    init = json.dumps(dict(jsonrpc="2.0", id=1, result={}))
    other = dict(status="ok", data=dict(execution=replacement, store=replacement["store"],
                 process=replacement["process"], already_inactive=False, action="end", cli_status=0))
    wrong = json.dumps(dict(jsonrpc="2.0", id=2, result=dict(structuredContent=other)))
    for response in ("", wrong):
        script = 'read -r init; echo "$1"; read -r ready; read -r call; echo "$2"'
        client.action("remote.add", machine="loststop", command=["sh", "-c", script, "peer", init, response])
        try:
            lost = client.action("process.end", machine="loststop", target=wanted, expect="error")
            assert lost["error"]["code"] == "termination_unknown", lost
            assert lost["data"]["execution"] == wanted and lost["data"]["machine"] == "loststop"
            assert lost["next"] == dict(action="wait", arguments=dict(machine="loststop", target=wanted))
        finally:
            client.action("remote.rm", machine="loststop")
