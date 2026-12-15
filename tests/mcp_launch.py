"""Check publication evidence before observation and after the launching host closes."""
import fcntl
import json
import os
from pathlib import Path

from mcp_driver import Client, cli
from mcp_termination import termination
from mcp_removal import removal
from mcp_record_edit import record_edits


def receipt(reply, mode):
    assert reply["status"] == "ok", reply
    data = reply["data"]
    ref = data["execution"]
    assert data["target"] == data["process"] == ref["process"], data
    assert len(ref["store"]) == 16 and len(ref["process"]) == 12 and len(ref["id"]) == 32
    assert data["mode"] == mode and len(data["run_id"]) == 12 and data["pid"] > 0, data
    assert not data["system_store"], data
    return data


def creation(host):
    cwd = Path.home() / "saved directory"
    cwd.mkdir()
    program = ["sh", "-c", 'printf "%s" "$1" > invoked; exit 24', "sh", "Δ", "", "--secret"]
    for tty in (False, True):
        name = f"held-{int(tty)}"
        reply = host.action("process.create", name=name, cwd=str(cwd), tty=tty, command=program)
        data = reply["data"]
        assert data["target"] == data["process"] and data["mode"] is None, data
        assert data["state"] == "created" and data["execution"] is None, data
        observed = host.linked_action("process.create", reply, "process.observe", "process")["data"]
        assert observed["state"] == "created" and observed["execution"] is None, observed
        assert data["store"] == observed["store"] and not data["system_store"], data
        native = json.loads(cli("inspect", name))[0]
        assert native["id"] == data["process"] and native["Config"]["Tty"] == tty, native
        assert native["working"] == str(cwd) and native["argv"] == program, native
        assert not (cwd / "invoked").exists()
        conflict = host.action("process.create", name=name, command=["true"], expect="error")
        assert "target" not in conflict["data"] and "process" not in conflict["data"], conflict
    started = host.linked_action("process.create", reply, "process.start", "process")
    result = started["data"]
    assert result["store"] == data["store"] and result["process"] == data["process"], result
    assert not result["already_running"] and result["records_exit"], result
    assert result["stdout"] == data["process"] + "\n" and result["cli_status"] == 0, result
    assert host.linked_action("process.start", started, "wait", "execution",
                              when={"timeout_ms": 5000})["data"]["exit_code"] == 24
    assert cli("wait", data["process"], "--timeout", "5s") == "24"
    assert (cwd / "invoked").read_text() == "Δ"


def recall(host):
    created = host.action("process.create", command=["sh", "-c", "exit 29"])["data"]
    detached = host.action("process.recall", target=created["process"])
    data = detached["data"]
    assert not data["foreground"] and data["stdout"] == created["process"] + "\n", data
    assert host.linked_action("process.recall", detached, "wait", "execution",
                              when={"timeout_ms": 5000})["data"]["exit_code"] == 29

    cli("run", "--name", "foreground", "--", "sh", "-c", "echo first")
    cli("set", "foreground", "args", "--", "-c", 'echo second; echo warning >&2; exit 5')
    failed = host.action("process.recall", target="foreground", expect="error")
    assert failed["error"]["code"] == "execution_failed", failed
    data = failed["data"]
    assert data["foreground"] and data["cli_status"] == 5 and data["stdout"] == "second\n", failed
    assert "warning" in data["stderr"], failed
    assert host.action("wait", target=data["execution"])["data"]["exit_code"] == 5

    gate = Path.home() / "recall-gate"
    os.mkfifo(gate)
    cli("set", "foreground", "args", "--", "-c", 'read x < "$HOME/recall-gate"; exit 31')
    with gate.open("r+b", buffering=0) as writer:
        try:
            job = host.action("process.recall", target="foreground",
                              background=True, expect="accepted")["data"]["id"]
            admitted = host.action("operation.read", id=job, cursor="1", limit=1, wait_ms=5000)
            assert admitted["data"]["events"] == [{"phase": "launching"}], admitted
            event = host.action("operation.read", id=job, cursor=admitted["cursor"], wait_ms=5000)
            published = event["data"]["events"][0]
            assert published["phase"] == "published" and published["foreground"], event
            live = host.action("process.recall", target="foreground", expect="error")
            assert live["error"]["cli_status"] == 1 and "is running" in live["error"]["message"], live
            host.action("operation.cancel", id=job)
            final = host.follow(job)
            assert final["status"] == "cancelled", final
            assert final["data"]["execution"] == published["execution"], final
        finally:
            writer.write(b"done\n")
        result = host.action("wait", target=published["execution"], when={"timeout_ms": 5000})
        assert result["data"]["exit_code"] == 31, result


