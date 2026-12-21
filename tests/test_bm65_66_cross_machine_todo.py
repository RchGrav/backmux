#!/usr/bin/env python3
"""End-to-end verification for Wave 8C (BM-65 + BM-66):
1. BM-65: Backward-compatible `(origin_store_id, origin_seq)` schema migration
   and cursor-based idempotent cross-machine `todo.sync` replication over SSH
   (`backmux todo sync <peer>`, `--pull`, second-run zero-duplication, delta pull,
   and offline concurrent issue-ID collision remapping).
2. BM-66: Single `WORKFLOW.md` with `PoolEntry.host` + `remote_root` +
   `remote_repo` driving a worker on `pi-host` and a distinct reviewer on
   `mac-host` with real `git worktree` materialization, `prepare_remote` prompt
   staging (zero local controller paths leaked), and remote `.backmux-quota.json`
   usage ingestion into SQLite.
"""
import json
import os
import shutil
import sqlite3
import subprocess
import tempfile
import textwrap
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BM = Path(os.environ.get("BACKMUX_TEST_BIN", str(ROOT / "backmux-test")))


def run_bm(env, *args, input_text=None, check=True, cwd=None, timeout=30):
    res = subprocess.run(
        [str(BM), *args],
        env=env,
        input=input_text,
        capture_output=True,
        text=True,
        cwd=cwd,
        timeout=timeout,
    )
    if check and res.returncode != 0:
        raise AssertionError(
            f"backmux {args} failed ({res.returncode}):\nSTDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}"
        )
    return res


def make_env(base: Path, bin_dir: Path, ssh_map: dict):
    home = base / "home"
    state = base / "state"
    config = base / "config"
    for d in (home, state, config):
        d.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.update({
        "HOME": str(home),
        "BACKMUX_ACTOR_HOME": str(home),
        "XDG_STATE_HOME": str(state),
        "XDG_CONFIG_HOME": str(config),
        "BACKMUX_TEST_HELP_READER": "person",
        "PATH": f"{bin_dir}:{os.environ.get('PATH', '/usr/bin:/bin')}",
        "BM_BIN": str(BM),
        "BM_SSH_MAP": json.dumps(ssh_map),
    })
    for k in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_STORE", "BACKMUX_TODO_WORKSPACE"):
        env.pop(k, None)
    return env


def write_fake_ssh(bin_dir: Path):
    ssh_path = bin_dir / "ssh"
    ssh_path.write_text(textwrap.dedent("""\
        #!/usr/bin/env python3
        import json, os, shlex, subprocess, sys
        args = sys.argv[1:]
        if "--" in args:
            idx = args.index("--")
            host = args[idx + 1]
            cmd = args[idx + 2]
        else:
            host = args[0]
            cmd = args[1]
        hmap = json.loads(os.environ["BM_SSH_MAP"])
        if host not in hmap:
            sys.stderr.write(f"unknown fake ssh host: {host}\\n")
            sys.exit(255)
        cfg = hmap[host]
        env = os.environ.copy()
        env["HOME"] = cfg["home"]
        env["BACKMUX_ACTOR_HOME"] = cfg["home"]
        env["XDG_STATE_HOME"] = cfg["state"]
        env["XDG_CONFIG_HOME"] = cfg["config"]
        env.pop("BACKMUX_TODO_WORKSPACE", None)
        bm_bin = shlex.quote(os.environ["BM_BIN"])
        cmd = cmd.replace("exec 'backmux' ", f"exec {bm_bin} ")
        cmd = cmd.replace("exec backmux ", f"exec {bm_bin} ")
        proc = subprocess.run(["/bin/sh", "-c", cmd], env=env)
        sys.exit(proc.returncode)
    """))
    ssh_path.chmod(0o755)


def init_git_repo(path: Path):
    path.mkdir(parents=True, exist_ok=True)
    subprocess.run(["git", "init", "-q", str(path)], check=True)
    subprocess.run(["git", "-C", str(path), "config", "user.email", "test@example.com"], check=True)
    subprocess.run(["git", "-C", str(path), "config", "user.name", "Test"], check=True)
    (path / "README.md").write_text("seed\n")
    subprocess.run(["git", "-C", str(path), "add", "README.md"], check=True)
    subprocess.run(["git", "-C", str(path), "commit", "-q", "-m", "init"], check=True)


