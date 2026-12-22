#!/usr/bin/env python3
"""BM-30 real CLI E2E test:
  1) backmux web --http-only acts as the Bomgar cord hub
  2) Operator registers cord session via POST /api/cord/register
  3) backmux holder run --ws ... --spool-dir ... --secret-env ... runs a real PTY
  4) Vault masking redacts secret before VT/recording/stream
  5) Hub tombstones the session -> holder receives CTRL_TOMBSTONE_REAP and exits cleanly
"""
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request


BIN = os.environ.get("BACKMUX_TEST_BIN", "./backmux-test")


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def http_json(url: str, method: str = "GET", token: str = "", body: dict | None = None):
    headers = {}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    data = None
    if body is not None:
        headers["Content-Type"] = "application/json"
        data = json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=5) as resp:
        return resp.status, json.loads(resp.read().decode())


def wait_for(fn, timeout: float = 10.0, desc: str = "condition"):
    deadline = time.monotonic() + timeout
    last_err = None
    while time.monotonic() < deadline:
        try:
            v = fn()
            if v:
                return v
        except Exception as e:
            last_err = e
        time.sleep(0.05)
    raise AssertionError(f"timed out waiting for {desc}: {last_err}")


def main() -> int:
    tmp = tempfile.mkdtemp(prefix="bm30_e2e_")
    web_proc = None
    holder_proc = None
    try:
        env = os.environ.copy()
        env["XDG_STATE_HOME"] = os.path.join(tmp, "state")
        env["HOME"] = os.path.join(tmp, "home")
        os.makedirs(env["XDG_STATE_HOME"], exist_ok=True)
        os.makedirs(env["HOME"], exist_ok=True)

        port = free_port()
        status_file = os.path.join(tmp, "web_status.json")
        web_proc = subprocess.Popen(
            [
                BIN, "web",
                "--http-only", f"127.0.0.1:{port}",
                "--project", tmp,
                "--status-file", status_file,
                "--print-token",
            ],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )

        # Wait for healthz and read operator token file.
        base = f"http://127.0.0.1:{port}"
        wait_for(lambda: http_json(f"{base}/healthz")[0] == 200, desc="web /healthz")
        op_tok_path = os.path.join(env["XDG_STATE_HOME"], "backmux", "web", "operator.token")
        wait_for(lambda: os.path.exists(op_tok_path), desc="operator.token")
        op_tok = open(op_tok_path).read().strip()

        # Register cord session.
        code, reg = http_json(
            f"{base}/api/cord/register",
            method="POST",
            token=op_tok,
            body={"session_id": "e2e-cord-1"},
        )
        assert code == 200 and reg["session_id"] == "e2e-cord-1"
        cord_tok = reg["token"]

        # Unauthenticated register must fail with 403.
        try:
            http_json(f"{base}/api/cord/register", method="POST", body={"session_id": "bad"})
            raise AssertionError("expected 403 on unauthenticated cord register")
        except urllib.error.HTTPError as e:
            assert e.code == 403, f"expected 403 got {e.code}"

        # Launch holder dialing outbound ws:// with Vault secret env & exit meta stamp.
        spool_dir = os.path.join(tmp, "spool")
        meta_out = os.path.join(tmp, "exit_meta.json")
        secret_val = "BM30_CLI_SECRET_123456789"
        h_env = env.copy()
        h_env["BM30_CORD_TOK"] = cord_tok
        h_env["BM30_SECRET_VAR"] = secret_val
        holder_proc = subprocess.Popen(
            [
                BIN, "holder", "run",
                "--ws", f"ws://127.0.0.1:{port}/ws/cord/e2e-cord-1?role=holder",
                "--token-env", "BM30_CORD_TOK",
                "--spool-dir", spool_dir,
                "--secret-env", "BM30_SECRET_VAR",
                "--meta-out", meta_out,
                "--session-id", "e2e-cord-1",
                "--codec", "stored",
                "--", "/bin/sh", "-c", f"echo READY={secret_val}; sleep 60",
            ],
            env=h_env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )

        # Wait until hub sees the holder connected.
        def is_connected():
            _, body = http_json(f"{base}/api/cord/list", token=op_tok)
            for c in body.get("cords", []):
                if c["session_id"] == "e2e-cord-1" and c["connected"]:
                    return c
            return None

        entry = wait_for(is_connected, desc="holder connected in /api/cord/list")
        assert entry["tombstoned"] is False

        # Tombstone the session -> holder MUST terminate child and write tombstoned=true.
        code, tomb = http_json(
            f"{base}/api/cord/e2e-cord-1/tombstone",
            method="POST",
            token=op_tok,
        )
        assert code == 200 and tomb["tombstoned"] is True and tomb["delivered"] is True

        rc = holder_proc.wait(timeout=10)
        assert rc == 143, f"expected exit 143 after tombstone reap, got {rc}"
        meta = json.loads(open(meta_out).read())
        assert meta["session_id"] == "e2e-cord-1"
        assert meta["tombstoned"] is True
        assert not os.path.exists(spool_dir), "spool dir must be removed on tombstone reap"

        # Inspect CLI check on a fresh local holder run.
        pinot_out = os.path.join(tmp, "local.pinot")
        res = subprocess.run(
            [
                BIN, "holder", "run",
                "--out", pinot_out,
                "--secret-env", "BM30_SECRET_VAR",
                "--", "/bin/sh", "-c", f"echo LOCAL={secret_val}",
            ],
            env=h_env,
            capture_output=True,
            text=True,
            timeout=10,
        )
        assert res.returncode == 0, res.stderr
        ins = subprocess.run([BIN, "holder", "inspect", pinot_out], env=env, capture_output=True, text=True)
        assert ins.returncode == 0 and "PINOT002" in ins.stdout, ins.stdout + ins.stderr
        chunks = os.listdir(pinot_out)
        assert len(chunks) == 1 and chunks[0].startswith("0_"), chunks
        for name in chunks:
            with open(os.path.join(pinot_out, name), "rb") as chunk:
                data = chunk.read()
                assert data.startswith(b"PNCH005") and data.endswith(b"PNBM")
                assert secret_val.encode() not in data, "secret leaked into recording!"

        print("test_bm30_pinot_holder: PASS")
        return 0
    finally:
        if holder_proc and holder_proc.poll() is None:
            holder_proc.terminate()
            try:
                holder_proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                holder_proc.kill()
        if web_proc and web_proc.poll() is None:
            web_proc.terminate()
            try:
                web_proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                web_proc.kill()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
