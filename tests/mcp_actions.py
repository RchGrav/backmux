"""Exercise the action catalog in a temporary Backmux store."""
import json
import os
from pathlib import Path
import sys

from mcp_collaboration import collaboration
from mcp_credentials import credentials
from mcp_driver import Client, binary, cli
from mcp_peer_reads import peer_reads
from vault_agent import run as managed_tests
from mcp_workspace import cancel_pending_move, open_panes, short_program


FIFO_REQUESTED = os.getenv("BACKMUX_CONSOLE_TRANSPORT") == "fifo"
SOCKETS_DENIED = bool(os.getenv("BACKMUX_TEST_SOCKETS_DENIED"))
CAN_BROKER = not (FIFO_REQUESTED or SOCKETS_DENIED)


def discovery():
    broker = Client("--broker")
    assert "step" in broker.tool("backmux_catalog", group="tui")
    assert "models" in broker.tool("backmux_catalog", group="cli")
    assert "provider" in broker.tool("backmux_catalog", group="cli")
    assert "api" in broker.tool("backmux_catalog", group="cli")
    assert broker.action("access.self")["data"]["control"] is True
    assert "sandbox_admin" not in broker.action("access.self")["data"]
    broker.invalid(args=["list", 4])
    assert "sandbox" not in broker.tool("backmux_catalog", group="cli")
    broker.close()
    modern = Client("--control")
    init = modern.request("initialize", protocolVersion="2025-06-18")
    assert init["result"]["protocolVersion"] == "2025-06-18"
    result = modern.request("tools/call", name="backmux_call",
                            arguments=dict(target="backmux", action="access.self"))["result"]
    assert result["structuredContent"]["data"]["control"]
    modern.close()
    tools = client.request("tools/list")["result"]["tools"]
    assert len(tools) == 6 and any(tool["name"] == "screenshot" for tool in tools)
    client.invalid(action="process.list", machine="local")
    client.invalid(args=["list"], action="process.list")
    client.invalid(action="step", arguments=dict(target="x", events=[]))
    error = client.invalid(action="step", arguments=dict(target="x", events=[{"mouse": "click,18,6"}]))
    assert "events[0].mouse" in error and "col and row" in error and "click,18,6" not in error
    client.invalid(action="send", arguments=dict(target="x", events=[{"text": "x", "extra": 1}]))
    client.invalid(action="resize", arguments=dict(target="x", cols=20, rows=0))
    client.invalid(action="wait", arguments={"target": "x", "when": {"match": "x", "regex": "x"}})
    client.invalid(action="view.divider", arguments=dict(divider="D1", even=False))
    client.invalid(action="pane.open", arguments={})
    client.invalid(args=["secret", "get", "demo"])
    client.invalid(args=["vault", "get", "demo"])
    spec = json.loads(client.tool("backmux_describe", target="backmux", action="step"))
    assert spec["inputSchema"]["required"] == ["target", "events"] and "verb" not in spec
    for name in client.tool("backmux_catalog", group="cli").splitlines():
        spec = json.loads(client.tool("backmux_describe", target="backmux", action=name))
        assert spec["name"] == name
        assert spec["usage"].strip() == cli("help", "--full", name.removeprefix("cli.")), name
    client.invalid(action="help")


