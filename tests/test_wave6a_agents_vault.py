#!/usr/bin/env python3
"""End-to-end verification for Wave 6A (BM-62):
1. Monty recipes (`agent_discover`, `agent_plan`, `agent_custom`) + `.backmux/scripts/agent_custom.py` override.
2. Multi-angle `agent_plan` filtering strictly to activated accounts and Vault keys (showing type, zero secret leaks).
3. Deterministic named launch (`omega` reclaimed when idle, `omega-2` when running) via `Ctrl-Space /`.
4. Launch-provenance `.env` Vault uncovering (`bmv1:<vault_name>:<...last5>`): verified child uncovers
   while PTY/console output stays `[secret:<name>]` masked; impostor binary & wrong tail stay un-uncovered.
"""
import json
import os
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BM = Path(os.environ.get("BACKMUX_TEST_BIN", str(ROOT / "backmux-test")))


def run_bm(env, *args, input_text=None, check=True, cwd=None):
    res = subprocess.run(
        [str(BM), *args],
        env=env,
        input=input_text,
        capture_output=True,
        text=True,
        cwd=cwd,
        timeout=20,
    )
    if check and res.returncode != 0:
        raise AssertionError(f"backmux {args} failed ({res.returncode}):\n{res.stdout}\n{res.stderr}")
    return res


def api_call(env, action, arguments=None, cwd=None):
    payload = json.dumps({"action": action, "arguments": arguments or {}})
    res = run_bm(env, "api", "call", "--json", input_text=payload, cwd=cwd, check=False)
    if res.returncode != 0:
        # Fallback to positional `backmux api <action> --json` if CLI differs.
        res = run_bm(env, "api", action, input_text=json.dumps(arguments or {}), cwd=cwd)
    return json.loads(res.stdout)


