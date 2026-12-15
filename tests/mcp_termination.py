"""Exercise execution-specific shutdown through an independent API host."""
import json
import subprocess

from mcp_driver import Client, binary, cli


def termination(host):
    started = host.action("process.launch", mode="pty", name="guarded", argv=["cat"])
    first = started["data"]["execution"]
    stopped = host.linked_action("process.launch", started, "process.end", "execution")
    assert stopped["data"]["execution"] == first and not stopped["data"]["already_inactive"], stopped
    assert stopped["data"]["stderr"] == "Stopped guarded.\n", stopped
    ended = host.linked_action("process.end", stopped, "wait", "execution", when={"timeout_ms": 5000})
    assert ended["data"]["exit_code"] == 129, ended
    again = host.action("process.stop", target="guarded")["data"]
    assert again["already_inactive"] and again["stdout"] == "guarded\n", again
    failed = host.action("process.kill", target=first, expect="error")
    assert failed["error"]["code"] == "not_running", failed
    resumed = host.action("process.start", target="guarded")
    current = resumed["data"]["execution"]
    assert current != first and current["process"] == first["process"]
    reader = Client("--control")
    try:
        old = json.loads(json.dumps(first))
        for action in ("process.end", "process.stop", "process.kill"):
            failed = reader.action(action, target=old, expect="error")
            assert failed["error"]["code"] == "run_changed" and failed["data"]["execution"] == first, failed
        # Reproduce restart between host resolution and worker delivery.
        request = dict(action="kill", store=old["store"], process=old["process"],
                       system_store=False, execution_id=old["id"])
        message = dict(store=old["store"], allow_system=False, plan={"Terminate": request})
        worker = subprocess.run(["backmux-launch-worker-v1"], executable=binary, text=True,
                                input=json.dumps(message), capture_output=True, timeout=5)
        assert worker.returncode == 12, worker
        assert json.loads(worker.stdout) == dict(request=request, inactive=False, status=12), worker
        mismatch = dict(current, store="0" * 16)
        denied = reader.action("process.kill", target=mismatch, expect="error")
        assert denied["error"]["code"] == "store_changed", denied
        observed = reader.action("process.observe", target="guarded")["data"]
        assert observed["state"] == "running" and observed["execution"] == current, observed
        killed = reader.linked_action("process.start", resumed, "process.kill", "execution")
        done = reader.linked_action("process.kill", killed, "wait", "execution", when={"timeout_ms": 5000})
        assert done["data"]["execution"] == current and done["data"]["exit_code"] == 137, done
    finally:
        reader.close()

    disposable = host.action("process.launch", mode="pty", name="disposable", argv=["cat"], rm=True)
    ended = host.linked_action("process.launch", disposable, "process.end", "execution")
    missing = host.action("process.observe", target="disposable", expect="error")
    assert missing["error"]["code"] == "not_found", missing
    gone = host.action("process.end", target=disposable["data"]["execution"], expect="error")
    assert gone["error"]["code"] == "not_found" and gone["data"]["execution"] == disposable["data"]["execution"]
    exit_result = host.linked_action("process.end", ended, "wait", "execution", when={"timeout_ms": 5000})
    assert exit_result["data"]["historical"] and exit_result["data"]["exit_code"] == 129, exit_result

    # Hold the process in its TERM handler until the request has been cancelled.
    held = host.action("process.launch", mode="pty", name="held-stop", argv=[
        "sh", "-c", "trap 'echo STOPPING; read release; exit 23' TERM; echo LISTENING; read line"
    ])
    cli("wait", "held-stop", "--match", "LISTENING", "--timeout", "5000")
    job = host.linked_action("process.launch", held, "process.stop", "execution",
                             background=True, expect="accepted")["data"]["id"]
    cli("wait", "held-stop", "--match", "STOPPING", "--timeout", "5000")
    host.action("operation.cancel", id=job)
    cli("send", "held-stop", "release", "--enter")
    result = host.follow(job)
    assert result["status"] == "ok" and result["data"]["execution"] == held["data"]["execution"], result
    done = host.linked_action("process.stop", result, "wait", "execution", when={"timeout_ms": 5000})
    assert done["data"]["exit_code"] == 23, done