def pending_reads(op):
    # A read deadline returns the current cursor. Cancelling the JSON-RPC
    # request releases its slot without cancelling the operation.
    current = action("operation.read", id=op, cursor="1", wait_ms=10)
    assert current["cursor"] == "1" and current["data"]["state"] == "running", current
    requests = []
    for index in range(16):
        client.seq += 1
        request_id = client.seq if index % 2 else f"reader-{index}"
        requests.append(request_id)
        req = dict(jsonrpc="2.0", id=request_id, method="tools/call",
                   params=dict(name="backmux_call", arguments=dict(
                       target="backmux", action="operation.read", background=False,
                       arguments=dict(id=op, cursor="1", wait_ms=15000))))
        client.proc.stdin.write(json.dumps(req) + "\n")

    def cancel(request_id, reason):
        msg = dict(jsonrpc="2.0", method="notifications/cancelled",
                   params=dict(requestId=request_id, reason=reason))
        client.proc.stdin.write(json.dumps(msg) + "\n")

    cancel(requests[0], {})  # An invalid reason must not remove a pending read.
    cancel("not-a-request", "unknown")
    overflow = client.request("tools/call", name="backmux_call",
                              arguments=dict(target="backmux", action="operation.read",
                                             arguments=dict(id=op, cursor="1", wait_ms=15000)))
    assert overflow["error"]["code"] == -32000, overflow
    for request_id in requests:
        cancel(request_id, "Finished reading.")
    client.request("ping")
    assert action("operation.read", id=op)["data"]["state"] == "running"


def screens():
    target = action("process.launch", mode="pty", argv=["cat"], name="editor", cols=60, rows=16,
                    cwd=os.environ["HOME"])["data"]["target"]
    assert len(target) == 12
    record = action("process.create", name="held", command=["cat"])["data"]["target"]
    assert action("record.show", target=record)["data"]["id"] == record
    action("process.remove", target=record)
    assert action("process.info", target=target)["data"]["working"] == os.environ["HOME"]
    r = action("step", target="editor", events=[{"text": "A B"}, {"key": "Enter"}],
               when={"match": "A B", "timeout_ms": 3000}, observe={"format": "json"})["data"]
    assert r["delivery"] == "sent" and r["condition"] == "match"
    assert r["after_seq"] > r["before_seq"] and r["target"] == target
    for fmt in ("text", "ruler"):
        marker = "frame-" + fmt
        snapshot = action("step", target=target, events=[{"text": marker}, {"key": "Enter"}],
                          when={"match": marker, "timeout_ms": 3000}, observe={"format": fmt})["data"]
        assert snapshot["format"] == fmt and snapshot["process"] == target
        assert marker in snapshot["text"] and "lines" not in snapshot
        assert ("0|" in snapshot["text"]) == (fmt == "ruler")
        assert marker in action("screenshot", target=target, format=fmt)["data"]["text"]
    r = action("step", target=target, events=[{"paste": "once"}], expect="timeout",
               when={"match": "absent", "timeout_ms": 100}, observe={"format": "png"})
    assert r["data"]["delivery"] == "sent" and r["error"]["cli_status"] == 7
    client.image()
    direct = Client()
    direct_tools = direct.request("tools/list")["result"]["tools"]
    assert not any(t["name"] in ("network", "sandbox", "secret", "vault") for t in direct_tools)
    direct_run = direct.request("tools/call", name="run", arguments=dict(argv=["--", "true"]))
    assert not direct_run["result"]["isError"], direct_run
    direct.tool("screenshot", argv=[target, "--image", "-"])
    direct.image()
    direct.close()
    r = action("step", target=target, events=[{"mouse": "click", "row": 0, "col": 0}], expect="error")
    assert r["error"]["cli_status"] == 9 and r["data"]["delivery"] == "undelivered"
    action("resize", target=target, cols=64, rows=18)
    assert action("screenshot", target=target)["data"]["cols"] == 64
    accepted = action("wait", target=target, background=True, expect="accepted")
    assert accepted["cursor"] == "1", accepted
    op = accepted["data"]["id"]
    pending_reads(op)
    # A pending long read must leave the connection available for cancellation.
    ids = []
    for method, opts in [("operation.read", dict(cursor="1", wait_ms=15000)),
                         ("operation.cancel", {})]:
        client.seq += 1
        ids.append(client.seq)
        req = dict(jsonrpc="2.0", id=client.seq, method="tools/call",
                   params=dict(name="backmux_call", arguments=dict(
                       target="backmux", action=method, arguments=dict(id=op, **opts))))
        client.proc.stdin.write(json.dumps(req) + "\n")
    client.proc.stdin.flush()
    replies = {m["id"]: m["result"] for m in
               (json.loads(client.proc.stdout.readline()) for _ in ids)}
    read = json.loads(replies[ids[0]]["content"][0]["text"])
    cancelled = json.loads(replies[ids[1]]["content"][0]["text"])
    assert cancelled["data"]["cancel_requested"], cancelled
    assert read["data"]["state"] == "cancelled" and read["data"]["cancel_requested"], read
    assert client.follow(op)["status"] == "cancelled"
    assert action("process.info", target=target)["data"]["state"] == "running"
    accepted = action("logs.read", target=target, follow=True, expect="accepted")
    stream = accepted["data"]["id"]
    update = action(accepted["next"]["action"], **accepted["next"]["arguments"])
    assert update["next"]["arguments"]["cursor"] == update["cursor"]
    assert "A B" in update["data"]["events"][0]["text"], update
    action("operation.cancel", id=stream)
    assert client.follow(stream)["status"] == "cancelled"
    page = action("logs.search", target=target, query="A B", limit=1)
    line = page["data"]["lines"][0]["id"]
    filtered = action("logs.search", target=target, exclude=[line])
    assert line not in [row["id"] for row in filtered["data"]["lines"]]
    action("process.end", target=target)
    job = action("process.launch", mode="job", argv=["sh", "-c", "exit 17"])["data"]["target"]
    assert action("wait", target=job)["data"]["exit_code"] == 17
    for store, flag in [(None, []), ("user", ["-u"]), ("system", ["-s"]), ("both", ["-a"])]:
        options = {"store": store} if store else {}
        listed = action("process.list", all=True, **options)["data"]["records"]
        assert listed == json.loads(cli("list", "--json", "all", *flag)), store
        if not store:
            assert any(t["id"] == target for t in listed)
        if store in ("both", "system"):
            public = next(t for t in listed if t["id"] == "abc12345cafe")
            assert all(public[key] is None for key in ("user", "argv", "command", "shell", "saved", "pid"))
    named = action("process.list", name="editor")["data"]["records"]
    assert named == json.loads(cli("list", "--json", "editor"))
    assert [row["id"] for row in named] == [target]
    assert action("process.list", name="all")["data"]["records"] == []
    assert not any(row["id"] == target for row in action("process.list")["data"]["records"])
    assert action("record.show", target=target)["data"]["id"] == target
    runs = action("record.runs", target=target)["data"]["runs"]
    assert runs[0]["recording"] == dict(run=1, process=target, start_ns=str(runs[0]["start_ns"]))
    elapsed = int(runs[0]["duration_ns"]) // 1_000_000
    error = action("recording.screenshot", target=target, run=1, at_ms=elapsed + 1, expect="error")
    assert error["error"]["code"] == "invalid_operand" and error["error"]["message"]
    action("recording.screenshot", target=target, run=1, at_ms=0, format="png")
    client.image()


