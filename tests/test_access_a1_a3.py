#!/usr/bin/env python3
"""End-to-end verification for Backmux Access A1 (#197), A2 (#84), and A3 (#198):
1. Strict RFC 5280 TLS (`ssl.VERIFY_X509_STRICT`) against `lan_ca.crt` (`SKI` + `AKI`).
2. A2 Listener Truth & Failure Matrix: occupied port (stopped & running), unavailable
   interface (`192.0.2.254`), stale `status.json`,
   direct `LoopbackAuto` local session vs relayed `PairedDevice`, and URL-only `Open`.
3. A3 LAN Discovery & 7-Word `SPAKE2+` Pairing Matrix: UDP discovery, disabled-discovery
   `--url` fallback, wrong 7-word phrase, fresh client `backmux web pair` loopback relay
   (HTTP + live `/ws/terminal/<id>` WebSocket round-trip + cross-origin CSRF block),
   trusted-HTTPS pairing using the browser JS client (`/pair` + `/spake2.js`), invitation reuse rejection,
   remembered reconnect, immediate revocation (HTTP + live WS closure + new WS upgrade), viewer token independence,
   and zero 7-word phrase leakage across all disk files and logs.
"""
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
from access_e2e_helpers import node_call, ws_handshake_and_probe
from urllib.request import HTTPCookieProcessor, HTTPSHandler, ProxyHandler, Request, build_opener


def pick_free_tcp_port(host="127.0.0.1"):
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind((host, 0))
        return s.getsockname()[1]


def pick_free_udp_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def make_env(base_dir: Path, name: str, disc_port: int) -> dict:
    root = base_dir / name
    env = os.environ.copy()
    for k in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_STORE"):
        env.pop(k, None)
    env["HOME"] = str(root / "home")
    env["XDG_STATE_HOME"] = str(root / "state")
    env["XDG_CONFIG_HOME"] = str(root / "config")
    env["BACKMUX_ACTOR_HOME"] = env["HOME"]
    env["BACKMUX_DISCOVERY_PORT"] = str(disc_port)
    for sub in ("home", "state", "config"):
        (root / sub).mkdir(parents=True, exist_ok=True)
    return env


def run_bm(bm: str, env: dict, *args, succeeds=True, cwd=None, input_text=None) -> subprocess.CompletedProcess:
    try:
        proc = subprocess.run(
            [bm, *args], env=env, cwd=cwd, input=input_text, text=True, capture_output=True, timeout=25,
        )
    except subprocess.TimeoutExpired:
        raise AssertionError("backmux command timed out") from None
    # Never echo pairing phrases, credentials, or invitation stdout in a failed assertion.
    if (proc.returncode == 0) != succeeds and "pair" not in args:
        print("command diagnostic:", args, proc.stdout, proc.stderr, flush=True)
    assert (proc.returncode == 0) == succeeds, f"backmux command failed (exit {proc.returncode})"
    return proc


def strict_ssl_context(ca_file: Path) -> ssl.SSLContext:
    ctx = ssl.create_default_context(cafile=str(ca_file))
    ctx.verify_flags |= ssl.VERIFY_X509_STRICT
    return ctx


def http_json(url: str, method="GET", payload=None, headers=None, ssl_ctx=None, opener=None):
    hdrs = {"Accept": "application/json"}
    if headers:
        hdrs.update(headers)
    data = None
    if payload is not None:
        data = json.dumps(payload).encode("utf-8")
        hdrs["Content-Type"] = "application/json"
    req = Request(url, data=data, headers=hdrs, method=method)
    if opener is None:
        handlers = [ProxyHandler({})]
        if ssl_ctx is not None:
            handlers.append(HTTPSHandler(context=ssl_ctx))
        opener = build_opener(*handlers)
    try:
        with opener.open(req, timeout=8) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            return resp.status, json.loads(raw) if raw.strip().startswith("{") else raw
    except Exception as exc:
        if hasattr(exc, "code") and hasattr(exc, "read"):
            raw = exc.read().decode("utf-8", errors="replace")
            try:
                return exc.code, json.loads(raw)
            except Exception:
                return exc.code, raw
        raise