def wait_until(pred, timeout=25.0, desc="condition", on_timeout=None):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        val = pred()
        if val:
            return val
        time.sleep(0.15)
    extra = f"\n{on_timeout()}" if on_timeout else ""
    raise AssertionError(f"timed out waiting for {desc}{extra}")


def test_bm65_todo_sync(tmp: Path, bin_dir: Path):
    repo = tmp / "sync-repo"
    init_git_repo(repo)
    (repo / ".backmux").mkdir(parents=True, exist_ok=True)
    (repo / ".backmux" / "project.toml").write_text('id = "bm65-sync"\n')

    pi_base = tmp / "host-pi"
    mac_base = tmp / "host-mac"
    ssh_map = {
        "pi-host": {
            "home": str(pi_base / "home"),
            "state": str(pi_base / "state"),
            "config": str(pi_base / "config"),
        }
    }
    env_mac = make_env(mac_base, bin_dir, ssh_map)
    env_pi = make_env(pi_base, bin_dir, ssh_map)

    for e in (env_mac, env_pi):
        run_bm(e, "config", "set", "wizard", "skipped")

    # Both hosts independently create issue #1 offline (collision test) + comments.
    run_bm(env_mac, "todo", "create", "Mac offline ticket", "--note", "from mac", cwd=repo)
    run_bm(env_mac, "todo", "comment", "1", "## Workpad\nMac progress note", cwd=repo)
    run_bm(env_pi, "todo", "create", "Pi offline ticket", "--note", "from pi", cwd=repo)
    run_bm(env_pi, "todo", "comment", "1", "## Workpad\nPi progress note", cwd=repo)

    # First bidirectional sync via CLI.
    s1 = run_bm(env_mac, "todo", "sync", "pi-host", "--remote-cwd", str(repo), cwd=repo)
    assert "Synced pi-host" in s1.stdout, s1.stdout
    assert "pulled +2" in s1.stdout and "pushed +2" in s1.stdout, s1.stdout

    # Confirm both stores now contain both tickets with zero overwrite.
    mac_list = json.loads(run_bm(env_mac, "api", "todo.list", '{"state":"all"}', cwd=repo).stdout)["data"]["issues"]
    pi_list = json.loads(run_bm(env_pi, "api", "todo.list", '{"state":"all"}', cwd=repo).stdout)["data"]["issues"]
    assert {i["title"] for i in mac_list} == {"Mac offline ticket", "Pi offline ticket"}, mac_list
    assert {i["title"] for i in pi_list} == {"Mac offline ticket", "Pi offline ticket"}, pi_list

    # Second sync must be strictly idempotent (zero new events applied either way).
    s2 = json.loads(
        run_bm(
            env_mac, "api", "todo.sync",
            json.dumps({"peer": "pi-host", "remote_cwd": str(repo)}),
            cwd=repo,
        ).stdout
    )["data"]["peers"][0]
    assert s2["pulled_applied"] == 0 and s2["pushed_applied"] == 0, s2

    # Add one new delta event on pi-host and pull only the delta.
    run_bm(env_pi, "todo", "comment", "1", "Delta update from Pi", cwd=repo)
    s3 = json.loads(
        run_bm(
            env_mac, "api", "todo.sync",
            json.dumps({"peer": "pi-host", "direction": "pull", "remote_cwd": str(repo)}),
            cwd=repo,
        ).stdout
    )["data"]["peers"][0]
    assert s3["pulled_applied"] == 1 and s3["pulled_skipped"] == 0, s3

    # Verify status reports persisted cursors and origin_store_id columns exist.
    st = json.loads(run_bm(env_mac, "api", "todo.sync", '{"mode":"status"}', cwd=repo).stdout)["data"]
    assert len(st["store_id"]) == 32, st
    assert st["cursors"][0]["peer"] == "pi-host" and st["cursors"][0]["last_pulled_seq"] >= 3, st

    db_files = list((mac_base / "state" / "backmux" / "tasks").glob("*.sqlite"))
    assert len(db_files) == 1, db_files
    conn = sqlite3.connect(str(db_files[0]))
    try:
        cols = [r[1] for r in conn.execute("PRAGMA table_info(issue_events)").fetchall()]
        assert "origin_store_id" in cols and "origin_seq" in cols, cols
        nulls = conn.execute("SELECT COUNT(*) FROM issue_events WHERE origin_store_id IS NULL OR origin_seq IS NULL").fetchone()[0]
        assert nulls == 0, f"found {nulls} rows missing origin provenance"
    finally:
        conn.close()


