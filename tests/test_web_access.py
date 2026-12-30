"""Linux offline HTTP-01, TLS, renewal and destination desktop sign-in.

Set NODE_PATH to a local installation of playwright-core with Chromium.
No public requests, real domains, privileged ports or firewall changes.
"""
import ctypes
import json
import os
from pathlib import Path
import select
import socket
import ssl
import subprocess
import tempfile
import time
import urllib.request

from todo_web_acme import AcmeServer, BIN, free_port, make_ca, serialization
from test_phase1_web_auth import start_mock_oidc


def await_status(directory, predicate):
    # Register for atomic renames before reading, including during fast renewals.
    libc = ctypes.CDLL(None)
    fd = libc.inotify_init1(os.O_CLOEXEC)
    assert fd >= 0
    try:
        assert libc.inotify_add_watch(fd, os.fsencode(directory), 0x80) >= 0
        deadline = time.monotonic() + 20
        while True:
            try:
                status = json.loads((directory / "status.json").read_text())
            except FileNotFoundError:
                status = {}
            if predicate(status):
                return status
            if not select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
                raise AssertionError({slot: status.get(slot) for slot in ('ip_cert', 'fqdn_cert')})
            os.read(fd, 65536)
    finally:
        os.close(fd)


def run(tmp):
    web = tmp / "state/backmux/web"
    web.mkdir(parents=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith("BACKMUX_")}
    env.update(HOME=str(tmp), XDG_CONFIG_HOME=str(tmp / "config"),
               XDG_STATE_HOME=str(tmp / "state"), BACKMUX_STORE=str(web.parent))
    for key in ["DISPLAY", "WAYLAND_DISPLAY", "BROWSER"]:
        env.pop(key, None)
    key, ca = make_ca()
    root = str(tmp / "ca.pem")
    Path(root).write_bytes(ca.public_bytes(serialization.Encoding.PEM))
    h, s = free_port(), free_port()
    acme = AcmeServer(key, ca, h, root)
    idp, state = start_mock_oidc(acme.srv_cert_path, acme.srv_key_path)
    proc = None
    try:
        subprocess.run([BIN, "web", "oauth", "set", "--issuer", f"https://127.0.0.1:{state['port']}",
                        "--client-id", "backmux-test", "--allow-sub", "alice-allowed"],
                       env=env, check=True, capture_output=True)
        proc = subprocess.Popen([BIN, "web", "--http-addr", f"127.0.0.1:{h}",
                                 "--https-addr", f"127.0.0.1:{s}", "--external-https-port", "9443",
                                 "--acme-dir", f"https://127.0.0.1:{acme.port}/directory",
                                 "--acme-ca-cert", root, "--public-ip", "127.0.0.1",
                                 "--domain", "access.example.org", "--project", str(tmp)],
                                env=env, stdout=subprocess.DEVNULL)
        slots = ["fqdn_cert", "ip_cert"]

        def ready(st):
            return all(st.get(k, {}).get("last_result") == "ok" and st[k]["next_check_unix"] for k in slots)

        st = await_status(web, ready)
        cli = subprocess.check_output([BIN, "web", "status"], env=env, text=True)
        assert "desktop_sign_in=https://access.example.org:9443/api/auth/oauth/start" in cli
        assert "http01_public_port=80" in cli and "expires_unix" in cli
        assert acme.registrations == 1
        assert st["public_url"] == "https://access.example.org:9443"
        assert st["fqdn_cert"]["subjects"] == ["access.example.org"]
        assert st["ip_cert"]["subjects"] == ["127.0.0.1"]
        assert st["ip_cert"]["not_after_unix"] < st["fqdn_cert"]["not_after_unix"]
        assert {o["profile"] for o in acme.recorded_orders} == {"shortlived", None}
        with urllib.request.urlopen(f"http://127.0.0.1:{h}/.well-known/backmux-http01", timeout=4) as r:
            assert r.read() == b"Backmux HTTP-01"
        ctx = ssl.create_default_context(cafile=root)

        def serial(name):
            with socket.create_connection(("127.0.0.1", s), timeout=5) as sock:
                with ctx.wrap_socket(sock, server_hostname=name) as tls:
                    tls.sendall(f"GET /api/auth/methods HTTP/1.1\r\nHost: {name}:{s}\r\nConnection: close\r\n\r\n".encode())
                    assert tls.recv(4096).startswith(b"HTTP/1.1 200")
                    while tls.recv(4096):
                        pass
                    return tls.getpeercert()["serialNumber"]

        before = [serial(n) for n in ["access.example.org", "127.0.0.1"]]
        url = f"https://127.0.0.1:{s}"

        def renew():
            token = Path(st["operator_token_path"]).read_text().strip()
            req = urllib.request.Request(url + "/api/acme/renew", data=b"{}",
                                         headers={"Authorization": "Bearer " + token})
            with urllib.request.urlopen(req, context=ctx, timeout=5) as res:
                assert res.status == 200

        # Fail both HTTP-01 checks. The old certificates must remain usable.
        acme.block_validation = True
        renew()
        failed = await_status(web, lambda st: all(st[k]["last_error"] for k in slots))
        assert all("TCP 80" in failed[k]["last_error"] for k in slots)
        assert serial("127.0.0.1") == before[1]
        acme.block_validation = False
        cache = {p: p.read_bytes() for p in (web / "acme").glob("*.pem")}
        assert len(cache) == 4
        acme.expired = True
        renew()
        await_status(web, lambda st: all("expired" in (st[k]["last_error"] or "") for k in slots))
        assert all(path.read_bytes() == data for path, data in cache.items())
        assert serial("access.example.org") == before[0]
        acme.expired = False
        renew()
        await_status(web, ready)
        assert all(serial(n) != old for n, old in zip(["access.example.org", "127.0.0.1"], before))
        # Browser accepts this isolated fixture CA only for this disposable context.
        subprocess.run(["node", "-e", BROWSER, f"https://access.example.org:{s}"], check=True, timeout=35)
    finally:
        if proc:
            proc.terminate()
            proc.wait(timeout=8)
        idp.shutdown()
        idp.server_close()
        acme.stop()


BROWSER = r"""
const { chromium } = require('playwright-core');
(async () => {
 const browser = await chromium.launch({executablePath:process.env.CHROMIUM_BIN,
   args:['--host-resolver-rules=MAP access.example.org 127.0.0.1','--no-proxy-server']});
 try {
   const ctx = await browser.newContext({ignoreHTTPSErrors:true});
   const page = await ctx.newPage();
   const callback = page.waitForResponse(r => r.url().includes('/api/auth/oauth/callback?'));
   await page.goto(process.argv[1]+'/api/auth/oauth/start?return_to=/board');
   const r = await callback;
   if (![302,307].includes(r.status()) || !(await r.headerValue('set-cookie'))?.includes('backmux_todo_session=')) throw Error('OIDC callback failed');
   await page.waitForURL('**/board');
   const hello = await page.evaluate(() => new Promise((resolve,reject)=>{
      const ws=new WebSocket('wss://'+location.host+'/ws');
      ws.onmessage=e=>{resolve(JSON.parse(e.data).type);ws.close()};
      ws.onerror=()=>reject(Error('WSS failed'));
   }));
   if(hello!=='hello') throw Error('Missing WSS hello');
 } finally { await browser.close(); }
})().catch(e=>{console.error(e);process.exitCode=1});
"""

if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        run(Path(d))
    print("PASS mock ACME DNS/IP, blocked validation, renewal, Chromium OIDC and WSS")