def retained(host):
    missing = host.action("process.start", target="missing-process", expect="error")
    assert missing["error"]["code"] == "not_found", missing
    gate = Path.home() / "gate"
    os.mkfifo(gate)
    with gate.open("r+b", buffering=0) as writer:
        initial = host.action("process.launch", name="held", mode="job",
                              argv=["sh", "-c", 'read x < "$HOME/gate"; exit 34'])["data"]
        try:
            current = host.action("process.start", target="held")["data"]
            assert current["execution"] == initial["execution"] and current["already_running"], current
            assert current["stdout"] == "held\n" and current["stderr"] == "", current
            # Hold the native restart claim until the cancellation request arrives.
            claim = Path.home() / ".local/state/backmux" / f".{initial['process']}.reserve"
            with claim.open("xb") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                op = host.action("process.restart", target=initial["process"][:10],
                                 background=True, expect="accepted")
                job = op["data"]["id"]
                event = host.action("operation.read", id=job, cursor="1", wait_ms=5000)
                assert event["data"]["events"] == [{"phase": "launching"}], event
                requested = host.action("operation.cancel", id=job)["data"]
                assert requested["cancel_requested"] and requested["state"] == "running", requested
            restarted = host.follow(job)
            assert restarted["status"] == "ok", restarted
            result = restarted["data"]
            assert result["process"] == initial["process"] and not result["already_running"], result
            assert result["execution"] != current["execution"], result
            assert host.action("process.observe", target="held")["data"]["execution"] == result["execution"]
        finally:
            writer.write(b"release\n")
        assert host.linked_action("process.restart", restarted, "wait", "execution",
                                  when={"timeout_ms": 5000})["data"]["exit_code"] == 34


def modes(host):
    cwd = Path.home() / "work directory"
    cwd.mkdir()
    gate = cwd / "release"
    os.mkfifo(gate)
    script = ('test "$WORD" = "a = b" && test "$1" = "--secret" && test "$2" = "" && '
              'test "$3" = "Δ" && read x < release && exit 39; exit 78')
    for mode, track in (("job", False), ("pipe", False), ("pty", False),
                        ("service", True), ("service", False)):
        with gate.open("r+b", buffering=0) as writer:
            reply = host.action("process.launch", mode=mode, track_exit=track,
                                cwd=str(cwd), env={"WORD": "a = b"},
                                argv=["sh", "-c", script, "sh", "--secret", "", "Δ"])
            data = receipt(reply, mode)
            ref = data["execution"]
            assert data["records_exit"] == (mode != "service" or track)
            assert data["split_output"] == (mode in ("job", "pipe"))
            assert data["console"] == (mode in ("pty", "pipe"))
            assert bool(data["broker_pid"]) == data["console"]
            try:
                obs = host.action("process.observe", target=data["target"])["data"]
                for key in ("execution", "pid", "broker_pid", "start_ns", "records_exit", "auto_remove", "console"):
                    assert data[key] == obs[key], (key, data, obs)
            finally:
                writer.write(b"release\n")
            params = dict(target=ref, when={"timeout_ms": 5000})
            if data["records_exit"]:
                assert host.action("wait", **params)["data"]["exit_code"] == 39
            else:
                error = host.action("wait", expect="error", **params)["error"]
                assert error["code"] == "exit_unavailable", error


