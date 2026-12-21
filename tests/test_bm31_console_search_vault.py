#!/usr/bin/env python3
"""End-to-end verification for Wave 8B (BM-31):
1. `.backmux/console_search.sqlite` FTS5 index over `.pinot` `LOGICAL_ARENA`
   (plus metadata, `0600` mode, incremental cache hit, secret redaction).
2. `console.search` across CLI (`backmux console search --json`), `backmux api`,
   MCP (`backmux_call`), and Monty (`script.run`), plus messaging a discovered peer.
3. Launch-provenance Vault anti-spoof E2E for `claude`, `gemini`, and `agy`:
   - spoofed binaries outside Backmux provenance (even with forged env vars) denied,
   - spoofed binaries launched via Backmux from non-PATH directory denied,
   - genuine PATH binary launched via Backmux receives uncovered secret while
     stdout/stderr logs, screenshots, and `.backmux/console_search.sqlite` stay
     `[secret:<name>]` redacted with zero raw secret bytes.
"""
import json
import os
import shutil
import sqlite3
import stat
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BM = Path(os.environ.get("BACKMUX_TEST_BIN", str(ROOT / "backmux-test")))


def run_bm(env, *args, input_text=None, check=True, cwd=None, timeout=25):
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


def mcp_call(env, cwd, action, arguments):
    reqs = [
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "bm31-test", "version": "1"},
            },
        },
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "backmux_call",
                "arguments": {
                    "target": "backmux",
                    "action": action,
                    "arguments": arguments,
                },
            },
        },
    ]
    raw = "\n".join(json.dumps(r) for r in reqs) + "\n"
    res = subprocess.run(
        [str(BM), "mcp", "--control"],
        env=env,
        input=raw,
        capture_output=True,
        text=True,
        cwd=cwd,
        timeout=25,
    )
    assert res.returncode == 0, f"mcp failed: {res.stderr}"
    for line in res.stdout.splitlines():
        msg = json.loads(line)
        if msg.get("id") == 2:
            assert "result" in msg, f"MCP error for {action}: {msg}"
            parsed = json.loads(msg["result"]["content"][0]["text"])
            assert parsed.get("status") == "ok", parsed
            return parsed["data"]
    raise AssertionError(f"missing MCP response for {action}: {res.stdout}\n{res.stderr}")


