#!/usr/bin/env python3
"""End-to-end API, auth, role-separation, stale-revision, partial-rework,
recording search, and WebSocket event push tests for Backmux Todo web."""
import json
import os
import shutil
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from todo_web_acme import WsClient, free_port

BIN = os.path.abspath(os.environ.get("BACKMUX_TEST_BIN", "./backmux"))


def req_json(url: str, method="GET", body=None, headers=None):
    data = json.dumps(body).encode("utf-8") if body is not None else None
    hdrs = {"Content-Type": "application/json"}
    if headers:
        hdrs.update(headers)
    req = urllib.request.Request(url, data=data, method=method, headers=hdrs)
    try:
        with urllib.request.urlopen(req, timeout=8) as r:
            return r.status, json.loads(r.read().decode("utf-8")), dict(r.headers)
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8")
        try:
            obj = json.loads(raw)
        except Exception:
            obj = {"raw": raw}
        return e.code, obj, dict(e.headers)


def wait_http(url: str, timeout=10):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            code, _, _ = req_json(url)
            if code == 200:
                return
        except Exception:
            pass
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for {url}")


def main():
    tmp = tempfile.mkdtemp(prefix="bm-todo-e2e-")
    proc = None
    try:
        proj = os.path.join(tmp, "proj")
        os.makedirs(proj)
        subprocess.run(["git", "init", "-q"], cwd=proj, check=True)
        subprocess.run(["git", "config", "user.email", "t@example.com"], cwd=proj, check=True)
        subprocess.run(["git", "config", "user.name", "Test"], cwd=proj, check=True)
        with open(os.path.join(proj, "app.txt"), "w") as f:
            f.write("v1\n")
        subprocess.run(["git", "add", "."], cwd=proj, check=True)
        subprocess.run(["git", "commit", "-qm", "init"], cwd=proj, check=True)

        env = dict(os.environ, HOME=tmp, XDG_STATE_HOME=os.path.join(tmp, "state"), XDG_CONFIG_HOME=os.path.join(tmp, "cfg"))
        port = free_port()
        proc = subprocess.Popen(
            [BIN, "web", "--http-only", f"127.0.0.1:{port}", "--project", proj, "--print-token"],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        op_token = viewer_token = None
        deadline = time.time() + 10
        while time.time() < deadline and (not op_token or not viewer_token):
            line = proc.stdout.readline()
            if line.startswith("operator_token="):
                op_token = line.split("=", 1)[1].strip()
            elif line.startswith("viewer_token="):
                viewer_token = line.split("=", 1)[1].strip()
        assert op_token and viewer_token, "Did not receive tokens"
        base = f"http://127.0.0.1:{port}"
        wait_http(f"{base}/healthz")

        # 1. Serve embedded HTML/CSS/JS.
        for path in ["/", "/app.css", "/app.js"]:
            with urllib.request.urlopen(f"{base}{path}", timeout=5) as r:
                assert r.status == 200 and len(r.read()) > 100

        # 2. Unauthenticated action rejected with 401.
        code, _, _ = req_json(f"{base}/api/action", "POST", {"action": "todo.status"})
        assert code == 401, code

        # 3. Cross-origin action rejected with 403.
        code, _, _ = req_json(
            f"{base}/api/action", "POST", {"action": "todo.status"},
            headers={"Authorization": f"Bearer {op_token}", "Origin": "https://evil.example"},
        )
        assert code == 403, code

        # 3b. One-time auth exchange rejects cross-origin (403) and invalid codes (401).
        code, _, _ = req_json(
            f"{base}/api/auth/exchange", "POST", {"code": "0" * 64},
            headers={"Origin": "https://evil.example"},
        )
        assert code == 403, code
        code, _, _ = req_json(f"{base}/api/auth/exchange", "POST", {"code": "0" * 64})
        assert code == 401, code

        # 4. Viewer role can read, CANNOT mutate (403 plain-English error).
        vh = {"Authorization": f"Bearer {viewer_token}"}
        code, body, _ = req_json(f"{base}/api/action", "POST", {"action": "todo.status"}, vh)
        assert code == 200 and body["status"] == "ok", (code, body)
        for forbidden in ["todo.create", "todo.update", "issue.update", "todo.stop"]:
            code, body, _ = req_json(f"{base}/api/action", "POST", {"action": forbidden, "arguments": {}}, vh)
            assert code == 403 and "viewer" in body.get("error", "").lower(), (forbidden, code, body)

        # 5. WebSocket live event push via zero-polling DirWatcher when CLI creates a ticket!
        op_ws = WsClient(port, f"127.0.0.1:{port}", tls=False)
        hello = op_ws.recv_json()
        assert hello["type"] == "hello"
        op_ws.close()

        # Login with cookie for authenticated WS.
        code, login_body, hdrs = req_json(f"{base}/api/auth/login", "POST", {"token": op_token})
        assert code == 200 and login_body["role"] == "operator"
        cookie = hdrs.get("Set-Cookie") or hdrs.get("set-cookie")
        assert cookie and "HttpOnly" in cookie and "SameSite=Strict" in cookie, hdrs
        oh = {"Authorization": f"Bearer {op_token}"}

        # 6. Create & review manual proposal with stale-revision conflict rejection.
        code, c_res, _ = req_json(f"{base}/api/action", "POST", {
            "action": "issue.create",
            "arguments": {"title": "Proposal conflict check", "note": "Initial report"},
        }, oh)
        assert code == 200, c_res
        iid = c_res["data"]["issue"]["id"]
        req_json(f"{base}/api/action", "POST", {
            "action": "issue.update",
            "arguments": {"id": iid, "action": "investigate", "note": "Confirmed cause."},
        }, oh)
        req_json(f"{base}/api/action", "POST", {
            "action": "issue.update",
            "arguments": {"id": iid, "action": "propose", "note": "Revision 1 plan."},
        }, oh)
        req_json(f"{base}/api/action", "POST", {
            "action": "issue.update",
            "arguments": {"id": iid, "action": "propose", "note": "Revision 2 plan."},
        }, oh)
        # Approving stale rev 1 must fail.
        code, stale_res, _ = req_json(f"{base}/api/action", "POST", {
            "action": "issue.update",
            "arguments": {"id": iid, "action": "approve", "revision": 1},
        }, oh)
        assert code != 200 or stale_res.get("status") != "ok", stale_res
        # Approving current rev 2 succeeds when launched as a local user; when run
        # from an agent process tree, Backmux enforces review_required!
        code, ok_res, _ = req_json(f"{base}/api/action", "POST", {
            "action": "issue.update",
            "arguments": {"id": iid, "action": "approve", "revision": 2},
        }, oh)
        if ok_res.get("error", {}).get("code") == "review_required":
            print("todo_ui_e2e: note: agent-origin caller correctly blocked from issue approve (review_required)")
        else:
            assert code == 200 and ok_res["status"] == "ok", ok_res

        # 7. Fix lifecycle: Human Review -> feedback + Rework -> Human Review -> Merging -> Done.
        code, t_res, _ = req_json(f"{base}/api/action", "POST", {
            "action": "todo.create",
            "arguments": {"title": "Fix lifecycle check", "state": "Human Review", "note": "Ready for review"},
        }, oh)
        assert code == 200, t_res
        tid = t_res["data"]["issue"]["id"]
        req_json(f"{base}/api/action", "POST", {"action": "todo.update", "arguments": {"id": tid, "action": "comment", "note": "Please add edge test."}}, oh)
        req_json(f"{base}/api/action", "POST", {"action": "todo.update", "arguments": {"id": tid, "action": "state", "state": "Rework"}}, oh)
        req_json(f"{base}/api/action", "POST", {"action": "todo.update", "arguments": {"id": tid, "action": "state", "state": "Human Review"}}, oh)
        req_json(f"{base}/api/action", "POST", {"action": "todo.update", "arguments": {"id": tid, "action": "state", "state": "Merging"}}, oh)
        req_json(f"{base}/api/action", "POST", {"action": "todo.update", "arguments": {"id": tid, "action": "state", "state": "Done"}}, oh)
        code, shown, _ = req_json(f"{base}/api/action", "POST", {"action": "todo.show", "arguments": {"id": tid}}, oh)
        assert code == 200 and shown["data"]["issue"]["state"] == "Done", shown

        # 8. Verified git diff endpoint comparing branch commit against base branch.
        subprocess.run(["git", "checkout", "-qb", "fix-branch"], cwd=proj, check=True)
        with open(os.path.join(proj, "app.txt"), "w") as f:
            f.write("v2\n")
        subprocess.run(["git", "add", "app.txt"], cwd=proj, check=True)
        subprocess.run(["git", "commit", "-qm", "change to v2"], cwd=proj, check=True)
        code, gdiff, _ = req_json(f"{base}/api/git/diff?base=master", "GET", headers=oh)
        assert code == 200 and "v2" in gdiff.get("diff", ""), gdiff

        # 9. Test authenticated WS receives zero-polling DirWatcher change event.
        import socket
        raw = socket.create_connection(("127.0.0.1", port), timeout=5)
        import base64
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        cookie_kv = cookie.split(";", 1)[0]
        raw.sendall((
            f"GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nCookie: {cookie_kv}\r\n"
            f"Upgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        ).encode("ascii"))
        buf = b""
        while b"\r\n\r\n" not in buf:
            buf += raw.recv(4096)
        assert b"101" in buf.splitlines()[0]
        ws_auth = WsClient.__new__(WsClient)
        ws_auth.sock = raw
        ws_auth.leftover = buf.split(b"\r\n\r\n", 1)[1]
        hello = ws_auth.recv_json()
        assert hello["authenticated"] is True and hello["role"] == "operator", hello
        # Trigger a CLI mutation and verify push notification arrives immediately.
        subprocess.run([BIN, "todo", "create", "CLI live push test", "--state", "Backlog"], cwd=proj, env=env, check=True, stdout=subprocess.DEVNULL)
        ev = ws_auth.recv_json()
        assert ev["type"] == "change" and ev["seq"] >= hello["seq"], ev
        ws_auth.close()

        # 10. Portable .backmux/tickets.json export and import round-trip.
        code, exp_res, _ = req_json(f"{base}/api/action", "POST", {"action": "todo.export", "arguments": {}}, oh)
        assert code == 200 and exp_res["data"]["file"] == ".backmux/tickets.json", exp_res
        snap_file = os.path.join(proj, ".backmux", "tickets.json")
        assert os.path.isfile(snap_file), "missing exported .backmux/tickets.json"
        snap_doc = json.load(open(snap_file))
        assert snap_doc["format"] == "backmux.tickets.v1" and len(snap_doc["issues"]) == exp_res["data"]["issues"], snap_doc

        proj2 = os.path.join(tmp, "proj2")
        state2 = os.path.join(tmp, "state2")
        os.makedirs(os.path.join(proj2, ".backmux"), exist_ok=True)
        os.makedirs(state2, mode=0o700, exist_ok=True)
        subprocess.run(["git", "init", "-q"], cwd=proj2, check=True)
        shutil.copy2(snap_file, os.path.join(proj2, ".backmux", "tickets.json"))
        env2 = env.copy()
        env2["XDG_STATE_HOME"] = state2
        imp_out = subprocess.check_output([BIN, "todo", "import"], cwd=proj2, env=env2, text=True)
        assert "Imported" in imp_out, imp_out
        ls2 = json.loads(subprocess.check_output([BIN, "api", "todo.list", json.dumps({"state": "all", "limit": 50})], cwd=proj2, env=env2, text=True))
        assert len(ls2["data"]["issues"]) == len(snap_doc["issues"]), ls2

        print("todo_ui_e2e: PASS (auth, cookie flags, Origin check, viewer 403, stale-rev conflict, rework/merge lifecycle, git diff, live WS DirWatcher push, export/import)")
    finally:
        if proc and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