def retained_logs():
    # The first match is beyond the capture limit of a command response.
    program = ("import sys; sys.stdout.write(('x'*1023+'\\n')*8193 + 'trace A\\ntrace B\\n'); "
               "sys.stderr.write('last line\\n')")
    cli("server", "-w", "--name", "longlog", "--", sys.executable, "-c", program)
    target = action("process.info", target="longlog")["data"]["id"]
    assert action("wait", target=target)["data"]["exit_code"] == 0
    large = action("logs.read", target=target, expect="error")
    assert large["error"]["code"] == "output_limit" and large["data"]["process"] == target
    page = action("logs.search", target=target, query="trace", limit=1)
    start = 8193 * 1024
    assert page["data"]["lines"] == [dict(id=f"line-{start}", text="trace A\n")], page
    assert not page["data"]["eof"] and int(page["cursor"]) == start + 8, page
    end = action("logs.search", target="longlog", cursor=page["cursor"], limit=2)
    assert end["data"]["lines"] == [dict(id=f"line-{start+8}", text="trace B\n"),
                                    dict(id=f"line-{start+16}", text="last line\n")], end
    assert end["data"]["eof"] and int(end["cursor"]) == start + 26, end
    wrong = action("logs.search", target=target, cursor=str(start+1), expect="error")
    assert wrong["error"]["code"] == "invalid_operand", wrong