def test_bm66_remote_pool_execution(tmp: Path, bin_dir: Path):
    ctrl_repo = tmp / "ctrl-repo"
    pi_repo = tmp / "pi-repo"
    mac_repo = tmp / "mac-repo"
    pi_wt = tmp / "pi-wt"
    mac_wt = tmp / "mac-wt"
    for r in (ctrl_repo, pi_repo, mac_repo):
        init_git_repo(r)
    (ctrl_repo / ".backmux").mkdir(parents=True, exist_ok=True)
    (ctrl_repo / ".backmux" / "project.toml").write_text('id = "bm66-pool"\n')

    pi_base = tmp / "pool-pi"
    mac_base = tmp / "pool-mac"
    ctrl_base = tmp / "pool-ctrl"
    ssh_map = {
        "pi-host": {"home": str(pi_base / "home"), "state": str(pi_base / "state"), "config": str(pi_base / "config")},
        "mac-host": {"home": str(mac_base / "home"), "state": str(mac_base / "state"), "config": str(mac_base / "config")},
    }
    env_ctrl = make_env(ctrl_base, bin_dir, ssh_map)
    run_bm(env_ctrl, "config", "set", "wizard", "skipped")

    worker_out = tmp / "worker-proof.json"
    reviewer_out = tmp / "reviewer-proof.json"
    probe_script = tmp / "pool_probe.py"
    probe_script.write_text(textwrap.dedent("""\
        #!/usr/bin/env python3
        import json, os, sys
        from pathlib import Path
        out_path = Path(sys.argv[1])
        cwd = Path.cwd()
        pf = Path(os.environ["BACKMUX_TODO_PROMPT_FILE"])
        qf = Path(os.environ["BACKMUX_TODO_QUOTA_FILE"])
        data = {
            "cwd": str(cwd),
            "is_worktree": (cwd / ".git").is_file(),
            "host": os.environ.get("BACKMUX_TODO_HOST"),
            "role": os.environ.get("BACKMUX_TODO_ROLE"),
            "harness": os.environ.get("BACKMUX_TODO_HARNESS"),
            "review_target": os.environ.get("BACKMUX_TODO_REVIEW_TARGET"),
            "mcp_bin": os.environ.get("BACKMUX_MCP_BIN"),
            "has_mcp_config_env": "BACKMUX_MCP_CONFIG" in os.environ,
            "prompt": pf.read_text(),
            "argv": sys.argv,
            "project_root_env": os.environ.get("BACKMUX_PROJECT_ROOT"),
        }
        out_path.write_text(json.dumps(data))
        qf.write_text(json.dumps({"input_tokens": 120, "output_tokens": 45, "total_tokens": 165}))
    """))
    probe_script.chmod(0o755)

    workflow = ctrl_repo / "WORKFLOW.md"
    workflow.write_text(textwrap.dedent(f"""\
        ---
        tracker:
          kind: backmux
        runner: native
        agent:
          max_concurrent_agents: 2
          max_turns: 1
        review:
          require_distinct_reviewer: true
        pool:
          - name: pi-worker
            harness: codex
            host: pi-host
            remote_root: "{pi_wt}"
            remote_repo: "{pi_repo}"
            roles: [worker]
            command: ["python3", "{probe_script}", "{worker_out}"]
          - name: mac-reviewer
            harness: claude
            host: mac-host
            remote_root: "{mac_wt}"
            remote_repo: "{mac_repo}"
            roles: [reviewer]
            command: ["python3", "{probe_script}", "{reviewer_out}"]
        ---
        Work on {{{{ issue.identifier }}}}: {{{{ issue.title }}}}
    """))

    run_bm(env_ctrl, "todo", "create", "Cross-host build verification", "--note", "Run on Pi then review on Mac", cwd=ctrl_repo)

    sup = subprocess.Popen(
        [str(BM), "todo", "run", str(workflow)],
        env=env_ctrl,
        cwd=ctrl_repo,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        wait_until(
            lambda: worker_out.is_file(),
            timeout=25,
            desc="pi-worker execution",
            on_timeout=lambda: f"runs={run_bm(env_ctrl, 'api', 'todo.runs', '{\"id\":1}', cwd=ctrl_repo, check=False).stdout}\n"
            + f"stderr={sup.communicate(timeout=2)[1] if sup.poll() is not None else 'still running'}",
        )
        w = json.loads(worker_out.read_text())
        assert w["is_worktree"] is True, w
        assert w["cwd"] == str(pi_wt / "BM-1"), w
        assert w["host"] == "pi-host", w
        assert w["harness"] == "pi-worker", w
        assert w["mcp_bin"] == "backmux", w
        assert w["has_mcp_config_env"] is False, w
        assert str(ctrl_repo) not in w["project_root_env"], w
        assert str(ctrl_base) not in json.dumps(w["argv"]), w
        assert "Cross-host build verification" in w["prompt"], w

        # Wait until run 1 finishes and quota is ingested, then promote BM-1 to Agent Review.
        wait_until(
            lambda: any(
                r["status"] != "running"
                for r in json.loads(run_bm(env_ctrl, "api", "todo.runs", '{"id":1}', cwd=ctrl_repo).stdout)["data"]["runs"]
            ),
            timeout=15,
            desc="pi-worker run completion",
        )
        run_bm(env_ctrl, "todo", "state", "1", "Agent Review", cwd=ctrl_repo)

        wait_until(lambda: reviewer_out.is_file(), timeout=25, desc="mac-reviewer execution")
        rev = json.loads(reviewer_out.read_text())
        assert rev["is_worktree"] is True, rev
        assert rev["cwd"] == str(mac_wt / "BM-1"), rev
        assert rev["host"] == "mac-host", rev
        assert rev["harness"] == "mac-reviewer", rev
        assert rev["review_target"] == "pi-worker", rev
        assert rev["mcp_bin"] == "backmux", rev
        assert rev["has_mcp_config_env"] is False, rev
        assert "[Autonomous Agent Review]" in rev["prompt"], rev
        assert "implemented by pi-worker" in rev["prompt"], rev

        wait_until(
            lambda: sum(
                1
                for r in json.loads(run_bm(env_ctrl, "api", "todo.runs", '{"id":1}', cwd=ctrl_repo).stdout)["data"]["runs"]
                if r["status"] != "running"
            ) >= 2,
            timeout=15,
            desc="mac-reviewer run completion",
        )
        run_bm(env_ctrl, "todo", "stop", cwd=ctrl_repo, check=False)
        sup.wait(timeout=15)
    finally:
        if sup.poll() is None:
            run_bm(env_ctrl, "todo", "stop", cwd=ctrl_repo, check=False)
            try:
                sup.wait(timeout=10)
            except subprocess.TimeoutExpired:
                sup.kill()
                sup.wait(timeout=5)

    runs = json.loads(run_bm(env_ctrl, "api", "todo.runs", '{"id":1}', cwd=ctrl_repo).stdout)["data"]["runs"]
    assert len(runs) >= 2, runs
    assert runs[0]["workspace"] == str(pi_wt / "BM-1"), runs[0]
    assert runs[0]["session"] and runs[0]["session"].startswith("recording:"), runs[0]
    assert runs[1]["workspace"] == str(mac_wt / "BM-1"), runs[1]
    assert runs[1]["session"] and runs[1]["session"].startswith("recording:"), runs[1]

    # Verify remote .backmux-quota.json usage was ingested into SQLite.
    db_files = list((ctrl_base / "state" / "backmux" / "tasks").glob("*.sqlite"))
    assert len(db_files) == 1, db_files
    conn = sqlite3.connect(str(db_files[0]))
    try:
        usage = conn.execute("SELECT input, output, total FROM todo_usage ORDER BY run").fetchall()
        assert usage and usage[0] == (120, 45, 165), usage
    finally:
        conn.close()


def main():
    assert BM.exists(), f"{BM} not found"
    tmp = Path(tempfile.mkdtemp(prefix="bm-wave8c-")).resolve()
    bin_dir = tmp / "fake-bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    write_fake_ssh(bin_dir)
    try:
        test_bm65_todo_sync(tmp, bin_dir)
        test_bm66_remote_pool_execution(tmp, bin_dir)
        print("test_bm65_66_cross_machine_todo: PASS (BM-65 idempotent cursor sync + collision remap, BM-66 PoolEntry.host remote worktrees + prepare_remote + quota ingest)")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