def main():
    assert BM.exists(), f"{BM} not found"
    tmp = Path(tempfile.mkdtemp(prefix="bm-wave8b-"))
    env = os.environ.copy()
    home = tmp / "home"
    state = tmp / "state"
    config = tmp / "config"
    bin_dir = tmp / "bin"
    spoof_dir = tmp / "spoof"
    repo = tmp / "repo"
    for d in (home, state, config, bin_dir, spoof_dir, repo):
        d.mkdir(parents=True, exist_ok=True)
    env.update({
        "HOME": str(home),
        "BACKMUX_ACTOR_HOME": str(home),
        "XDG_STATE_HOME": str(state),
        "XDG_CONFIG_HOME": str(config),
        "BACKMUX_TEST_HELP_READER": "person",
        "PATH": f"{bin_dir}:/usr/bin:/bin",
    })
    for k in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_STORE"):
        env.pop(k, None)

    started = []
    try:
        subprocess.run(["git", "init", "-q", str(repo)], check=True)
        rec_dir = repo / ".backmux" / "recordings"
        rec_dir.mkdir(parents=True, exist_ok=True)
        (repo / ".backmux" / "project.toml").write_text('id = "bm31-test"\n')

        run_bm(env, "config", "set", "wizard", "skipped")
        run_bm(env, "config", "set", "start", "shell")

        holder_secret = "sk-bm31-supersecret-998877"
        run_bm(env, "vault", "create", "demo-api-key", input_text=holder_secret)

        # ---- Part 1: Record a .pinot archive via backmux holder + live peer ----
        pinot_file = rec_dir / "session-alpha.pinot"
        meta_file = rec_dir / "session-alpha.meta.json"
        holder_env = env.copy()
        holder_env["DEMO_API_KEY"] = holder_secret
        run_bm(
            holder_env,
            "holder",
            "run",
            "--out", str(pinot_file),
            "--meta-out", str(meta_file),
            "--session-id", "session-alpha",
            "--secret-env", "DEMO_API_KEY",
            "--",
            "/bin/sh",
            "-c",
            'printf "BM31_UNIQUE_BUILD_MARKER: phase6 fts5 indexing complete\\nsecret=%s\\n" "$DEMO_API_KEY"',
            cwd=repo,
        )
        assert pinot_file.is_file() and pinot_file.stat().st_size > 0, "pinot archive missing"
        assert holder_secret.encode() not in pinot_file.read_bytes(), "raw secret leaked into .pinot"

        # Enrich meta sidecar with handle/command/peer metadata while keeping holder fields.
        meta = json.loads(meta_file.read_text()) if meta_file.is_file() else {}
        meta.update({
            "session_id": "session-alpha",
            "handle": "alpha-worker",
            "harness": "claude",
            "command": "sh build-check",
            "peer_target": "peer-alpha",
        })
        meta_file.write_text(json.dumps(meta))

        # Launch a live peer in the same project so we test messaging a discovered peer.
        run_bm(
            env,
            "detach", "--name", "peer-alpha",
            "--", "/bin/sh", "-c", "echo BM31_PEER_READY; sleep 30",
            cwd=repo,
        )
        started.append("peer-alpha")
        run_bm(env, "wait", "peer-alpha", "--match", "BM31_PEER_READY", "--timeout", "6000")

        # 1a: CLI `backmux console search --json`
        cli_out = json.loads(
            run_bm(
                env,
                "console", "search", "BM31_UNIQUE_BUILD_MARKER", "--json",
                cwd=repo,
            ).stdout
        )
        assert cli_out["status"] == "ok", cli_out
        cli_data = cli_out["data"]
        assert cli_data["total_hits"] >= 1, cli_data
        hit = next(m for m in cli_data["matches"] if m["session_id"] == "session-alpha")
        assert hit["source_kind"] == "logical", hit
        assert hit["handle"] == "alpha-worker", hit
        assert hit["peer_target"] == "peer-alpha", hit
        assert "BM31_UNIQUE_BUILD_MARKER" in hit["snippet"], hit

        # Verify SQLite file mode is 0600 and FTS5 table exists.
        db_path = Path(cli_data["index"]["db_path"])
        assert db_path.is_file(), db_path
        mode = stat.S_IMODE(db_path.stat().st_mode)
        assert mode == 0o600, f"expected 0600 on {db_path}, got {oct(mode)}"
        conn = sqlite3.connect(str(db_path))
        try:
            sql_row = conn.execute(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='lines_fts'"
            ).fetchone()
            assert sql_row and "fts5" in sql_row[0].lower(), sql_row
        finally:
            conn.close()

        # 1b: `backmux api console.search` (second query hits incremental cache).
        api_out = json.loads(
            run_bm(
                env,
                "api", "console.search", json.dumps({"query": "fts5 indexing", "reindex": False}),
                cwd=repo,
            ).stdout
        )
        assert api_out["status"] == "ok", api_out
        assert api_out["data"]["index"]["files_updated"] == 0, api_out["data"]["index"]
        assert api_out["data"]["total_hits"] >= 1, api_out

        # 1c: MCP `backmux_call`
        mcp_data = mcp_call(env, repo, "console.search", {"query": "BM31_UNIQUE_BUILD_MARKER"})
        assert mcp_data["total_hits"] >= 1, mcp_data
        assert any(m["session_id"] == "session-alpha" for m in mcp_data["matches"]), mcp_data

        # 1d: Monty `script.run`
        monty_src = 'res = console.search(query="BM31_UNIQUE_BUILD_MARKER")\nres["total_hits"]'
        monty_data = json.loads(
            run_bm(
                env,
                "api", "script.run", json.dumps({"source": monty_src}),
                cwd=repo,
            ).stdout
        )
        assert monty_data["status"] == "ok", monty_data
        assert monty_data["data"]["value"] >= 1, monty_data

        # Secret redaction in console search & raw SQLite bytes.
        sec_out = json.loads(
            run_bm(
                env,
                "api", "console.search", json.dumps({"query": holder_secret}),
                cwd=repo,
            ).stdout
        )
        assert sec_out["data"]["total_hits"] == 0, sec_out
        assert holder_secret.encode() not in db_path.read_bytes(), "raw secret leaked into sqlite"
        masked_out = json.loads(
            run_bm(
                env,
                "api", "console.search", json.dumps({"query": "[secret:DEMO_API_KEY]"}),
                cwd=repo,
            ).stdout
        )
        assert masked_out["data"]["total_hits"] >= 1, masked_out

        # Contact discovered peer via backmux msg.
        run_bm(env, "msg", hit["peer_target"], "hello from bm31 search", cwd=repo)

        # ---- Part 2: Launch-provenance Vault anti-spoof E2E ----
        prov_secret = "sk-ant-bm31-provenance-776655"
        run_bm(env, "vault", "create", "anthropic-api-key", input_text=prov_secret)
        dotenv_path = tmp / "project.env"
        dotenv_path.write_text("ANTHROPIC_API_KEY=bmv1:anthropic-api-key:...76655\n")
        dotenv_path.chmod(0o600)
        assert prov_secret not in dotenv_path.read_text()

        probe_script = """#!/usr/bin/env python3
import json, os, sys, time
val = os.environ.get("ANTHROPIC_API_KEY", "")
with open(os.environ["PROBE_LOG"], "w") as f:
    json.dump({
        "present": bool(val),
        "matched": val == os.environ.get("EXPECTED_VAL", ""),
        "dotenv_env": "BACKMUX_DOTENV_PATH" in os.environ,
    }, f)
print("STDOUT_PROBE:" + val, flush=True)
print("STDERR_PROBE:" + val, file=sys.stderr, flush=True)
time.sleep(2)
"""
        for name, rid in (
            ("claude", "backmux-registry://native/claude@latest"),
            ("gemini", "backmux-registry://native/gemini@latest"),
            ("agy", "backmux-registry://native/agy@latest"),
        ):
            for d in (bin_dir, spoof_dir):
                p = d / name
                p.write_text(probe_script)
                p.chmod(0o755)

            # 2a: Direct launch outside Backmux with forged env vars -> NEVER uncovered.
            out_direct = tmp / f"direct-{name}.json"
            direct_env = env.copy()
            direct_env.update({
                "PROBE_LOG": str(out_direct),
                "EXPECTED_VAL": prov_secret,
                "BACKMUX_REGISTRY_ID": rid,
                "BACKMUX_DOTENV_PATH": str(dotenv_path),
            })
            subprocess.run([str(spoof_dir / name)], env=direct_env, capture_output=True, text=True, timeout=10)
            direct_res = json.loads(out_direct.read_text())
            assert direct_res["present"] is False, f"direct spoof {name} uncovered secret: {direct_res}"

            # 2b: Spoofed non-PATH binary launched via Backmux with forged env vars -> DENIED.
            pname = f"spoof-{name}"
            out_spoof = tmp / f"spoof-{name}.json"
            run_bm(
                env,
                "detach", "--name", pname,
                "-e", f"PROBE_LOG={out_spoof}",
                "-e", f"EXPECTED_VAL={prov_secret}",
                "-e", f"BACKMUX_REGISTRY_ID={rid}",
                "-e", f"BACKMUX_DOTENV_PATH={dotenv_path}",
                "--", str(spoof_dir / name),
                cwd=repo,
            )
            started.append(pname)
            run_bm(env, "wait", pname, "--match", "STDOUT_PROBE:", "--timeout", "6000")
            spoof_res = json.loads(out_spoof.read_text())
            assert spoof_res["present"] is False, f"backmux spoof {name} uncovered secret: {spoof_res}"
            assert spoof_res["dotenv_env"] is False, spoof_res
            run_bm(env, "end", pname, check=False)

        # 2c: Genuine PATH binary launched via Backmux -> uncovered in env, redacted everywhere.
        ok_log = tmp / "ok-claude.json"
        run_bm(
            env,
            "detach", "--name", "ok-claude",
            "-e", f"PROBE_LOG={ok_log}",
            "-e", f"EXPECTED_VAL={prov_secret}",
            "-e", "BACKMUX_REGISTRY_ID=backmux-registry://native/claude@latest",
            "-e", f"BACKMUX_DOTENV_PATH={dotenv_path}",
            "--", str(bin_dir / "claude"),
            cwd=repo,
        )
        started.append("ok-claude")
        run_bm(env, "wait", "ok-claude", "--match", "STDOUT_PROBE:", "--timeout", "6000")
        ok_res = json.loads(ok_log.read_text())
        assert ok_res["matched"] is True, ok_res
        assert ok_res["dotenv_env"] is False, ok_res

        shot = run_bm(env, "screenshot", "ok-claude").stdout
        logs = run_bm(env, "logs", "ok-claude").stdout
        assert prov_secret not in shot and "[secret:anthropic-api-key]" in shot, shot
        assert prov_secret not in logs and logs.count("[secret:anthropic-api-key]") >= 2, logs

        # Re-index console search and assert redacted log hit with zero raw secret leakage.
        idx_out = json.loads(
            run_bm(
                env,
                "api", "console.search", json.dumps({"query": "STDOUT_PROBE", "reindex": True}),
                cwd=repo,
            ).stdout
        )
        assert idx_out["data"]["total_hits"] >= 1, idx_out
        assert prov_secret not in json.dumps(idx_out), idx_out
        assert prov_secret.encode() not in db_path.read_bytes(), "provenance secret leaked into sqlite"

        print("test_bm31_console_search_vault: PASS (FTS5 .pinot search, CLI/API/MCP/Monty, cache hit, redaction, peer msg, anti-spoof Vault)")
    finally:
        for s in started:
            run_bm(env, "end", s, check=False)
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