def investigations():
    program = Path(__file__).resolve().with_name("adjacent_regions.py")
    target = action("process.launch", mode="pty", name="regions", argv=[sys.executable, str(program)],
                    cols=60, rows=16)["data"]["target"]
    cli("wait", target, "--match", "DONE", "--timeout", "5000")
    action("step", target=target, events=[{"key": "Enter"}],
           when={"exit": True, "timeout_ms": 5000}, observe={"format": "png"})
    client.image()
    handle = action("recording.search.open", target=target, region={"row": 5, "col": 4},
                    query="L35")["data"]["id"]

    def read(**edit):
        if edit:
            action("recording.search.edit", id=handle, **edit)
        r = action("recording.search.read", id=handle, until="complete", wait_ms=5000)
        assert r["data"]["done"] and not r.get("next"), r
        return r["data"]

    page = read()
    assert page["matches"] == 1 and page["bounds"] == dict(top=0, left=0, bottom=15, right=59)
    row = page["rows"][page["selected"]]
    assert row["kind"] == "screen" and row["text"].split() == ["L35", "R35"]
    excluded = read(command="exclude", occurrence=row["occurrence"])
    assert excluded["matches"] == 0 and excluded["examples"] == [row["occurrence"]]
    saved_search = action("recording.search.save", id=handle)
    assert read(command="undo")["rows"] == [row]
    assert read(region={"row": 5, "col": 34})["rows"] == [row]
    assert read(region={"row": 12, "col": 53})["bounds"] == page["bounds"]
    all_rows = read(region="all", query="L3")
    assert all_rows["matches"] == 10
    selected = read(command="select", occurrence=all_rows["rows"][7]["occurrence"])
    assert selected["rows"][selected["selected"]]["text"].split() == ["L37", "R37"]
    assert read(command="line", line=99999)["edit_error"]["code"] == "not_visible"
    action("recording.search.close", id=handle)
    assert action("recording.search.read", id=handle, expect="error")["error"]["code"] == "search_closed"

    reader = Client("--control")
    try:
        restored = reader.linked_action("recording.search.save", saved_search,
                                        "recording.search.restore", "recording")["data"]["id"]
        assert restored != handle
        reader.action("recording.search.close", id=handle, expect="error")
        saved = reader.action("recording.search.read", id=restored, until="complete", wait_ms=5000)["data"]
        assert saved["examples"] == [row["occurrence"]] and saved["matches"] == 0
        assert saved["bounds"] == page["bounds"]
        reader.action("recording.search.close", id=restored)
        frame = reader.linked_action("recording.search.read", {"data": page},
                                     "recording.reconstruct", "recording",
                                     index=page["selected"], cols=120, rows=45)["data"]
        assert frame["cols"] == 60 and frame["rows"] == 16
        assert [line.split() for line in frame["lines"][1:11]] == [[f"L{i}", f"R{i}"] for i in range(30, 40)]
    finally:
        reader.close()