def detect_non_loopback_ipv4():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        try:
            s.connect(("192.0.2.1", 80))
            ip = s.getsockname()[0]
            if ip and not ip.startswith("127.") and ip != "0.0.0.0":
                return ip
        except OSError:
            return None
    return None


def main():
    root = Path(__file__).resolve().parent.parent
    bm = str(Path(os.environ.get("BACKMUX_TEST_BIN", str(root / "backmux-test"))).resolve())
    tmp = Path(tempfile.mkdtemp(prefix="bm-access-a1a3-")).resolve()
    try:
        disc_port = pick_free_udp_port()
        srv_env = make_env(tmp, "server", disc_port)
        cli1_env = make_env(tmp, "client_fresh", disc_port)
        cli2_env = make_env(tmp, "client_reuse", disc_port)

        proj = tmp / "proj"
        proj.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=proj, check=True)
        subprocess.run(
            ["git", "-c", "user.name=T", "-c", "user.email=t@e.org", "commit", "-qm", "init", "--allow-empty"],
            cwd=proj,
            check=True,
        )

        srv_web_dir = Path(srv_env["XDG_STATE_HOME"]) / "backmux" / "web"
        srv_web_dir.mkdir(parents=True, exist_ok=True)
        recorded = dict(srv_env, BACKMUX_ID="recorded-pane")
        refused = run_bm(bm, recorded, "web", "pair", "invite", succeeds=False, cwd=proj)
        assert "recorded Backmux pane" in refused.stderr
        assert "phrase=" not in refused.stdout

        # --- PART 1: A2 Stale Status, Occupied Port, Unavailable Interface & Headless Open ---
        status_file = srv_web_dir / "status.json"
        status_file.write_text(json.dumps({"running": True, "pid": 999999, "http_addr": "127.0.0.1:8787"}))
        st_snap = json.loads(run_bm(bm, srv_env, "api", "web.status", cwd=proj).stdout)["data"]
        assert st_snap["running"] is False, "dead PID status.json must not report running"

        # Occupied port while stopped -> fails naming owning PID, stays stopped.
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as hold:
            hold.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            hold.bind(("127.0.0.1", 0))
            hold.listen(1)
            busy_port = hold.getsockname()[1]
            run_bm(
                bm,
                srv_env,
                "api",
                "web.control",
                json.dumps({"action": "configure", "mode": "http-only", "http_only_addr": f"127.0.0.1:{busy_port}"}),
                cwd=proj,
            )
            err = run_bm(bm, srv_env, "web", "start", succeeds=False, cwd=proj).stderr
            assert str(os.getpid()) in err or "already in use" in err, err
            assert not json.loads(run_bm(bm, srv_env, "api", "web.status", cwd=proj).stdout)["data"]["running"]

        # Unavailable interface (192.0.2.254 TEST-NET-1) -> clear EADDRNOTAVAIL failure.
        cfg_path = srv_web_dir / "config.json"
        cfg_path.write_text(
            json.dumps(
                {
                    "mode": "http-only",
                    "local_enabled": True,
                    "lan_addr": "192.0.2.254:8443",
                    "http_only_addr": "127.0.0.1:8443",
                }
            )
        )
        run_bm(bm, srv_env, "web", "pair", "invite", cwd=proj)
        unavail_err = run_bm(bm, srv_env, "web", "start", succeeds=False, cwd=proj).stderr
        assert "not assigned to any active network interface" in unavail_err, unavail_err

        # Start local loopback HTTP on custom non-8787 port: verify direct LoopbackAuto & headless Open URL.
        local_port = pick_free_tcp_port()
        run_bm(
            bm,
            srv_env,
            "api",
            "web.control",
            json.dumps({"action": "configure", "mode": "http-only", "http_only_addr": f"127.0.0.1:{local_port}"}),
            cwd=proj,
        )
        run_bm(bm, srv_env, "web", "start", cwd=proj)

        # Direct browser visit to http://127.0.0.1:<local_port>/ requires ZERO token paste (LoopbackAuto).
        cookie_opener = build_opener(ProxyHandler({}), HTTPCookieProcessor())
        code0, html0 = http_json(f"http://127.0.0.1:{local_port}/", headers={"Accept": "text/html"}, opener=cookie_opener)
        assert code0 == 200 and "Backmux Terminal" in html0
        code_s, sess_local = http_json(f"http://127.0.0.1:{local_port}/api/auth/session", opener=cookie_opener)
        assert code_s == 200 and sess_local["authenticated"] is True
        assert sess_local["auth_origin"] == "loopback-auto", "expected direct loopback provenance"

        # URL-only Open returns the actual bound non-8787 URL without launching a browser.
        headless_env = srv_env.copy()
        headless_env["BROWSER"] = "/usr/bin/false"
        open_res = json.loads(
            run_bm(bm, headless_env, "api", "web.open", '{"start":false,"launch":false}', cwd=proj).stdout
        )["data"]
        assert open_res["url"] == f"http://127.0.0.1:{local_port}", open_res
        assert "8787" not in open_res["url"] or local_port == 8787

        # Occupied target port while running: restart preflight retains the live listener.
        lan_ip = detect_non_loopback_ipv4()
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as blocker:
            blocker.bind(("127.0.0.1", 0))
            blocker.listen(1)
            blocked_port = blocker.getsockname()[1]
            cfg_before = cfg_path.read_text()
            cfg_path.write_text(json.dumps({
                "mode": "http-only", "local_enabled": True,
                "http_only_addr": f"127.0.0.1:{blocked_port}",
            }))
            failure = run_bm(bm, srv_env, "web", "restart", succeeds=False, cwd=proj).stderr
            assert "already" in failure or "Failed to bind" in failure, failure
            assert http_json(f"http://127.0.0.1:{local_port}/healthz")[0] == 200
            snapshot = json.loads(run_bm(bm, srv_env, "api", "web.status", cwd=proj).stdout)["data"]
            assert snapshot["running"] is True
            cfg_path.write_text(cfg_before)
        # Transactional post-stop Apply rollback is covered by manage_tx Rust tests.

        print("PASS: stale status, occupied ports, unavailable interface, loopback session, bound Open URL", flush=True)

        # --- PART 2: Switch to LAN HTTPS + Verify Strict RFC 5280 SKI/AKI TLS ---
        https_port = pick_free_tcp_port()
        inv1_out = run_bm(bm, srv_env, "web", "pair", "invite", cwd=proj).stdout
        phrase1 = [l.split("=", 1)[1].strip() for l in inv1_out.splitlines() if l.startswith("phrase=")][0]
        assert len(phrase1.split()) == 7, "invitation must contain seven words"

        cfg_path.write_text(
            json.dumps(
                {
                    "mode": "http-only",
                    "local_enabled": True,
                    "lan_addr": f"0.0.0.0:{https_port}",
                    "http_only_addr": f"127.0.0.1:{https_port}",
                    "lan_discovery": True,
                    "advertise_name": "Quartz Studio Host",
                }
            )
        )
        run_bm(bm, srv_env, "web", "restart", cwd=proj)
        strict_ctx = strict_ssl_context(srv_web_dir / "lan_ca.crt")

        # Strict OpenSSL 3.x / Python VERIFY_X509_STRICT handshake must pass!
        code_h, health = http_json(f"https://127.0.0.1:{https_port}/healthz", ssl_ctx=strict_ctx)
        assert code_h == 200 and health["ok"] is True and health["tls"] is True, health
        if lan_ip:
            code_lh, lhealth = http_json(f"https://{lan_ip}:{https_port}/healthz", ssl_ctx=strict_ctx)
            assert code_lh == 200 and lhealth["ok"] is True, lhealth

        print(f"PASS: ssl.create_default_context(cafile=...) + VERIFY_X509_STRICT ({ssl.OPENSSL_VERSION})", flush=True)

        # --- PART 3: A3 UDP LAN Discovery + Fresh Desktop Helper Pairing (SPAKE2+ SPKI Bound) ---
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as usock:
            usock.settimeout(3.0)
            usock.sendto(json.dumps({"magic": "BM_DISCOVER_V1"}).encode(), ("127.0.0.1", disc_port))
            pkt, _ = usock.recvfrom(2048)
            pkt_txt = pkt.decode("utf-8")
            assert phrase1 not in pkt_txt, "7-word phrase must never appear in UDP discovery!"
            disc = json.loads(pkt_txt)
            assert disc["friendly_name"] == "Quartz Studio Host", disc
            assert disc["https_port"] == https_port and disc["pairing_open"] is True, disc

        # Wrong 7-word phrase from completely fresh client store -> fails cleanly!
        wrong_words = "acorn acorn acorn acorn acorn acorn acorn"
        if wrong_words == phrase1:
            wrong_words = "agate agate agate agate agate agate agate"
        bad_pair = run_bm(
            bm,
            cli1_env,
            "web",
            "pair",
            "--pair-only",
            succeeds=False,
            cwd=proj,
            input_text=wrong_words + "\n",
        )
        assert "Incorrect 7-word pairing phrase" in bad_pair.stderr, bad_pair.stderr

        # Fresh client pairs using UDP discovery (no --url, no pre-copied CA or token!) and starts loopback relay.
        ready_file = tmp / "relay1.json"
        relay_result = run_bm(
            bm, cli1_env, "web", "pair", "--name", "Fresh MacBook",
            "--no-open", "--ready-file", str(ready_file), cwd=proj, input_text=phrase1 + "\n",
        )
        relay_url = next(
            line.split("=", 1)[1].strip() for line in relay_result.stdout.splitlines()
            if line.startswith("local_relay_url=")
        )
        relay_meta = json.loads(ready_file.read_text())
        assert relay_meta["route_used"] == "desktop-helper-loopback", relay_meta
        dev1_id = relay_meta["device_id"]
        relay_process_id = relay_meta["process_id"]
        # The initiating CLI has exited; a fresh client still reaches the managed relay.
        repeated_ready = tmp / "relay-reused.json"
        run_bm(bm, cli1_env, "web", "pair", "--reconnect", "Quartz Studio Host", "--no-open",
               "--listen", relay_url.removeprefix("http://"),
               "--ready-file", str(repeated_ready), cwd=proj)
        repeated = json.loads(repeated_ready.read_text())
        assert repeated["process_id"] == relay_process_id, "reconnect duplicated the managed relay"
        assert repeated["local_relay_url"] == relay_url
        relay_port = int(relay_url.rsplit(":", 1)[1])

        # Verify relayed session distinguishes AuthOrigin::PairedDevice ("paired-device") from "loopback-auto"!
        c_rs, relay_sess = http_json(f"{relay_url}/api/auth/session")
        assert c_rs == 200 and relay_sess["authenticated"] is True, "relay session was not authenticated"
        assert relay_sess["auth_origin"] == "paired-device", "expected paired device provenance"

        # Cross-origin CSRF attempt against local loopback relay must be rejected with 403!
        c_csrf, _ = http_json(
            f"{relay_url}/api/terminals",
            method="POST",
            payload={},
            headers={"Origin": "https://evil.example"},
        )
        assert c_csrf == 403, f"expected 403 on cross-origin relay request, got {c_csrf}"

        # Spawn a real terminal session through the paired loopback relay and connect a live WebSocket!
        c_ct, created = http_json(f"{relay_url}/api/terminals", method="POST", payload={"name": "paired-sh"})
        assert c_ct == 200 and created["ok"] is True, created
        term_id = created["session_id"]
        ws_code = ws_handshake_and_probe("127.0.0.1", relay_port, f"/ws/terminal/{term_id}?view=pair1")
        assert ws_code == 101, f"expected 101 Switching Protocols over paired relay WS, got {ws_code}"

        print("PASS: UDP discovery, wrong phrase, fresh pairing, CSRF, terminal binary data and WS Ping/Pong", flush=True)

        # --- PART 4: Single-Use Invitation Reuse Must Fail ---
        reuse_err = run_bm(
            bm,
            cli2_env,
            "web",
            "pair",
            "--url",
            f"https://127.0.0.1:{https_port}",
            "--pair-only",
            succeeds=False,
            cwd=proj,
            input_text=phrase1 + "\n",
        ).stderr
        assert "already used" in reuse_err, reuse_err

        # --- PART 5: Direct Trusted-HTTPS Browser Pairing (/pair + /spake2.js) with Discovery Disabled ---
        inv2_out = run_bm(bm, srv_env, "web", "pair", "invite", cwd=proj).stdout
        phrase2 = [l.split("=", 1)[1].strip() for l in inv2_out.splitlines() if l.startswith("phrase=")][0]

        code_pp, pair_html = http_json(f"https://127.0.0.1:{https_port}/pair", ssl_ctx=strict_ctx)
        assert code_pp == 200 and "7-word pairing phrase" in pair_html
        code_js, spake_js = http_json(f"https://127.0.0.1:{https_port}/spake2.js", ssl_ctx=strict_ctx)
        assert code_js == 200 and "bmSpake2Client" in spake_js

        # Exercise the served JS client over trusted HTTPS (no browser UI claim).
        assert shutil.which("node"), "Node is required to verify the served browser client"
        js_file = tmp / "spake2.js"
        js_file.write_text(spake_js)
        origin = f"https://127.0.0.1:{https_port}"
        browser_opener = build_opener(ProxyHandler({}), HTTPSHandler(context=strict_ctx), HTTPCookieProcessor())
        c0, j0 = http_json(
            f"{origin}/api/pair/spake2/start",
            method="POST",
            payload={},
            headers={"Origin": origin},
            opener=browser_opener,
        )
        assert c0 == 200, j0
        st_js = node_call(js_file, "start", [phrase2, j0["salt_hex"], j0["pbkdf2_iters"]])
        c1, j1 = http_json(
            f"{origin}/api/pair/spake2/start",
            method="POST",
            payload={"share_p": st_js["share_p"]},
            headers={"Origin": origin},
            opener=browser_opener,
        )
        assert c1 == 200, j1
        bound = f"pair:{j1['challenge_id']}:{j1['tls_spki_sha256']}:direct-https-browser:Trusted Safari"
        fin_js = node_call(js_file, "finish", [
            st_js["w0"], st_js["w1"], st_js["x"], st_js["share_p"],
            j1["share_v"], j1["server_mac"], bound,
        ])
        c2, j2 = http_json(
            f"{origin}/api/pair/spake2/finish",
            method="POST",
            payload={
                "challenge_id": j1["challenge_id"],
                "device_name": "Trusted Safari",
                "route_used": "direct-https-browser",
                **fin_js,
            },
            headers={"Origin": origin},
            opener=browser_opener,
        )
        assert c2 == 200 and j2["ok"] is True and j2["route_used"] == "direct-https-browser", "browser client pairing failed"
        cs_b, b_sess = http_json(f"{origin}/api/auth/session", opener=browser_opener)
        assert cs_b == 200 and b_sess["auth_origin"] == "paired-device", "browser session provenance incorrect"

        # Disable discovery, restart, and pair a fresh store through explicit --url.
        disabled = json.loads(cfg_path.read_text())
        disabled["lan_discovery"] = False
        cfg_path.write_text(json.dumps(disabled))
        run_bm(bm, srv_env, "web", "restart", cwd=proj)
        inv3_out = run_bm(bm, srv_env, "web", "pair", "invite", cwd=proj).stdout
        phrase3 = next(line.split("=", 1)[1].strip() for line in inv3_out.splitlines() if line.startswith("phrase="))
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.settimeout(0.3)
            probe.sendto(b'{"magic":"BM_DISCOVER_V1"}', ("127.0.0.1", disc_port))
            try:
                probe.recvfrom(2048)
                raise AssertionError("disabled discovery still answered")
            except socket.timeout:
                pass
        fallback = json.loads(run_bm(
            bm, cli2_env, "web", "pair", "--url", f"https://127.0.0.1:{https_port}",
            "--pair-only", "--json", cwd=proj, input_text=phrase3 + "\n",
        ).stdout)
        assert fallback["ok"] is True and fallback["route_used"] == "desktop-helper-loopback"

        print("PASS: invitation reuse rejection, browser JS client over trusted HTTPS, discovery-disabled --url fallback", flush=True)

        # --- PART 6: Remembered Reconnect (No New Phrase) ---
        run_bm(bm, cli1_env, "stop", relay_process_id, cwd=proj)

        rec_out = json.loads(
            run_bm(bm, cli1_env, "web", "pair", "--reconnect", "--pair-only", "--json", cwd=proj).stdout
        )
        assert rec_out["ok"] is True and rec_out["device_id"] == dev1_id, rec_out

        # Reconnect, then verify revocation rejects HTTP and new WebSocket upgrades.
        relay2_ready = tmp / "relay2.json"
        run_bm(bm, cli1_env, "web", "pair", "--reconnect", "--no-open",
               "--ready-file", str(relay2_ready), cwd=proj)
        relay2_meta = json.loads(relay2_ready.read_text())
        relay2_url = relay2_meta["local_relay_url"]
        relay2_port = int(relay2_url.rsplit(":", 1)[1])
        assert http_json(f"{relay2_url}/api/terminals")[0] == 200

        # --- PART 7: Viewer Token Independence + Immediate Paired-Device Revocation ---
        viewer_tok = (srv_web_dir / "viewer.token").read_text().strip()
        assert viewer_tok
        ws_handshake_and_probe(
            "127.0.0.1", relay2_port, f"/ws/terminal/{term_id}?view=live-revoke",
            after_probe=lambda: run_bm(bm, srv_env, "web", "pair", "revoke", dev1_id, cwd=proj),
        )

        # Revoked device's HTTP relay, WS upgrade, and --reconnect must ALL fail immediately with 401!
        c_rev, _ = http_json(f"{relay2_url}/api/terminals")
        assert c_rev == 401, f"expected 401 after device revocation, got {c_rev}"
        ws_rev = ws_handshake_and_probe("127.0.0.1", relay2_port, f"/ws/terminal/{term_id}?view=rev")
        assert ws_rev == 401, f"expected 401 on WS upgrade after revocation, got {ws_rev}"
        rec_fail = run_bm(bm, cli1_env, "web", "pair", "--reconnect", "--pair-only", succeeds=False, cwd=proj).stderr
        assert "revoked" in rec_fail.lower() or "invalid" in rec_fail.lower(), rec_fail

        # Separate viewer invitation/token still works uninterrupted!
        c_vw, vw_res = http_json(
            f"https://127.0.0.1:{https_port}/api/terminals",
            headers={"Authorization": f"Bearer {viewer_tok}"},
            ssl_ctx=strict_ctx,
        )
        assert c_vw == 200 and vw_res["role"] == "viewer", vw_res

        print("PASS: managed relay lifecycle, remembered reconnect, revoked HTTP/live WS/new WS, independent viewer token", flush=True)

        # --- PART 8: Zero 7-Word Phrase Leakage Across All Persisted Files & Logs ---
        for p in tmp.rglob("*"):
            if p.is_file() and p.name != "spake2.js":
                content = p.read_text(errors="ignore")
                assert phrase1 not in content, f"7-word phrase1 leaked in {p}!"
                assert phrase2 not in content, f"7-word phrase2 leaked in {p}!"
                assert phrase3 not in content, f"7-word phrase3 leaked in {p}!"

        print("PASS: no invitation phrases persisted in isolated stores or logs", flush=True)
    finally:
        cleanup_errors = []
        original_error = sys.exc_info()[0] is not None
        if "cli1_env" in locals():
            stopped_relays = set()
            for metadata in ("relay_meta", "relay2_meta"):
                relay = locals().get(metadata)
                if relay and relay.get("process_id") not in stopped_relays:
                    stopped_relays.add(relay["process_id"])
                    stopped = subprocess.run(
                        [bm, "stop", str(relay["process_id"])], env=cli1_env,
                        capture_output=True, timeout=15,
                    )
                    if stopped.returncode:
                        cleanup_errors.append("could not stop managed relay")
        if "srv_env" in locals():
            if "term_id" in locals():
                killed = subprocess.run([bm, "kill", str(term_id)], env=srv_env, capture_output=True, timeout=10)
                if killed.returncode:
                    cleanup_errors.append("could not terminate test terminal")
            stopped = subprocess.run([bm, "web", "stop"], env=srv_env, capture_output=True, timeout=25)
            if stopped.returncode:
                cleanup_errors.append("could not stop test web service")
        shutil.rmtree(tmp, ignore_errors=True)
        if cleanup_errors:
            print("Cleanup failures: " + "; ".join(cleanup_errors), file=sys.stderr)
            if not original_error:
                raise AssertionError("Access test cleanup failed")
    print("test_access_a1_a3: PASS")


if __name__ == "__main__":
    main()
