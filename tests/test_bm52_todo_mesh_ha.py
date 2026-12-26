#!/usr/bin/env python3
"""Automated 3-node (`wsl`, `mac`, `pi`) end-to-end HA verification for BM-52.

Exercises the real `backmux` CLI binary across 3 isolated stores sharing a
portable `.backmux/project.toml`, controllable mock SSH, and a real loopback
HTTPS/WSS `backmux web --self-signed` listener:
  1. Ed25519 SSH enrollment + `bmjoin1:` HTTPS invite enrollment + WSS/SSH ping
     + automatic `WSS -> SSH` failover when `backmux web` stops.
  2. 3-node voter cluster (`wsl`, `mac`, `pi`) + replica-forwarded `todo create`
     producing a single canonical `BM-1..BM-N` sequence with zero duplicates.
  3. Planned master migration `wsl (e=1) -> mac (e=2) -> wsl (e=3)`.
  4. Partition isolating `wsl` (`1/3`) while `{mac, pi}` (`2/3`) run competing
     promotions (one wins quorum, second is rejected by persisted single vote).
  5. Offline `CheckoutLease` work (`PendingCheckin` cap on `Done`/`Merging`),
     offline `DRAFT-*` creation, Master `unlock --force` (`lease_gen` bump),
     and reconnect `master reconcile` fencing stale edits into audit comment
     + `todo_fenced_runs` without clobbering live ticket state.
  6. `peer rotate` continuity, `peer revoke` immediate CRL rejection, and
     `todo master recover --from` SHA-256 hash-chain verification.
"""
import json
import os
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import textwrap
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BM = Path(os.environ.get("BACKMUX_TEST_BIN", str(ROOT / "backmux")))
PORTABLE_PROJECT_ID = "5274b1df-60da-49bb-a27b-03153a7e3652"


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def run_bm(env, *args, check=True, cwd=None, timeout=30):
    res = subprocess.run(
        [str(BM), *args],
        env=env,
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


def run_json(env, *args, cwd=None, check=True):
    res = run_bm(env, *args, cwd=cwd, check=check)
    data = json.loads(res.stdout) if res.stdout.strip().startswith("{") else {}
    return res.returncode, data, res.stderr


def init_project(path: Path):
    path.mkdir(parents=True, exist_ok=True)
    subprocess.run(["git", "init", "-q", str(path)], check=True)
    subprocess.run(["git", "-C", str(path), "config", "user.email", "t@example.com"], check=True)
    subprocess.run(["git", "-C", str(path), "config", "user.name", "Test"], check=True)
    (path / ".backmux").mkdir(exist_ok=True)
    (path / ".backmux" / "project.toml").write_text(
        f'id = "{PORTABLE_PROJECT_ID}"\nname = "Backmux-HA"\n'
    )
    (path / "README.md").write_text("ha\n")
    subprocess.run(["git", "-C", str(path), "add", "-A"], check=True)
    subprocess.run(["git", "-C", str(path), "commit", "-q", "-m", "init"], check=True)


def write_fake_ssh(bin_dir: Path):
    p = bin_dir / "ssh"
    p.write_text(textwrap.dedent("""\
        #!/usr/bin/env python3
        import json, os, shlex, subprocess, sys
        args = sys.argv[1:]
        if "--" in args:
            i = args.index("--")
            host, cmd = args[i + 1], args[i + 2]
        else:
            host, cmd = args[0], args[1]
        blocked = json.loads(os.environ.get("BM_BLOCKED", "[]"))
        src = os.environ.get("BM_NODE_ALIAS", "")
        if [src, host] in blocked or host in os.environ.get("BM_BLOCKED_HOSTS", "").split(","):
            sys.stderr.write(f"ssh partitioned: {src} -> {host}\\n")
            sys.exit(255)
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
        env["BM_NODE_ALIAS"] = host
        env.pop("BACKMUX_TODO_WORKSPACE", None)
        bm_bin = shlex.quote(os.environ["BM_BIN"])
        cmd = cmd.replace("exec 'backmux' ", f"exec {bm_bin} ")
        cmd = cmd.replace("exec backmux ", f"exec {bm_bin} ")
        rc = subprocess.run(["/bin/sh", "-c", cmd], env=env).returncode
        sys.exit(rc)
    """))
    p.chmod(0o755)


def node_db(state_dir: Path) -> Path:
    dbs = list((state_dir / "backmux" / "tasks").glob("*.sqlite"))
    assert len(dbs) == 1, f"expected 1 sqlite db in {state_dir}, got {dbs}"
    return dbs[0]


def make_node(root: Path, bin_dir: Path, alias: str):
    base = root / alias
    home, state, cfg, proj = base / "home", base / "state", base / "config", base / "proj"
    for d in (home, state, cfg):
        d.mkdir(parents=True, exist_ok=True)
    init_project(proj)
    env = os.environ.copy()
    env.update({
        "HOME": str(home),
        "BACKMUX_ACTOR_HOME": str(home),
        "XDG_STATE_HOME": str(state),
        "XDG_CONFIG_HOME": str(cfg),
        "BACKMUX_TEST_HELP_READER": "person",
        "PATH": f"{bin_dir}:{os.environ.get('PATH', '/usr/bin:/bin')}",
        "BM_BIN": str(BM),
        "BM_NODE_ALIAS": alias,
    })
    for k in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_STORE", "BACKMUX_TODO_WORKSPACE"):
        env.pop(k, None)
    return {"alias": alias, "home": home, "state": state, "cfg": cfg, "proj": proj, "env": env}


def wait_port(port: int, timeout: float = 10.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.5):
                return
        except OSError:
            time.sleep(0.1)
    raise AssertionError(f"web listener did not open port {port}")


def main():
    assert BM.is_file(), f"missing backmux binary at {BM}"
    tmp = Path(tempfile.mkdtemp(prefix="bm52-ha-"))
    web_proc = None
    try:
        bin_dir = tmp / "bin"
        bin_dir.mkdir()
        write_fake_ssh(bin_dir)

        wsl = make_node(tmp, bin_dir, "wsl")
        mac = make_node(tmp, bin_dir, "mac")
        pi = make_node(tmp, bin_dir, "pi")
        nodes = [wsl, mac, pi]
        ssh_map = {n["alias"]: {"home": str(n["home"]), "state": str(n["state"]), "config": str(n["cfg"])} for n in nodes}
        for n in nodes:
            n["env"]["BM_SSH_MAP"] = json.dumps(ssh_map)
            run_bm(n["env"], "peer", "alias", n["alias"], cwd=n["proj"])

        # 1. Start real HTTPS/WSS server on `mac`, enroll via SSH + bmjoin1: invite, verify ping & failover.
        mac_port = free_port()
        http_port = free_port()
        web_proc = subprocess.Popen(
            [
                str(BM), "web",
                "--http-addr", f"127.0.0.1:{http_port}",
                "--https-addr", f"127.0.0.1:{mac_port}",
                "--self-signed", "--no-http-redirect",
                "--project", str(mac["proj"]),
            ],
            env=mac["env"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        wait_port(mac_port)
        mac_url = f"https://127.0.0.1:{mac_port}"

        # Full-mesh SSH bootstrap so every node has a dialable reverse transport.
        run_bm(wsl["env"], "peer", "join", "--ssh", "mac", "--cwd", str(mac["proj"]), "--caps", "all", cwd=wsl["proj"])
        run_bm(wsl["env"], "peer", "join", "--ssh", "pi", "--cwd", str(pi["proj"]), "--caps", "all", cwd=wsl["proj"])
        run_bm(mac["env"], "peer", "join", "--ssh", "wsl", "--cwd", str(wsl["proj"]), "--caps", "all", cwd=mac["proj"])
        run_bm(mac["env"], "peer", "join", "--ssh", "pi", "--cwd", str(pi["proj"]), "--caps", "all", cwd=mac["proj"])
        run_bm(pi["env"], "peer", "join", "--ssh", "wsl", "--cwd", str(wsl["proj"]), "--caps", "all", cwd=pi["proj"])
        run_bm(pi["env"], "peer", "join", "--ssh", "mac", "--cwd", str(mac["proj"]), "--caps", "all", cwd=pi["proj"])

        # Invite bundle join (exercises real TLS + SPKI/LAN-CA + single-use invite token).
        _, inv, _ = run_json(mac["env"], "peer", "invite", "--url", mac_url, "--caps", "all", cwd=mac["proj"])
        bundle = inv["bundle"]
        assert bundle and bundle.startswith("bmjoin1:"), inv
        run_bm(wsl["env"], "peer", "join", "--token", bundle, cwd=wsl["proj"])
        # Record mac's wss_url on wsl via explicit update (join already sets it on trusted peer).
        _, ping_wss, _ = run_json(wsl["env"], "peer", "ping", "mac", "--transport", "wss", cwd=wsl["proj"])
        assert ping_wss["transport"] == "wss", ping_wss
        _, ping_ssh, _ = run_json(wsl["env"], "peer", "ping", "mac", "--transport", "ssh", cwd=wsl["proj"])
        assert ping_ssh["transport"] == "ssh", ping_ssh

        # Stop `mac` web server -> Auto dial fails over cleanly from WSS to SSH!
        web_proc.terminate()
        web_proc.wait(timeout=5)
        web_proc = None
        _, ping_auto, _ = run_json(wsl["env"], "peer", "ping", "mac", "--transport", "auto", cwd=wsl["proj"])
        assert ping_auto["transport"] == "ssh", ping_auto

        # 2. Configure 3-node todo cluster voters & verify single canonical BM-1, BM-2 sequence.
        run_bm(wsl["env"], "todo", "master", "voters", cwd=wsl["proj"])
        _, st_w, _ = run_json(wsl["env"], "api", "todo.master", '{"mode":"status"}', cwd=wsl["proj"])
        assert st_w["data"]["quorum_size"] == 2 and len(st_w["data"]["voters"]) == 3, st_w

        # Replica `mac` creates BM-1 via forwarding to master `wsl`.
        _, c1, _ = run_json(mac["env"], "api", "todo.create", '{"title":"HA ticket 1","priority":"high"}', cwd=mac["proj"])
        assert c1["data"]["issue"]["id"] == 1, c1
        _, c2, _ = run_json(pi["env"], "api", "todo.create", '{"title":"HA ticket 2"}', cwd=pi["proj"])
        assert c2["data"]["issue"]["id"] == 2, c2

        # 3. Planned master migration: wsl (e=1) -> mac (e=2) -> wsl (e=3).
        _, m2, _ = run_json(wsl["env"], "api", "todo.master", '{"mode":"set","peer":"mac"}', cwd=wsl["proj"])
        assert m2["data"]["epoch"] == 2 and m2["data"]["master_alias"] == "mac", m2
        _, m3, _ = run_json(mac["env"], "api", "todo.master", '{"mode":"set","peer":"wsl"}', cwd=mac["proj"])
        assert m3["data"]["epoch"] == 3 and m3["data"]["master_alias"] == "wsl", m3

        # 4. Partition `wsl` away from `{mac, pi}`, expire witness lease, fence old master, elect quorum!
        run_bm(mac["env"], "todo", "sync", "wsl", "--pull", cwd=mac["proj"])
        run_bm(pi["env"], "todo", "sync", "wsl", "--pull", cwd=pi["proj"])
        # Expire wsl witness lease so isolated old master must refuse writes.
        conn = sqlite3.connect(node_db(wsl["state"]))
        conn.execute("UPDATE todo_cluster_meta SET witness_lease_until_ms = 1")
        conn.commit()
        conn.close()
        wsl_iso = dict(wsl["env"], BM_BLOCKED_HOSTS="mac,pi")
        rc, fenced, _ = run_json(wsl_iso, "api", "todo.create", '{"title":"Split brain"}', cwd=wsl["proj"], check=False)
        assert rc != 0 or fenced.get("status") != "ok", fenced
        assert "master_fenced" in json.dumps(fenced), fenced

        mac_part = dict(mac["env"], BM_BLOCKED_HOSTS="wsl")
        _, promo, _ = run_json(mac_part, "api", "todo.master", '{"mode":"promote"}', cwd=mac["proj"])
        assert promo["data"]["epoch"] == 4 and promo["data"]["master_alias"] == "mac", promo

        # Simulate pi before seeing epoch 4 announcement: competing promotion MUST fail (already voted for mac).
        conn = sqlite3.connect(node_db(pi["state"]))
        conn.execute("UPDATE todo_cluster_meta SET epoch = 3")
        conn.commit()
        conn.close()
        pi_part = dict(pi["env"], BM_BLOCKED_HOSTS="wsl")
        rc, comp, _ = run_json(pi_part, "api", "todo.master", '{"mode":"promote"}', cwd=pi["proj"], check=False)
        assert rc != 0 or comp.get("status") != "ok", comp

        # Restore connectivity & bring `wsl` back cleanly via `recover --from mac`.
        _, rec, _ = run_json(wsl["env"], "api", "todo.master", '{"mode":"recover","peer":"mac"}', cwd=wsl["proj"])
        assert rec["data"]["epoch"] == 4 and rec["data"]["events_verified"] == 2, rec

        # 5. Offline CheckoutLease, PendingCheckin cap, DRAFT-*, unlock --force, and stale-write fencing.
        _, co, _ = run_json(wsl["env"], "api", "todo.checkout", '{"id":1}', cwd=wsl["proj"])
        assert co["data"]["lease_gen"] == 1, co
        wsl_off = dict(wsl["env"], BM_BLOCKED_HOSTS="mac,pi")
        _, dr, _ = run_json(wsl_off, "api", "todo.create", '{"title":"Offline draft"}', cwd=wsl["proj"])
        assert dr["data"]["draft"] is True and dr["data"]["identifier"].startswith("DRAFT-"), dr
        _, up, _ = run_json(wsl_off, "api", "todo.update", '{"id":1,"action":"state","state":"Done"}', cwd=wsl["proj"])
        assert up["data"]["state"] == "PendingCheckin" and up["data"]["capped_from_state"] == "Done", up

        # Master `mac` force-unlocks BM-1 (lease_gen 1 -> 2) while `wsl` is offline.
        _, ul, _ = run_json(mac["env"], "api", "todo.unlock", '{"id":1,"force":true}', cwd=mac["proj"])
        assert ul["data"]["lease_gen"] == 2, ul

        # Reconnect `wsl` and reconcile: draft becomes BM-3, stale BM-1 edit is fenced!
        _, recon, _ = run_json(wsl["env"], "api", "todo.master", '{"mode":"reconcile"}', cwd=wsl["proj"])
        assert recon["data"]["reconciled"] == 1 and recon["data"]["fenced"] == 1, recon
        _, show1, _ = run_json(mac["env"], "api", "todo.show", '{"id":1}', cwd=mac["proj"])
        assert show1["data"]["issue"]["state"] == "Todo", show1
        assert any("Fenced stale offline update" in c["body"] for c in show1["data"]["comments"]), show1

        # 6. Key rotation continuity & immediate CRL revocation.
        _, rot, _ = run_json(pi["env"], "peer", "rotate", cwd=pi["proj"])
        assert rot["key_epoch"] == 2, rot
        _, ping_rot, _ = run_json(pi["env"], "peer", "ping", "mac", "--transport", "ssh", cwd=pi["proj"])
        assert ping_rot["rtt_ms"] >= 0, ping_rot

        run_bm(mac["env"], "peer", "revoke", "pi", "--reason", "drill", cwd=mac["proj"])
        rc, _, err = run_json(pi["env"], "peer", "ping", "mac", "--transport", "ssh", cwd=pi["proj"], check=False)
        assert rc != 0, f"revoked peer should be rejected (got rc={rc}, err={err})"

        print("OK: test_bm52_todo_mesh_ha passed all 6 HA/mesh fault checks!")
    finally:
        if web_proc is not None:
            web_proc.terminate()
            try:
                web_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                web_proc.kill()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
