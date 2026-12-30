#!/usr/bin/env python3
"""Persistent native agent dispatch with isolated stores and event-driven waits."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("BACKMUX_TEST_BIN", ROOT / "backmux-test")).resolve()

FIXTURE = r'''#!/usr/bin/env python3
import json, os, re, subprocess, sys, tty
tty.setraw(sys.stdin.fileno())
print("PERSISTENT_READY", flush=True)
buf = ""
while True:
    data = os.read(sys.stdin.fileno(), 65536)
    if not data:
        break
    buf += data.decode(errors="replace")
    if "subsequent assignments." not in buf:
        continue
    match = re.search(r"Todo attempt (\d+) / ticket #(\d+)", buf)
    if not match:
        continue
    run, ticket = map(int, match.groups())
    buf = ""
    def api(name, **args):
        args["project"] = os.environ["P4_PROJECT"]
        result = subprocess.run([os.environ["P4_BIN"], "api", name, json.dumps(args)], capture_output=True, text=True)
        reply = json.loads(result.stdout)
        if result.returncode or reply["status"] != "ok":
            raise RuntimeError(str(reply))
        return reply["data"]
    api("todo.bind_run", run=run, input_tokens=ticket*100, cache_read_tokens=ticket*200,
        output_tokens=ticket*30)
    api("todo.update", id=ticket, action="state", state="Supervisor Review")
    print("ATTEMPT_DONE_%d" % ticket, flush=True)
'''


def main():
    with tempfile.TemporaryDirectory(prefix="bm-p4-live-") as raw:
        root = Path(raw).resolve()
        project = root / "project"
        project.mkdir()
        env = os.environ.copy()
        env.update(HOME=str(root), BACKMUX_ACTOR_HOME=str(root),
                   XDG_STATE_HOME=str(root / "state"), XDG_CONFIG_HOME=str(root / "config"),
                   P4_PROJECT=str(project), P4_BIN=str(BIN), BACKMUX_TEST_HELP_READER="person")
        for key in list(env):
            if key.startswith("BACKMUX_") and key not in ("BACKMUX_ACTOR_HOME", "BACKMUX_TEST_HELP_READER"):
                env.pop(key)

        def cli(*args, check=True):
            result = subprocess.run([str(BIN), *map(str, args)], cwd=project, env=env,
                                    text=True, capture_output=True, timeout=40)
            if check:
                assert result.returncode == 0, (args, result.stdout, result.stderr)
            return result.stdout

        def api(name, **args):
            reply = json.loads(cli("api", name, json.dumps(args)))
            assert reply["status"] == "ok", (name, reply)
            return reply["data"]

        def git(*args):
            subprocess.run(["git", *args], cwd=project, check=True, capture_output=True)

        git("init", "-q", "-b", "dev")
        git("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "--allow-empty", "-qm", "baseline")
        fake = root / "codex"
        fake.write_text(FIXTURE)
        fake.chmod(0o755)
        tickets = [api("todo.create", title=f"Fixture assignment {n}", labels=["campaign"], state="Todo")["issue"]["id"] for n in (1, 2)]
        legacy = api("todo.create", title="Unrelated legacy work", labels=["legacy"], state="Todo")["issue"]["id"]
        workflow = project / "WORKFLOW.md"
        workflow.write_text(f'''---
tracker:
  kind: backmux
  include_ids: {tickets}
  required_labels: [campaign]
  active_states: [Todo, In Progress]
workspace:
  strategy: git-worktree
  local_only: true
  integration_ref: dev
  root: {root / "worktrees"}
agent:
  max_concurrent_agents: 1
  turn_timeout_ms: 20000
pool:
  - name: codex-pool
    existing_agent: persistent-fixture
    model: gpt-6-astra
    provider: openai
    reasoning_effort: high
    roles: [worker]
---
Complete {{{{ issue.identifier }}}} in the supplied workspace.
''')
        try:
            cli("run", "-dt", "--name", "persistent-fixture", "-w", project, fake)
            cli("wait", "persistent-fixture", "--match", "PERSISTENT_READY", "--timeout", "10000")
            before = api("process.observe", target="persistent-fixture")
            peers = api("agent.list")["peers"]
            assert any(p.get("id") == before["id"] for p in peers), peers
            cli("run", "-d", "--name", "fixture-supervisor", "-w", project,
                BIN, "todo", "run", str(workflow), "--tickets", ",".join(map(str, tickets)))
            for ticket in tickets:
                cli("wait", "persistent-fixture", "--match", f"ATTEMPT_DONE_{ticket}", "--timeout", "20000")
            api("todo.stop")
            cli("wait", "fixture-supervisor", "--timeout", "10000")
            after = api("process.observe", target="persistent-fixture")
            assert after["state"] == "running" and after["execution"] == before["execution"], (before, after)
            runs = api("todo.runs")["runs"]
            assert len(runs) == 2, runs
            assert {r["id"] for r in runs} == set(tickets), runs
            assert all(r["session_id"].startswith(f'recording:{before["id"]}@') for r in runs), runs
            assert len({r["session_id"] for r in runs}) == 2
            for run in runs:
                ticket = run["id"]
                assert run["tokens"]["input_tokens"] == ticket * 100, run
                assert run["tokens"]["cache_read_tokens"] == ticket * 200, run
                assert run["tokens"]["output_tokens"] == ticket * 30, run
                assert Path(run["workspace"]).is_dir(), run
                assert run["resolved_model"] is None, run
                assert run["provider"] is None, run
                assert run["reasoning_effort"] is None, run
                targets = run["binding"]["metrics"]
                assert targets["target_model"] == "gpt-6-astra", run
                assert targets["target_provider"] == "openai", run
                assert targets["target_effort"] == "high", run
                report = api("todo.performance", by="assignment", issue_id=ticket)["assignments"][0]
                assert report["missing_observations"]["resolved_model"] == 1, report
                assert report["missing_observations"]["provider"] == 1, report
                assert report["missing_observations"]["reasoning_effort"] == 1, report
            # Later explicit runtime evidence may differ from the routed target.
            observed = runs[0]
            api("todo.bind_run", run=observed["run"], provider="google",
                model="gemini-observed", reasoning_effort="medium")
            api("todo.bind_run", run=observed["run"], input_tokens=observed["id"] * 100)
            observed = api("todo.runs", id=observed["id"])["runs"][0]
            assert observed["provider"] == "google", observed
            assert observed["resolved_model"] == "gemini-observed", observed
            assert observed["reasoning_effort"] == "medium", observed
            assert observed["binding"]["metrics"]["target_model"] == "gpt-6-astra", observed
            report = api("todo.performance", by="assignment", issue_id=observed["id"])["assignments"][0]
            assert report["missing_observations"]["resolved_model"] == 0, report
            assert not api("todo.runs", id=legacy)["runs"]
            print("PASS: two scoped attempts, one persistent process, isolated worktrees and usage, targets distinct from observations, supervisor stop preserves process")
        finally:
            cli("todo", "stop", check=False)
            cli("stop", "fixture-supervisor", check=False)
            cli("stop", "persistent-fixture", check=False)


if __name__ == "__main__":
    main()
