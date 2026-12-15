"""Exercise Record Manager publication, copied recipes and inherited homes."""
from pathlib import Path

from mcp_driver import Client, cli
from mcp_record_edit import cancel_after_selection


def launch(host):
    home = Path.home()
    store = home / ".local/state/backmux"
    source_home = home / "source home"
    pinned = home / "pinned"
    source_home.mkdir()
    pinned.mkdir()
    source = cli("detach", "--name", "source", "-e", f"HOME={source_home}", "--", "cat")
    running = host.action("record.launch", target=source, expect="error")
    assert running["error"]["code"] == "running" and running["error"]["cli_status"] == 6, running
    recipe = host.action("process.launch", name="original", mode="job",
                         argv=["sh", "-c", 'echo "$PWD|$HOME"; exit 17'])["data"]
    target = recipe["process"]
    host.action("wait", target=recipe["execution"], when={"timeout_ms": 5000})
    cli("manager", "unset", target, "home")
    cli("set", target, f"working={pinned}")
    cli("set", target, "multi=on")
    cli("save", target)

    def check(action, reply, copied):
        data = reply["data"]
        process = data["process"]
        ref = data["execution"]
        assert data["recipe"] == target and data["copied"] == copied == (target != process), data
        assert data["target"] == process == ref["process"] and data["store"] == ref["store"], data
        assert ref != recipe["execution"] and data["records_exit"] and not data["foreground"], data
        assert data["stdout"] == process + "\n" and data["cli_status"] == 0, data
        result = host.linked_action(action, reply, "wait", "execution", when={"timeout_ms": 5000})
        assert result["data"]["exit_code"] == 17, result
        assert host.linked_action(action, reply, "record.show", "record")["data"]["saved"]
        observed = host.linked_action(action, reply, "process.observe", "process")["data"]
        assert observed["execution"] == ref, observed
        assert cli("logs", process).splitlines()[-1] == f"{pinned.resolve()}|{source_home}"
        return ref

    copied = host.action("record.launch", target="original", source="source")
    first = check("record.launch", copied, True)
    assert host.action("record.show", target=first["process"])["data"]["name"] == "original-2"
    assert host.action("process.observe", target=target)["data"]["execution"] == recipe["execution"]
    rerun = cancel_after_selection(host, store, target, "record.relaunch", "launching", source=source)
    second = check("record.relaunch", rerun, False)
    assert second != first
    for missing_source in ("missing-source", "ffffffffffff"):
        missing = host.action("record.launch", target=target, source=missing_source, expect="error")
        assert missing["error"]["code"] == "not_found", missing
    duplicate = host.action("process.create", name=target[:6], command=["true"])["data"]
    ambiguous = host.action("record.launch", target=target[:6], expect="error")
    assert ambiguous["error"]["code"] == "ambiguous", ambiguous
    host.action("process.remove", target=duplicate["process"])
    cli("end", source)
    return second


def directories(host):
    initial = Path.home() / "initial"
    initial.mkdir()
    target = cli("server", "-w", "--name", "directory", "--", "pwd", cwd=initial)
    cli("wait", target, "--timeout", "5000")
    for name, expected in [("record.launch", Path.cwd()), ("record.relaunch", initial)]:
        job = host.action(name, target=target, background=True, expect="accepted")["data"]["id"]
        reply = host.follow(job)
        assert reply["status"] == "ok" and not reply["data"]["copied"], reply
        events = host.action("operation.read", id=job, cursor="1")["data"]["events"]
        assert events[0] == {"phase": "launching"}, events
        assert events[1]["phase"] == "published" and events[1]["execution"] == reply["data"]["execution"], events
        host.linked_action(name, reply, "wait", "execution", when={"timeout_ms": 5000})
        assert cli("logs", target).splitlines()[-1] == str(expected.resolve()), (name, cli("logs", target))


def shell_copy(host):
    recipe = cli("detach", "--name", "shell-recipe", "--", "sh", "-c", "echo SHELL-$((40+2))")
    cli("wait", recipe, "--exit", "--timeout", "5000")
    cli("set", recipe, "shell=/bin/sh")
    cli("set", recipe, "multi=on")
    for action in ("record.relaunch", "record.launch"):
        started = host.action(action, target=recipe)["data"]
        process = started["process"]
        cli("wait", process, "--match", "SHELL-42", "--timeout", "5000")
        record = host.action("process.inspect", target=process)["data"]["record"]
        assert record.get("shell") == "/bin/sh", (action, record.get("shell"))
        assert record["argv"][1:] == ["-c", "echo SHELL-$((40+2))"], record["argv"]
        assert started["copied"] == (action == "record.launch")
        assert host.action("process.observe", target=process)["data"]["state"] == "running"
        cli("end", process)
        cli("wait", process, "--exit", "--timeout", "5000")


def pane_launch(host):
    from mcp_driver import binary

    cli("detach", "--name", "outer", "--size", "120", "38", "--", binary, "shell",
        "--name", "left", "--", "sh", "-c", "echo LEFT_READY; exec cat")
    cli("wait", "outer", "--match", "LEFT_READY", "--timeout", "5000")
    terminal = host.action("pane.list")["data"]["terminal"]
    target = cli("detach", "--name", "pane-recipe", "--", "true")
    cli("wait", target, "--exit", "--timeout", "5000")
    cli("set", target, "program=cat")
    original = host.action("pane.open", terminal=terminal, target=target)["data"]
    assert original["opened"] and original["launched"] and original["process"] == target, original
    cli("set", target, "multi=on")
    copy = host.action("pane.open", terminal=terminal, target=target)["data"]
    assert copy["opened"] and copy["launched"] and copy["process"] != target, copy
    assert copy["pane_process"] == copy["process"] == copy["execution"]["process"], copy
    assert host.action("process.observe", target=target)["data"]["execution"] == original["execution"]
    cli("send", copy["process"], "--text", "COPY_CONNECTED", "--enter")
    cli("wait", "outer", "--match", "COPY_CONNECTED", "--timeout", "5000")
    cli("end", copy["process"])
    cli("end", target)
    cli("end", "left")


def remote_copy(host):
    cli("remote", "add", "here", "--", "sh", "-c")
    source = cli("detach", "--name", "remote-original", "--host", "here", "--",
                 "sh", "-c", "echo READY; exec cat")
    cli("wait", source, "--match", "READY", "--timeout", "5000")
    cli("set", source, "multi=on")
    copy = host.action("record.launch", target=source)["data"]
    assert copy["copied"], copy
    cli("wait", copy["process"], "--match", "READY", "--timeout", "5000")
    assert host.action("process.inspect", target=copy["process"])["data"]["record"]["host"] == "here"
    cli("end", copy["process"])
    cli("end", source)


client = Client("--control")
try:
    ref = launch(client)
finally:
    client.close()
client = Client("--control")
try:
    assert client.action("wait", target=ref, when={"timeout_ms": 5000})["data"]["exit_code"] == 17
    directories(client)
    shell_copy(client)
    remote_copy(client)
    pane_launch(client)
finally:
    client.close()