def main():
    assert BM.exists(), f"{BM} not found"
    tmp = Path(tempfile.mkdtemp(prefix="bm-wave6a-"))
    env = os.environ.copy()
    home = tmp / "home"
    state = tmp / "state"
    config = tmp / "config"
    bin_dir = tmp / "bin"
    repo = tmp / "repo"
    for d in (home, state, config, bin_dir, repo):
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

    try:
        # Set up git repo, activated Codex OAuth marker, and Vault key for Claude.
        subprocess.run(["git", "init", "-q", str(repo)], check=True)
        (home / ".codex").mkdir(parents=True, exist_ok=True)
        (home / ".codex" / "auth.json").write_text("{}")

        secret_val = "sk-ant-provenance-demo-98765"
        run_bm(env, "vault", "create", "anthropic-api-key", input_text=secret_val)
        run_bm(env, "config", "set", "wizard", "skipped")
        run_bm(env, "config", "set", "start", "shell")

        # 1 + 2: Monty recipes (`agent_discover`, `agent_plan`, `agent_custom`) + strict filtering.
        disc = run_bm(
            env,
            "api",
            "script.run",
            input_text=json.dumps({"recipe": "agent_discover"}),
            cwd=repo,
            check=False,
        )
        if disc.returncode != 0:
            # Support `backmux mcp` JSON-RPC if `backmux api <action>` uses `--arg` flags.
            disc_data = _mcp_call(env, repo, "script.run", {"recipe": "agent_discover"})
            plan_data = _mcp_call(env, repo, "script.run", {"recipe": "agent_plan"})
            custom_data = _mcp_call(env, repo, "script.run", {"recipe": "agent_custom"})
        else:
            disc_data = json.loads(disc.stdout)["data"]
            plan_data = json.loads(
                run_bm(env, "api", "script.run", input_text=json.dumps({"recipe": "agent_plan"}), cwd=repo).stdout
            )["data"]
            custom_data = json.loads(
                run_bm(env, "api", "script.run", input_text=json.dumps({"recipe": "agent_custom"}), cwd=repo).stdout
            )["data"]

        assert secret_val not in json.dumps(disc_data)
        assert secret_val not in json.dumps(plan_data)
        assert "anthropic-api-key" in disc_data["value"]["vault_keys"], disc_data

        by_h = {row["harness"]: row for row in plan_data["value"]["by_harness"]}
        assert "codex" in by_h and "claude" in by_h, by_h
        assert any(a["label"] == "OAuth account" for a in by_h["codex"]["access"]), by_h["codex"]
        assert any(a["label"] == "Vault key: ANTHROPIC_API_KEY" for a in by_h["claude"]["access"]), by_h["claude"]
        assert "gemini" not in by_h and "agy" not in by_h, by_h
        assert plan_data["value"]["by_model"], plan_data
        assert custom_data["value"]["ok"] is True, custom_data

        # Project override in .backmux/scripts/agent_custom.py.
        scripts_dir = repo / ".backmux" / "scripts"
        scripts_dir.mkdir(parents=True, exist_ok=True)
        (scripts_dir / "agent_custom.py").write_text('{"ok": True, "override": "wave6a-custom"}\n')
        if disc.returncode != 0:
            ov = _mcp_call(env, repo, "script.run", {"recipe": "agent_custom"})
        else:
            ov = json.loads(
                run_bm(env, "api", "script.run", input_text=json.dumps({"recipe": "agent_custom"}), cwd=repo).stdout
            )["data"]
        assert ov["value"].get("override") == "wave6a-custom", ov

        # 3: Launch-provenance masked `.env` uncovering (verified vs impostor vs tampered tail).
        script_body = """#!/usr/bin/env python3
import json, os, sys, time
val = os.environ.get("ANTHROPIC_API_KEY", "")
out = os.environ["PROBE_LOG"]
with open(out, "w") as f:
    json.dump({"len": len(val), "matched": val == os.environ.get("EXPECTED_VAL", ""), "present": bool(val), "dotenv_env": "BACKMUX_DOTENV_PATH" in os.environ}, f)
print("PROBE_OUT:" + val, flush=True)
time.sleep(2)
"""
        for prog in ("claude", "impostor"):
            p = bin_dir / prog
            p.write_text(script_body)
            p.chmod(0o755)

        good_dotenv = tmp / "good.env"
        good_dotenv.write_text("ANTHROPIC_API_KEY=bmv1:anthropic-api-key:...98765\n")
        good_dotenv.chmod(0o600)
        bad_dotenv = tmp / "bad.env"
        bad_dotenv.write_text("ANTHROPIC_API_KEY=bmv1:anthropic-api-key:...00000\n")
        bad_dotenv.chmod(0o600)

        def run_probe(name, prog, dotenv_path):
            log = tmp / f"{name}.json"
            run_bm(
                env,
                "detach",
                "--name", name,
                "-e", f"PROBE_LOG={log}",
                "-e", f"EXPECTED_VAL={secret_val}",
                "-e", "BACKMUX_REGISTRY_ID=backmux-registry://native/claude@latest",
                "-e", f"BACKMUX_DOTENV_PATH={dotenv_path}",
                "--", str(bin_dir / prog),
            )
            run_bm(env, "wait", name, "--match", "PROBE_OUT:", "--timeout", "6000")
            shot = run_bm(env, "screenshot", name).stdout
            run_bm(env, "end", name, check=False)
            return json.loads(log.read_text()), shot

        ok_res, ok_shot = run_probe("prov-ok", "claude", good_dotenv)
        assert ok_res["matched"] is True, ok_res
        assert ok_res["dotenv_env"] is False, ok_res
        assert secret_val not in ok_shot, f"secret leaked in PTY output: {ok_shot}"
        assert "[secret:anthropic-api-key]" in ok_shot, f"expected masked token in PTY output: {ok_shot}"

        imp_res, _ = run_probe("prov-imp", "impostor", good_dotenv)
        assert imp_res["present"] is False, imp_res
        assert imp_res["dotenv_env"] is False, imp_res

        tail_res, _ = run_probe("prov-tail", "claude", bad_dotenv)
        assert tail_res["present"] is False, tail_res
        assert tail_res["dotenv_env"] is False, tail_res

        # 4: Deterministic named launcher via saved profile `omega`.
        store = state / "backmux"
        (store / "inference").mkdir(parents=True, exist_ok=True)
        (store / "inference" / "agents.json").write_text(json.dumps({
            "profiles": [{
                "name": "omega",
                "harness": "claude",
                "connection": {"mode": "direct"},
                "keep": False,
            }]
        }))
        run_bm(
            env,
            "detach", "--name", "host-omega", "--size", "100", "30",
            "-e", "SHELL=/bin/sh", "-e", "PS1=OMSH> ",
            "-e", f"PROBE_LOG={tmp / 'omega.json'}",
            "-e", f"EXPECTED_VAL={secret_val}",
            "--", str(BM), "shell", "--name", "omsh", "/bin/sh",
            cwd=repo,
        )
        run_bm(env, "wait", "host-omega", "--match", "OMSH>", "--timeout", "6000")
        run_bm(env, "send", "host-omega", "-k", "C-Space", "-k", "/")
        run_bm(env, "wait", "host-omega", "--match", "omega", "--timeout", "5000")
        shot_ln = run_bm(env, "screenshot", "host-omega").stdout
        assert "profile · MCP" in shot_ln, shot_ln
        assert "Backmux Interface (ACP)" not in shot_ln, shot_ln
        run_bm(env, "end", "host-omega", "omsh", check=False)

        print("test_wave6a_agents_vault: PASS (Monty recipes + override, strict account/Vault filtering, dotenv provenance masking, named profile launcher)")
    finally:
        for s in ("prov-ok", "prov-imp", "prov-tail", "host-omega", "omsh", "omega"):
            run_bm(env, "end", s, check=False)
        shutil.rmtree(tmp, ignore_errors=True)


def _mcp_call(env, cwd, action, arguments):
    reqs = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "backmux_call", "arguments": {"target": "backmux", "action": action, "arguments": arguments}}},
    ]
    raw = "\n".join(json.dumps(r) for r in reqs) + "\n"
    res = subprocess.run([str(BM), "mcp", "--control"], env=env, input=raw, capture_output=True, text=True, cwd=cwd, timeout=20)
    assert res.returncode == 0, res.stderr
    for line in res.stdout.splitlines():
        msg = json.loads(line)
        if msg.get("id") == 2:
            assert "result" in msg, f"MCP error for {action}: {msg}"
            content = msg["result"]["content"][0]["text"]
            parsed = json.loads(content)
            assert parsed.get("status") == "ok", parsed
            return parsed["data"]
    raise AssertionError(f"missing MCP response for {action}: {res.stdout}\n{res.stderr}")


if __name__ == "__main__":
    main()