def cancel_after_admission(host, create=False):
    # Name reservation waits for the directory lock. Cancel after launch
    # admission and before publication without depending on process speed.
    directory = os.open(Path.home() / ".local/state/backmux", os.O_RDONLY)
    try:
        fcntl.flock(directory, fcntl.LOCK_EX)
        operation, args = (("process.create", dict(command=["true"], name="reserved")) if create else
                           ("process.launch", dict(mode="job", argv=["sh", "-c", "exit 27"], name="admitted")))
        job = host.action(operation, background=True, expect="accepted", **args)["data"]["id"]
        event = host.action("operation.read", id=job, cursor="1", wait_ms=5000)
        assert event["data"]["events"] == [{"phase": "creating" if create else "launching"}], event
        requested = host.action("operation.cancel", id=job)["data"]
        assert requested["cancel_requested"] and requested["state"] == "running", requested
    finally:
        os.close(directory)
    result = host.follow(job)
    if create:
        assert result["status"] == "ok" and result["data"]["execution"] is None, result
        record = host.action("process.observe", target="reserved")["data"]
        assert record["id"] == result["data"]["process"] and record["state"] == "created"
        return
    data = receipt(result, "job")
    assert host.action("wait", target=data["execution"])["data"]["exit_code"] == 27


def rollback():
    failing = Client("--control", env=dict(os.environ, BACKMUX_TEST_FAIL_RECORD_WRITE="1"))
    try:
        result = failing.action("process.launch", mode="job", expect="error",
                                name="rolled-back", argv=["true"])
        assert "execution" not in result["data"] and "target" not in result["data"], result
        missing = failing.action("process.observe", target="rolled-back", expect="error")
        assert missing["error"]["code"] == "not_found", missing
    finally:
        failing.close()


def detached(host):
    op = host.action("process.launch", mode="job", background=True, expect="accepted",
                     argv=["sh", "-c", "exit 41"], rm=True)
    short = receipt(host.follow(op["data"]["id"]), "job")
    assert short["auto_remove"] and short["records_exit"]
    first = receipt(host.action("process.launch", mode="job", argv=[
        "sh", "-c", 'if test -e "$HOME/seen"; then exit 42; fi; : > "$HOME/seen"; exit 19'
    ]), "job")
    target = first["process"]
    assert cli("wait", target, "--timeout", "5s") == "19"
    restarted = host.action("process.restart", target=target)["data"]
    assert restarted["execution"] != first["execution"] and restarted["process"] == target, restarted
    assert cli("wait", target, "--timeout", "5s") == "42"
    cli("recall", target)
    assert cli("wait", target, "--timeout", "5s") == "42"
    return json.dumps([short["execution"], first["execution"], restarted["execution"]])


def verify_saved(saved):
    reader = Client("--broker")
    try:
        short, first, restarted = json.loads(saved)
        for target, code in ((short, 41), (first, 19), (restarted, 42)):
            result = reader.action("wait", target=target, when=dict(timeout_ms=5000))["data"]
            assert result["exit_code"] == code and result["execution"] == target, result
        now = reader.action("wait", target=first["process"])["data"]
        assert now["exit_code"] == 42 and now["execution"] not in (first, restarted)
    finally:
        reader.close()


def rejected(host):
    failed = host.action("process.create", command=["true"], expect="error",
                         cwd=str(Path.home() / "absent"))
    assert failed["error"]["cli_status"] == 125 and failed["error"]["phase"] == "process.create", failed
    assert "process" not in failed["data"]
    failed = host.action("process.launch", mode="job", argv=["true"], expect="error",
                         cwd=str(Path.home() / "absent"))
    assert failed["error"]["code"] == "command_error" and failed["error"]["phase"] == "prepare"

    for args, status in ((dict(argv=["/no/backmux/program"]), 127),
                         (dict(name="wait", argv=["true"]), 1),
                         (dict(cols=60, rows=25, argv=["true"]), 125)):
        reply = host.action("process.launch", mode="job", expect="error", **args)
        assert reply["error"]["cli_status"] == status and "execution" not in reply["data"], reply
    for params in [dict(credentials={"X": "key"}, env={"X": "value"}),
                   dict(credentials={"BACKMUX_ID": "key"})]:
        reply = host.action("process.launch", mode="job", expect="error", argv=["true"], **params)
        assert reply["error"]["code"] == "invalid_credential", reply


client = Client("--control")
try:
    rejected(client)
    termination(client)
    removal(client)
    record_edits(client)
    creation(client)
    recall(client)
    retained(client)
    modes(client)
    cancel_after_admission(client, create=True)
    cancel_after_admission(client)
    rollback()
    saved_refs = detached(client)
finally:
    client.close()
verify_saved(saved_refs)