def workspace():
    assert not action("terminal.list")["data"]["terminals"]
    cli("detach", "--name", "outer", "--size", "120", "38", "--", binary, "shell",
        "--name", "left", "--", "sh", "-c", "echo WORKSPACE_READY; exec cat")
    cli("wait", "outer", "--match", "WORKSPACE_READY", "--timeout", "5000")
    t = action("terminal.list")["data"]["terminals"][0]["terminal"]
    assert len(action("zone.list", terminal=t)["data"]["zones"]) == 9
    open_panes(client, t)
    assert len(action("pane.list", zone=1)["data"]["panes"]) == 2
    left_id = action("process.info", target="left")["data"]["id"]
    cli("rename", "left", "renamed")
    r = action("pane.swap", target="renamed", other="right")["data"]
    assert len(r["homes"]) == 2
    assert action("process.info", target="renamed")["data"]["id"] == left_id
    cli("rename", "renamed", "left")
    cli("swap", "left", "right")
    cli("swap", "right", "left")
    action("pane.move", target="left", to=dict(zone=1, window=1, quad="B"))
    action("pane.zoom", target="right", on=True)
    view = action("view.set", width=3, height=3)["data"]["view"]
    assert view["width"] == 3 and not view["zoom"]
    divider = view["dividers"][0]["divider"]
    view = action("view.divider", divider=divider, cell=40)["data"]["view"]
    assert view["dividers"][0]["cell"] == 40
    action("window.axis", window=1, zone=1, axis="H")
    action("layout.save", name="sample")
    assert len(action("layout.show", name="sample")["data"]["panes"]) == 2
    action("window.swap", **{"from": dict(zone=1, window=1), "to": dict(zone=1, window=2)})
    assert len(action("layout.load", name="sample")["data"]["homes"]) == 2
    action("layout.rm", name="sample")
    missing = action("layout.show", name="sample", expect="error")
    assert missing["error"]["code"] == "not_found" and missing["next"]["action"] == "layout.list", missing
    assert action(missing["next"]["action"])["data"]["layouts"] == []
    saved = Path.home() / ".config/backmux/layouts"
    (saved / "linked").write_text(
        "# Backmux layout 7\nview 0 0 2 2\npane 1A editor\n"
        "from 1A other editor abcdef123456\nrecord abcdef123456 private-launch-data\n"
        "pane 1B shell")
    linked = action("layout.show", name="linked")["data"]
    assert linked["panes"] == [
        dict(home="1A", name="editor", machine="other", id="abcdef123456"),
        dict(home="1B", name="shell", id=None),
    ], linked
    assert linked["settings"] == ["view 0 0 2 2"]
    assert "private-launch-data" not in json.dumps(linked)
    (saved / "old").write_text("# Backmux layout 4\n")
    assert action("layout.show", name="old", expect="error")["error"]["code"] == "invalid_layout"
    (saved / "alias").symlink_to("linked")
    assert action("layout.show", name="alias", expect="error")["error"]["code"] == "access_denied"
    cli("layout", "default", "linked", "4")
    listing = action("layout.list")["data"]
    assert listing["stdout"].strip() == cli("layout", "list")
    assert listing["cli_status"] == 0 and listing["stderr"] == ""
    rows = {row["name"]: row for row in listing["layouts"]}
    assert set(rows) == {"linked", "old"}, rows
    assert client.linked_action("layout.list", {"data": listing}, "layout.show", "layout",
                                index=listing["layouts"].index(rows["linked"]))["data"] == linked
    assert rows["linked"]["panes"] == 1 and rows["linked"]["processes"] == len(linked["panes"])
    assert rows["linked"]["format_supported"] and rows["linked"]["startup_zone"] == 4
    assert rows["linked"]["saved_utc"] and "private-launch-data" not in json.dumps(listing)
    assert not rows["old"]["format_supported"] and rows["old"]["startup_zone"] is None
    cli("layout", "default", "linked", "off")
    # A file in place of the directory must not look like an empty layout list.
    backup = saved.with_name("stored-layouts")
    saved.rename(backup)
    try:
        saved.touch(exist_ok=False)
        error = action("layout.list", expect="error")["error"]
        assert error["code"] == "read_failed" and error["phase"] == "layout.list", error
    finally:
        saved.unlink(missing_ok=True)
        backup.rename(saved)
    assert action("zone.show", zone=2)["data"]["zone"] == 2
    action("zone.show", zone=1)
    action("pane.detach", target="right", expect="accepted")
    assert action("process.info", target="right")["data"]["state"] == "running"
    short_program(client, t)
    cli("detach", "--name", "outer2", "--size", "120", "38", "--", binary, "shell",
        "--name", "another", "--", "sh", "-c", "echo SECOND_READY; exec cat")
    cli("wait", "outer2", "--match", "SECOND_READY", "--timeout", "5000")
    terminals = action("terminal.list")["data"]["terminals"]
    assert len(terminals) == 2
    a, b = terminals
    if a["shared"] and b["shared"]:
        assert a["zone"] != b["zone"]
        zones = {t["terminal"]: t["zone"] for t in terminals}
        for current, other in [(a["terminal"], b["terminal"]), (b["terminal"], a["terminal"])]:
            expected = {current: zones[other], other: zones[current]}
            changed = action("zone.show", terminal=current, zone=expected[current])["data"]
            assert {t["terminal"]: t["zone"] for t in changed["terminals"]} == expected, changed
            listed = action("terminal.list")["data"]["terminals"]
            assert {t["terminal"]: t["zone"] for t in listed} == expected, listed
            zones = expected


