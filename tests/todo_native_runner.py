#!/usr/bin/env python3
"""End-to-end verification for BM-27 native CLI PTY runner, harness-neutral
workpad, autonomous Agent Review lane, Human Review escalation, quota failover,
.th6 recording linkage (todo.replay), and harness telemetry."""
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("BACKMUX_TEST_BIN", ROOT / "backmux-test")).resolve()


def cli(*args):
    r = subprocess.run([str(BIN), *args], text=True, capture_output=True, timeout=40)
    assert r.returncode == 0, (args, r.returncode, r.stdout[:600], r.stderr[:600])
    return r.stdout


def api(name, **args):
    out = json.loads(cli("api", name, json.dumps(args)))
    assert out["status"] == "ok", (name, out)
    return out["data"]


def wait_until(predicate, timeout=20.0, label="condition"):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for {label}")


def write_fake_worker(path: Path):
    path.write_text("""#!/usr/bin/env python3
import json, os, subprocess, sys
bm = os.environ["BACKMUX_TEST_BIN"]
tid = os.environ["BACKMUX_TODO_ID"]
role = os.environ["BACKMUX_TODO_ROLE"]
harness = os.environ["BACKMUX_TODO_HARNESS"]
quota_file = os.environ["BACKMUX_TODO_QUOTA_FILE"]
review_target = os.environ.get("BACKMUX_TODO_REVIEW_TARGET", "")

def bm_api(name, **args):
    r = subprocess.run([bm, "api", name, json.dumps(args)], text=True, capture_output=True, check=True)
    return json.loads(r.stdout)

print(f"NATIVE_RUN harness={harness} role={role} issue={tid} target={review_target}", flush=True)

# Failover scenario: worker-a reports exhausted quota on its first attempt.
if harness == "worker-a" and os.environ.get("FAIL_QUOTA_ISSUE") == tid:
    with open(quota_file, "w") as f:
        json.dump({"remaining": 0, "exhausted": True, "quota_limit": 5, "context_headroom": 0}, f)
    print("QUOTA_EXHAUSTED worker-a", flush=True)
    sys.exit(1)

if role == "implementation":
    bm_api("todo.update", id=int(tid), action="state", state="In Progress")
    bm_api("todo.update", id=int(tid), action="comment", note=f"## Claude Workpad\\nImplemented by {harness}.")
    with open(quota_file, "w") as f:
        json.dump({"remaining": 4, "quota_limit": 5, "context_headroom": 8000, "input_tokens": 120, "output_tokens": 45}, f)
    with open("fix.txt", "w") as f:
        f.write(f"fixed by {harness}\\n")
    bm_api("todo.update", id=int(tid), action="state", state="Agent Review")
    print(f"WORKER_DONE harness={harness} issue={tid}", flush=True)
elif role == "review":
    assert review_target and review_target != harness, f"reviewer must be distinct from {review_target}"
    assert os.path.exists("fix.txt"), "expected worker fix.txt in workspace"
    bm_api("todo.update", id=int(tid), action="state", state="Merging", note="diff and tests look good")
    bm_api("todo.update", id=int(tid), action="state", state="Done", note="merged autonomously")
    print(f"REVIEW_DONE harness={harness} reviewed={review_target} issue={tid}", flush=True)
""")
    path.chmod(0o755)


