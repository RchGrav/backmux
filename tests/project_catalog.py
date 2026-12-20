"""Check discovery on a local command client and an unrestricted MCP broker."""
import json
from pathlib import Path

from mcp_driver import Client, cli


def links(specs):
    for name, spec in specs.items():
        for link in spec.get("resultLinks", []):
            target = link["action"]
            assert target in specs, (name, link)
            fields = specs[target]["inputSchema"]["properties"]
            assert set(link["arguments"]) <= fields.keys(), (name, link)
            assert set(link.get("optionalArguments", {})) <= fields.keys(), (name, link)


def audit(host):
    registry = Path(__file__).resolve().parents[1] / "crates/backmux/src/api/actions.json"
    definitions = {s["name"]: s for s in json.loads(registry.read_text())}
    broker = {}
    for group in sorted({s["group"] for s in definitions.values()}):
        for line in host.tool("backmux_catalog", group=group).splitlines():
            name = line.split()[0]
            assert definitions[name]["group"] == group and name not in broker, line
            spec = json.loads(host.tool("backmux_describe", action=name))
            assert spec["name"] == name, spec
            broker[name] = spec
    assert broker.keys() == definitions.keys()
    links(broker)
    bundle = host.action("todo.skills")["data"]
    assert len(bundle["skills"]) == 7 and ".agents/skills" in bundle["roots"]
    denied = host.action("todo.deploy", id=1, expect="error")
    assert denied["error"]["code"] == "review_required", denied

    ticket = host.action("todo.create", title="Check MCP workpad")["data"]["issue"]["id"]
    host.action("todo.update", id=ticket, action="state", state="In Progress")
    workpad = host.action("todo.update", id=ticket, action="comment", note="## Codex Workpad")["data"]
    host.action("todo.update", id=ticket, action="edit-comment", comment_id=workpad["comment_id"],
                note="## Codex Workpad\nValidated")
    host.action("todo.update", id=ticket, action="attach", url="https://github.com/example/repo/pull/1")
    host.action("todo.update", id=ticket, action="state", state="Human Review")
    host.action("todo.update", id=ticket, action="state", state="Merging")
    item = host.action("todo.show", id=ticket)["data"]
    assert item["comments"][0]["body"].endswith("Validated") and item["attachments"]
    assert item["normalized"]["state"] == "Merging"

    fields = broker["todo.create"]["inputSchema"]["properties"]
    assert "blockedBy" in fields and "blocked_by" not in fields
    child = host.action("todo.create", title="Follow-up", blockedBy=ticket)["data"]["issue"]["id"]
    shown = host.action("todo.show", id=child)["data"]
    assert shown["blocked_by"] == [ticket] and not shown["eligible"]
    cli("todo", "create", "CLI follow-up", "--blockedBy", str(ticket))
    assert len(host.action("todo.show", id=ticket)["data"]["blocks"]) == 2

    local, methods = {}, {}
    for method, _ in json.loads(cli("api")):
        spec = json.loads(cli("api", "help", json.dumps({"method": method})))
        assert spec["name"] == method and method not in methods, spec
        methods[method] = spec
        name = spec.get("action", method)
        if name in definitions:
            local[name] = spec
    assert {k for k, s in definitions.items() if s.get("bmux")} == local.keys() & methods.keys()
    links({**methods, **local})
    narrowed = {k for k, s in local.items() if s["inputSchema"] != broker[k]["inputSchema"]}
    assert narrowed == {"screenshot", "logs.read"}, narrowed

    # This caller has no managed process and no approved requests.
    script = {s["name"]: s for s in host.action("script.catalog")["data"]["actions"]}
    eligible = {k for k, s in definitions.items() if s.get("monty")}
    assert script.keys() == eligible - {"task.inbox", "message.received"}
    links(script)
    for name, spec in script.items():
        inputs = spec["inputSchema"]["properties"]
        assert inputs.keys() <= local[name]["inputSchema"]["properties"].keys()
        assert "machine" not in inputs
    print("catalog checks passed", len(broker), "broker actions,", len(local),
          "local actions,", len(methods) - len(local), "services,", len(script), "Monty reads")


client = Client("--broker")
try:
    audit(client)
finally:
    client.close()