def peer():
    home = Path.home() / "peer"
    bindir = home / ".local/bin"
    bindir.mkdir(parents=True)
    (bindir / "backmux").symlink_to(binary)
    env = dict(os.environ, HOME=str(home), BACKMUX_ACTOR_HOME=str(home), PATH=f"{bindir}:/usr/bin:/bin")
    action("remote.add", machine="box", command=["env", f"HOME={home}", f"BACKMUX_ACTOR_HOME={home}",
                                                  f"PATH={env['PATH']}", "sh", "-c"])
    target = cli("detach", "--name", "editor", "--", "cat", env=env)
    try:
        assert "zone.list" in client.tool("backmux_catalog", group="workspace", machine="box")
        assert action("remote.check", machine="box")["data"]["machine"] == "box"
        auth = action("agent.auth", machine="box", harness="codex",
                      command=["sh", "-c", "echo LOGIN_TRANSCRIPT"], expect="accepted")
        result = client.follow(auth["data"]["id"])
        assert result["status"] == "ok", result
        history = action("operation.read", id=auth["data"]["id"])
        assert "LOGIN_TRANSCRIPT" not in json.dumps(history)
        assert any(e.get("phase") == "starting" for e in history["data"]["events"])
        assert action("process.list", machine="box")["data"]["records"][0]["id"] == target
        step = action("step", target="editor@box", events=[dict(text="remote"), dict(key="Enter")],
                      when=dict(match="remote", timeout_ms=3000), observe=dict(format="png"))
        assert step["data"]["target"] == f"{target}@box"
        client.image()
        assert not action("terminal.list", machine="box")["data"]["terminals"]
        peer_reads(client, env)
    finally:
        cli("end", "editor", env=env)


def administration():
    admin = Client("--broker")
    identity = admin.action("access.self")["data"]
    console = identity["console"]
    if CAN_BROKER:
        assert console == dict(transport="unix", reason="socket_available"), console
    else:
        assert console["transport"] == "fifo", console
        assert console["reason"] == ("fifo_requested" if FIFO_REQUESTED else "socket_denied"), console
    assert identity["control"] and identity["mcp_euid"] == os.geteuid()
    assert "sandbox_admin" not in identity
    admin.close()


client = Client("--control")
action = client.action
try:
    if sys.argv[2:] == ["--managed"]:
        administration()
        credentials(client)
        sys.exit(0)
    discovery()
    collaboration(client)
    administration()
    cli("vault", "create", "unmanaged", input="temporary-fixture")
    try:
        denied = dict(credentials={"TOKEN": "unmanaged"})
        client.action("process.launch", mode="pty", argv=["true"], **denied, expect="error")
    finally:
        cli("vault", "delete", "unmanaged")
    if CAN_BROKER:
        managed_tests(binary, "mcp_actions.py")
    peer()
    screens()
    retained_logs()
    investigations()
    workspace()
    cancel_pending_move(client)
finally:
    client.close()