def main():
    with tempfile.TemporaryDirectory(prefix="bm-native-", dir="/tmp") as raw_home:
        home = str(Path(raw_home).resolve())
        proj = Path(home) / "proj"
        proj.mkdir()
        env = os.environ.copy()
        env.update(
            HOME=home,
            BACKMUX_ACTOR_HOME=home,
            XDG_STATE_HOME=home + "/state",
            XDG_CONFIG_HOME=home + "/config",
            TMPDIR=home,
            BACKMUX_TEST_BIN=str(BIN),
            BACKMUX_TEST_HELP_READER="person",
        )
        for k in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_STORE"):
            env.pop(k, None)
        os.environ.clear()
        os.environ.update(env)
        os.chdir(proj)

        subprocess.run(["git", "init", "-q"], check=True)
        subprocess.run(
            ["git", "-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "init", "--allow-empty"],
            check=True,
        )

        # Ticket 1: confirmed defect -> Todo -> In Progress -> Agent Review -> Merging -> Done
        t1 = api("todo.create", title="Fix off-by-one bug", labels=["bug"], priority="normal", state="Todo")["issue"]["id"]
        # Ticket 2: architectural/flagged ticket -> Agent Review -> auto-escalates to Human Review
        t2 = api("todo.create", title="Redesign store format", labels=["architecture"], state="Agent Review")["issue"]["id"]
        # Ticket 3: urgent so worker-a (higher initial quota) deterministically claims it first and fails over to worker-b
        t3 = api("todo.create", title="Fix timeout clamp", labels=["bug"], priority="critical", state="Todo")["issue"]["id"]

        script = proj / "fake_native.py"
        write_fake_worker(script)
        ws_root = proj / "workspaces"
        (proj / "WORKFLOW.md").write_text(f"""---
tracker:
  kind: backmux
  active_states: [todo, "in progress", "agent review", merging, rework]
runner: native
agent:
  max_concurrent_agents: 2
  max_retry_backoff_ms: 200
  turn_timeout_ms: 20000
workspace:
  root: "{ws_root}"
review:
  enabled: true
  require_distinct_reviewer: true
  human_review_labels: [architecture, epic, breaking]
pool:
  - name: worker-a
    runner: native
    roles: [worker]
    max_concurrent: 1
    quota_limit: 10
    command: ["{sys.executable}", "{script}"]
    env:
      BACKMUX_TEST_BIN: "{BIN}"
      FAIL_QUOTA_ISSUE: "{t3}"
  - name: worker-b
    runner: native
    roles: [worker]
    max_concurrent: 1
    quota_limit: 5
    command: ["{sys.executable}", "{script}"]
    env:
      BACKMUX_TEST_BIN: "{BIN}"
  - name: reviewer-gemini
    runner: native
    roles: [reviewer]
    command: ["{sys.executable}", "{script}"]
    env:
      BACKMUX_TEST_BIN: "{BIN}"
---
Work on {{{{ issue.identifier }}}}: {{{{ issue.title }}}}
""")

        proc = subprocess.Popen(
            [str(BIN), "api", "todo.run", json.dumps({"workflow": "WORKFLOW.md"})],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        try:
            wait_until(
                lambda: api("todo.show", id=t1)["issue"]["state"] == "Done"
                and api("todo.show", id=t2)["issue"]["state"] == "Human Review"
                and api("todo.show", id=t3)["issue"]["state"] == "Done",
                timeout=30.0,
                label="all three native runner scenarios",
            )
            api("todo.stop")
            out, err = proc.communicate(timeout=15)
            assert proc.returncode == 0, (proc.returncode, out, err)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()

        # Verify (a): t1 ran distinct worker + reviewer, neutral workpad recognized, recording linked.
        t1_show = api("todo.show", id=t1)
        assert any(c["workpad"] for c in t1_show["comments"]), t1_show["comments"]
        t1_runs = api("todo.runs", id=t1)["runs"]
        impl_runs = [r for r in t1_runs if r["role"] == "implementation"]
        rev_runs = [r for r in t1_runs if r["role"] == "review"]
        assert impl_runs and rev_runs, t1_runs
        assert impl_runs[-1]["agent"] != rev_runs[-1]["agent"], (impl_runs, rev_runs)
        assert rev_runs[-1]["agent"] == "reviewer-gemini", rev_runs
        assert impl_runs[-1]["session"] and impl_runs[-1]["session"].startswith("recording:"), impl_runs

        replay = api("todo.replay", id=t1, run=impl_runs[-1]["run"])
        assert replay["target"], replay

        # Verify (b): t2 escalated to Human Review with no autonomous reviewer run.
        assert api("todo.show", id=t2)["issue"]["state"] == "Human Review"
        assert api("todo.runs", id=t2)["runs"] == []

        # Verify (c): t3 failed over from exhausted worker-a to worker-b.
        t3_runs = api("todo.runs", id=t3)["runs"]
        t3_impl_agents = [r["agent"] for r in t3_runs if r["role"] == "implementation"]
        assert "worker-a" in t3_impl_agents and "worker-b" in t3_impl_agents, t3_runs

        # Verify telemetry & quota surfaced in todo.status.
        status = api("todo.status")
        assert status["agent_totals"]["remaining_subtasks"] >= 1, status["agent_totals"]
        assert any(q["harness"] == "worker-a" and q["exhausted"] for q in status["pool_quota"]), status["pool_quota"]
        assert any(s["first_pass_approvals"] >= 1 for s in status["harness_stats"]), status["harness_stats"]

        print("todo_native_runner: PASS (autonomous Agent Review, Human Review escalation, quota failover, workpad, replay, telemetry)")


if __name__ == "__main__":
    main()
