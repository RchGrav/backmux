#!/usr/bin/env python3
"""End-to-end verification for Phase 1 4-Tier Web Auth:
1. Loopback Auth-Off bootstrap, DNS-rebinding Host check, Sec-Fetch-Site, CSRF,
   step-up fencing (mint-code, webauthn register, vault.*), and agent approval fence.
2. Fail-closed non-loopback bind refusal (plain HTTP and HTTPS without password).
3. RFC 9383 SPAKE2+ + ChaCha20-Poly1305 login via real Node execution of /spake2.js
   and per-IP rate limiting (429).
4. Persistent LAN Root CA (ca-export verifies leaf across restarts) and off-LAN
   403 gate on LAN-CA certs vs 200 on manual verified certs via PROXY protocol.
5. OIDC (PKCE S256 + ES256 JWKS + sub allowlist) + FIDO2 WebAuthn (ES256,
   signCount replay block, required-2fa) with SPAKE2+ break-glass backup.
"""
import base64
import datetime
import hashlib
import http.server
import ipaddress
import json
import os
import re
import shutil
import socket
import ssl
import struct
import subprocess
import tempfile
import threading
import time
import urllib.parse

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec, utils
from cryptography.x509.oid import NameOID

BIN = os.path.abspath(os.environ.get("BACKMUX_TEST_BIN", "./backmux"))


def b64u(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def b64u_dec(s: str) -> bytes:
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def raw_http(port, method, path, headers=None, body=None, tls_ca=None, proxy_v1=None):
    raw = socket.create_connection(("127.0.0.1", port), timeout=10)
    if proxy_v1:
        raw.sendall(proxy_v1.encode("ascii"))
    if tls_ca:
        ctx = ssl.create_default_context(cafile=tls_ca)
        sock = ctx.wrap_socket(raw, server_hostname="127.0.0.1")
    else:
        sock = raw
    hdrs = {"Host": f"127.0.0.1:{port}", "Connection": "close"}
    if headers:
        hdrs.update(headers)
    payload = body if isinstance(body, bytes) else (body.encode("utf-8") if body else b"")
    if payload and "Content-Length" not in hdrs:
        hdrs["Content-Length"] = str(len(payload))
    req = f"{method} {path} HTTP/1.1\r\n" + "".join(f"{k}: {v}\r\n" for k, v in hdrs.items()) + "\r\n"
    sock.sendall(req.encode("ascii") + payload)
    buf = b""
    while True:
        chunk = sock.recv(65536)
        if not chunk:
            break
        buf += chunk
    sock.close()
    head, _, data = buf.partition(b"\r\n\r\n")
    lines = head.decode("iso-8859-1").split("\r\n")
    status = int(lines[0].split(" ", 2)[1])
    resp_hdrs = {}
    set_cookies = []
    for line in lines[1:]:
        if ":" in line:
            k, v = line.split(":", 1)
            kl = k.strip().lower()
            vl = v.strip()
            resp_hdrs[kl] = vl
            if kl == "set-cookie":
                set_cookies.append(vl)
    resp_hdrs["set-cookies"] = set_cookies
    return status, resp_hdrs, data


def wait_up(port, tls_ca=None, proxy_v1=None, timeout=10):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            st, _, _ = raw_http(port, "GET", "/healthz", tls_ca=tls_ca, proxy_v1=proxy_v1)
            if st == 200:
                return
        except Exception:
            pass
        time.sleep(0.05)
    raise AssertionError(f"Server on port {port} did not become ready")


def cookie_kv(hdrs, name="backmux_todo_session"):
    for c in hdrs.get("set-cookies", []):
        kv = c.split(";", 1)[0]
        if kv.startswith(name + "="):
            return kv
    return None


def cbor_encode(obj) -> bytes:
    if isinstance(obj, int):
        if obj >= 0:
            return _cbor_head(0, obj)
        return _cbor_head(1, -1 - obj)
    if isinstance(obj, (bytes, bytearray)):
        return _cbor_head(2, len(obj)) + bytes(obj)
    if isinstance(obj, str):
        b = obj.encode("utf-8")
        return _cbor_head(3, len(b)) + b
    if isinstance(obj, list):
        return _cbor_head(4, len(obj)) + b"".join(cbor_encode(x) for x in obj)
    if isinstance(obj, dict):
        return _cbor_head(5, len(obj)) + b"".join(cbor_encode(k) + cbor_encode(v) for k, v in obj.items())
    raise TypeError(type(obj))


def _cbor_head(major: int, val: int) -> bytes:
    p = major << 5
    if val < 24:
        return bytes([p | val])
    if val < 256:
        return bytes([p | 24, val])
    if val < 65536:
        return bytes([p | 25]) + struct.pack("!H", val)
    return bytes([p | 26]) + struct.pack("!I", val)


def make_ca_and_leaf(tmp, name="manual"):
    now = datetime.datetime.now(datetime.timezone.utc)
    ca_key = ec.generate_private_key(ec.SECP256R1())
    ca_subj = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, f"Backmux Test CA {name}")])
    ca_cert = (
        x509.CertificateBuilder()
        .subject_name(ca_subj)
        .issuer_name(ca_subj)
        .public_key(ca_key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(days=30))
        .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
        .add_extension(
            x509.KeyUsage(
                digital_signature=True, content_commitment=False, key_encipherment=False,
                data_encipherment=False, key_agreement=False, key_cert_sign=True,
                crl_sign=True, encipher_only=False, decipher_only=False,
            ),
            critical=True,
        )
        .add_extension(x509.SubjectKeyIdentifier.from_public_key(ca_key.public_key()), critical=False)
        .sign(ca_key, hashes.SHA256())
    )
    leaf_key = ec.generate_private_key(ec.SECP256R1())
    leaf_cert = (
        x509.CertificateBuilder()
        .subject_name(x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "127.0.0.1")]))
        .issuer_name(ca_subj)
        .public_key(leaf_key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(days=5))
        .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
        .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(ca_key.public_key()), critical=False)
        .add_extension(
            x509.SubjectAlternativeName([
                x509.IPAddress(ipaddress.ip_address("127.0.0.1")),
                x509.DNSName("localhost"),
            ]),
            critical=False,
        )
        .sign(ca_key, hashes.SHA256())
    )
    ca_cp = os.path.join(tmp, f"{name}-ca.crt")
    cp = os.path.join(tmp, f"{name}-leaf.crt")
    kp = os.path.join(tmp, f"{name}-leaf.key")
    with open(ca_cp, "wb") as f:
        f.write(ca_cert.public_bytes(serialization.Encoding.PEM))
    with open(cp, "wb") as f:
        f.write(leaf_cert.public_bytes(serialization.Encoding.PEM))
    with open(kp, "wb") as f:
        f.write(leaf_key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    return ca_cp, cp, kp


def start_mock_oidc(cert_path, key_path):
    idp_key = ec.generate_private_key(ec.SECP256R1())
    pub = idp_key.public_key().public_numbers()
    jwk = {
        "kty": "EC",
        "crv": "P-256",
        "kid": "k1",
        "alg": "ES256",
        "use": "sig",
        "x": b64u(pub.x.to_bytes(32, "big")),
        "y": b64u(pub.y.to_bytes(32, "big")),
    }
    state = {"codes": {}, "next_sub": "alice-allowed", "port": 0}

    def sign_es256_jwt(claims):
        hdr = b64u(json.dumps({"alg": "ES256", "kid": "k1", "typ": "JWT"}).encode())
        pay = b64u(json.dumps(claims).encode())
        sig_der = idp_key.sign(f"{hdr}.{pay}".encode(), ec.ECDSA(hashes.SHA256()))
        r, s = utils.decode_dss_signature(sig_der)
        sig_raw = r.to_bytes(32, "big") + s.to_bytes(32, "big")
        return f"{hdr}.{pay}.{b64u(sig_raw)}"

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            pass

        def _json(self, code, obj):
            data = json.dumps(obj).encode()
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            u = urllib.parse.urlparse(self.path)
            base = f"https://127.0.0.1:{state['port']}"
            if u.path == "/.well-known/openid-configuration":
                return self._json(200, {
                    "issuer": base,
                    "authorization_endpoint": f"{base}/authorize",
                    "token_endpoint": f"{base}/token",
                    "jwks_uri": f"{base}/jwks",
                })
            if u.path == "/jwks":
                return self._json(200, {"keys": [jwk]})
            if u.path == "/authorize":
                qs = urllib.parse.parse_qs(u.query)
                code = f"code-{time.time_ns()}"
                state["codes"][code] = {
                    "client_id": qs["client_id"][0],
                    "nonce": qs["nonce"][0],
                    "challenge": qs["code_challenge"][0],
                    "sub": state["next_sub"],
                }
                redir = f"{qs['redirect_uri'][0]}?code={code}&state={qs['state'][0]}"
                self.send_response(302)
                self.send_header("Location", redir)
                self.end_headers()
                return
            self.send_response(404)
            self.end_headers()

        def do_POST(self):
            if self.path == "/token":
                ln = int(self.headers.get("Content-Length", "0"))
                form = urllib.parse.parse_qs(self.rfile.read(ln).decode())
                entry = state["codes"].pop(form["code"][0])
                got_chal = b64u(hashlib.sha256(form["code_verifier"][0].encode()).digest())
                assert got_chal == entry["challenge"], "PKCE S256 mismatch!"
                base = f"https://127.0.0.1:{state['port']}"
                now = int(time.time())
                jwt = sign_es256_jwt({
                    "iss": base,
                    "aud": entry["client_id"],
                    "sub": entry["sub"],
                    "nonce": entry["nonce"],
                    "exp": now + 300,
                })
                return self._json(200, {"access_token": "tok", "id_token": jwt})
            self.send_response(404)
            self.end_headers()

    httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    state["port"] = httpd.server_address[1]
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert_path, key_path)
    httpd.socket = ctx.wrap_socket(httpd.socket, server_side=True)
    th = threading.Thread(target=httpd.serve_forever, daemon=True)
    th.start()
    return httpd, state


def node_spake2_login(port, ca_path, js_path, password):
    st, _, raw = raw_http(port, "POST", "/api/auth/spake2/start", {"Content-Type": "application/json"}, "{}", tls_ca=ca_path)
    if st != 200:
        return st, {}, raw
    sj = json.loads(raw)
    script = (
        f"const js = ((m)=>{{(new Function('module','exports',require('fs').readFileSync({json.dumps(js_path)},'utf8')))(m,m.exports);return m.exports;}})({{exports:{{}}}});"
        f"console.log(JSON.stringify(js.start({json.dumps(password)},{json.dumps(sj['salt_hex'])},{sj['pbkdf2_iters']})));"
    )
    out = subprocess.check_output(["node", "-e", script], text=True)
    c1 = json.loads(out)
    st1, _, r1 = raw_http(
        port, "POST", "/api/auth/spake2/start", {"Content-Type": "application/json"},
        json.dumps({"share_p": c1["share_p"]}), tls_ca=ca_path,
    )
    if st1 != 200:
        return st1, {}, r1
    s1 = json.loads(r1)
    fscript = (
        f"const js = ((m)=>{{(new Function('module','exports',require('fs').readFileSync({json.dumps(js_path)},'utf8')))(m,m.exports);return m.exports;}})({{exports:{{}}}});"
        f"try {{ console.log(JSON.stringify(js.finish({json.dumps(c1['w0'])},{json.dumps(c1['w1'])},{json.dumps(c1['x'])},{json.dumps(c1['share_p'])},{json.dumps(s1['share_v'])},{json.dumps(s1['server_mac'])},{json.dumps(s1['challenge_id'])}))); }}"
        f"catch(e) {{ console.log(JSON.stringify({{err: e.message}})); }}"
    )
    fin = json.loads(subprocess.check_output(["node", "-e", fscript], text=True))
    if "err" in fin:
        # Submit bogus MAC so server records rate-limit failure too.
        return raw_http(
            port, "POST", "/api/auth/spake2/finish", {"Content-Type": "application/json"},
            json.dumps({"challenge_id": s1["challenge_id"], "client_mac": "00" * 32, "aead_nonce": "00" * 12, "aead_ct": "00" * 16}),
            tls_ca=ca_path,
        )
    return raw_http(
        port, "POST", "/api/auth/spake2/finish", {"Content-Type": "application/json"},
        json.dumps({"challenge_id": s1["challenge_id"], **fin}),
        tls_ca=ca_path,
    )


def main():
    tmp = tempfile.mkdtemp(prefix="bm-phase1-auth-")
    proc = None
    oidc_srv = None
    try:
        proj = os.path.join(tmp, "proj")
        os.makedirs(proj)
        subprocess.run(["git", "init", "-q"], cwd=proj, check=True)
        env = dict(os.environ, HOME=tmp, XDG_STATE_HOME=os.path.join(tmp, "state"), XDG_CONFIG_HOME=os.path.join(tmp, "cfg"))
        store = os.path.join(tmp, "state", "backmux")

        # --- Gate 1: Loopback Auth-Off + Browser Fencing + Step-Up + Agent Fence ---
        p1 = free_port()
        proc = subprocess.Popen([BIN, "web", "--http-only", f"127.0.0.1:{p1}", "--project", proj], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        wait_up(p1)

        # DNS rebinding rejected (403)
        st, _, _ = raw_http(p1, "GET", "/", {"Host": f"evil.example:{p1}", "Accept": "text/html"})
        assert st == 403, f"expected 403 DNS rebind, got {st}"
        # Cross-site fetch does NOT mint cookie
        st, hdrs, _ = raw_http(p1, "GET", "/", {"Accept": "text/html", "Sec-Fetch-Site": "cross-site", "Sec-Fetch-Mode": "navigate"})
        assert cookie_kv(hdrs) is None, "cross-site must not bootstrap loopback cookie"
        # Forwarding headers on loopback listener must NEVER mint LoopbackAuto cookie!
        for fh in [
            {"X-Forwarded-For": "203.0.113.9"},
            {"X-Forwarded-For": "127.0.0.1"},
            {"Forwarded": "for=203.0.113.9"},
            {"X-Real-IP": "203.0.113.9"},
            {"X-Forwarded-Host": "127.0.0.1"},
        ]:
            h = {"Accept": "text/html", "Sec-Fetch-Site": "none", "Sec-Fetch-Mode": "navigate", **fh}
            st, hdrs, _ = raw_http(p1, "GET", "/board", h)
            assert cookie_kv(hdrs) is None, f"forwarding header {fh} must block LoopbackAuto"
        # Normal browser navigation auto-bootstraps LoopbackAuto
        st, hdrs, _ = raw_http(p1, "GET", "/board", {"Accept": "text/html", "Sec-Fetch-Site": "none", "Sec-Fetch-Mode": "navigate"})
        assert st == 200
        lo_cookie = cookie_kv(hdrs)
        assert lo_cookie, f"expected loopback bootstrap cookie, got {hdrs}"
        st, _, raw = raw_http(p1, "GET", "/api/auth/session", {"Cookie": lo_cookie})
        sess = json.loads(raw)
        assert sess["authenticated"] and sess["auth_origin"] == "loopback-auto" and sess["csrf_token"]
        csrf = sess["csrf_token"]
        # Missing CSRF rejected (403); valid CSRF succeeds (200)
        st, _, _ = raw_http(p1, "POST", "/api/action", {"Cookie": lo_cookie, "Content-Type": "application/json"}, json.dumps({"action": "todo.status"}))
        assert st == 403, f"expected 403 missing CSRF, got {st}"
        st, _, _ = raw_http(p1, "POST", "/api/action", {"Cookie": lo_cookie, "X-Backmux-Csrf": csrf, "Content-Type": "application/json"}, json.dumps({"action": "todo.status"}))
        assert st == 200, f"expected 200 with CSRF, got {st}"
        # Cross-origin rejected (403)
        st, _, _ = raw_http(p1, "POST", "/api/action", {"Cookie": lo_cookie, "X-Backmux-Csrf": csrf, "Origin": "https://evil.example", "Content-Type": "application/json"}, json.dumps({"action": "todo.status"}))
        assert st == 403
        # Step-up fencing on LoopbackAuto
        for path in ["/api/auth/mint-code", "/api/auth/webauthn/register/start"]:
            st, _, _ = raw_http(p1, "POST", path, {"Cookie": lo_cookie, "X-Backmux-Csrf": csrf, "Content-Type": "application/json"}, "{}")
            assert st == 403, f"expected 403 step-up on {path}, got {st}"
        st, _, _ = raw_http(p1, "POST", "/api/action", {"Cookie": lo_cookie, "X-Backmux-Csrf": csrf, "Content-Type": "application/json"}, json.dumps({"action": "vault.list"}))
        assert st == 403, f"expected 403 step-up on vault.list, got {st}"
        # Agent approval fence
        st, _, _ = raw_http(p1, "POST", "/api/action", {"Cookie": lo_cookie, "X-Backmux-Csrf": csrf, "X-Backmux-Agent": "1", "Content-Type": "application/json"}, json.dumps({"action": "issue.update", "arguments": {"id": 1, "action": "approve"}}))
        assert st == 403, f"expected 403 agent approve fence, got {st}"
        proc.terminate(); proc.wait(timeout=5); proc = None

        # --- Gate 2: Fail-Closed Non-Loopback Bind & Proxy Prerequisites ---
        r_plain = subprocess.run([BIN, "web", "--http-only", f"0.0.0.0:{free_port()}", "--project", proj], env=env, capture_output=True, text=True)
        assert r_plain.returncode != 0, "must refuse non-loopback --http-only"
        r_nopw = subprocess.run([BIN, "web", "--https-addr", f"0.0.0.0:{free_port()}", "--self-signed", "--project", proj], env=env, capture_output=True, text=True)
        assert r_nopw.returncode != 0, "must refuse non-loopback HTTPS without password"
        r_pp_no_trust = subprocess.run([BIN, "web", "--proxy-http", f"127.0.0.1:{free_port()}", "--proxy-protocol", "--project", proj], env=env, capture_output=True, text=True)
        assert r_pp_no_trust.returncode != 0, "must refuse --proxy-protocol without --trusted-proxy"
        r_pp_no_auth = subprocess.run([BIN, "web", "--proxy-http", f"127.0.0.1:{free_port()}", "--proxy-protocol", "--trusted-proxy", "127.0.0.1", "--project", proj], env=env, capture_output=True, text=True)
        assert r_pp_no_auth.returncode != 0, "must refuse proxy mode without auth configured"

        # --- Gate 3 & 4: SPAKE2+ Password, Persistent LAN CA, & Off-LAN Gate ---
        pw = "correct-phase1-horse!"
        subprocess.run([BIN, "web", "password"], input=pw + "\n", env=env, check=True, text=True, capture_output=True)
        cfg_path = os.path.join(store, "web", "auth_config.json")
        assert (os.stat(cfg_path).st_mode & 0o777) == 0o600
        assert pw not in open(cfg_path).read(), "plaintext password must never be stored"

        ca_path = os.path.join(tmp, "exported-lan-ca.crt")
        subprocess.run([BIN, "web", "ca-export", "-o", ca_path], env=env, check=True, capture_output=True)
        ca_bytes_1 = open(ca_path, "rb").read()

        p_tls = free_port()
        proc = subprocess.Popen([BIN, "web", "--https-addr", f"0.0.0.0:{p_tls}", "--self-signed", "--proxy-protocol", "--trusted-proxy", "127.0.0.1", "--project", proj], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        wait_up(p_tls, tls_ca=ca_path, proxy_v1=f"PROXY TCP4 127.0.0.1 127.0.0.1 55550 {p_tls}\r\n")

        # LAN IP allowed on LAN CA; public IP rejected 403 on LAN CA.
        st_lan, _, _ = raw_http(p_tls, "GET", "/healthz", tls_ca=ca_path, proxy_v1=f"PROXY TCP4 192.168.72.91 127.0.0.1 55555 {p_tls}\r\n")
        assert st_lan == 200, f"expected 200 LAN IP, got {st_lan}"
        st_pub, _, _ = raw_http(p_tls, "GET", "/healthz", tls_ca=ca_path, proxy_v1=f"PROXY TCP4 203.0.113.5 127.0.0.1 55555 {p_tls}\r\n")
        assert st_pub == 403, f"expected 403 off-LAN on LAN CA, got {st_pub}"
        # Forged X-Forwarded-For & malformed X-Forwarded-For checks from trusted proxy:
        st_bad_xff, _, _ = raw_http(p_tls, "GET", "/healthz", {"X-Forwarded-For": "not-an-ip, 127.0.0.1"}, tls_ca=ca_path, proxy_v1=f"PROXY TCP4 127.0.0.1 127.0.0.1 55555 {p_tls}\r\n")
        assert st_bad_xff == 403, f"expected 403 malformed XFF, got {st_bad_xff}"
        st_forg_xff, h_forg, _ = raw_http(p_tls, "GET", "/board", {"Accept": "text/html", "X-Forwarded-For": "127.0.0.1, 203.0.113.9"}, tls_ca=ca_path, proxy_v1=f"PROXY TCP4 127.0.0.1 127.0.0.1 55555 {p_tls}\r\n")
        assert cookie_kv(h_forg) is None, "forged XFF must never bootstrap LoopbackAuto"

        # Fetch /spake2.js and run real Node SPAKE2+ handshake!
        _, _, js_bytes = raw_http(p_tls, "GET", "/spake2.js", tls_ca=ca_path, proxy_v1=f"PROXY TCP4 127.0.0.1 127.0.0.1 55556 {p_tls}\r\n")
        js_path = os.path.join(tmp, "spake2.js")
        open(js_path, "wb").write(js_bytes)

        # Correct password -> 200 + VerifiedOperator cookie capable of step-up mint-code!
        # Use fresh loopback server without proxy-protocol for clean SPAKE2+ & WebAuthn & OIDC tests.
        proc.terminate(); proc.wait(timeout=5); proc = None

        # Verify LAN CA persists identically across restarts.
        subprocess.run([BIN, "web", "ca-export", "-o", ca_path], env=env, check=True, capture_output=True)
        assert open(ca_path, "rb").read() == ca_bytes_1, "LAN Root CA changed across restart!"

        # Manual cert allows off-LAN IP!
        man_ca_crt, man_crt, man_key = make_ca_and_leaf(tmp, "manual")
        p_man = free_port()
        proc = subprocess.Popen([BIN, "web", "--https-addr", f"127.0.0.1:{p_man}", "--tls-cert", man_crt, "--tls-key", man_key, "--proxy-protocol", "--trusted-proxy", "127.0.0.1", "--project", proj], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        wait_up(p_man, tls_ca=man_ca_crt, proxy_v1=f"PROXY TCP4 127.0.0.1 127.0.0.1 55550 {p_man}\r\n")
        st_pub_ok, _, _ = raw_http(p_man, "GET", "/healthz", tls_ca=man_ca_crt, proxy_v1=f"PROXY TCP4 203.0.113.5 127.0.0.1 55555 {p_man}\r\n")
        assert st_pub_ok == 200, f"expected 200 off-LAN with manual cert, got {st_pub_ok}"
        proc.terminate(); proc.wait(timeout=5); proc = None

        # Decoupled simultaneous Local + Proxy listeners: Local stays reachable by plain HTTP even with PROXY protocol on Proxy port!
        p_lo, p_prx = free_port(), free_port()
        proc = subprocess.Popen([BIN, "web", "--local-http", f"127.0.0.1:{p_lo}", "--proxy-http", f"127.0.0.1:{p_prx}", "--proxy-protocol", "--trusted-proxy", "127.0.0.1", "--project", proj], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        wait_up(p_lo)
        wait_up(p_prx, proxy_v1=f"PROXY TCP4 127.0.0.1 127.0.0.1 55550 {p_prx}\r\n")
        st_lo_ok, _, _ = raw_http(p_lo, "GET", "/healthz")
        assert st_lo_ok == 200
        st_prx_ok, h_prx, _ = raw_http(p_prx, "GET", "/board", {"Accept": "text/html"}, proxy_v1=f"PROXY TCP4 127.0.0.1 127.0.0.1 55550 {p_prx}\r\n")
        assert cookie_kv(h_prx) is None, "proxy listener must never auto-bootstrap LoopbackAuto"
        proc.terminate(); proc.wait(timeout=5); proc = None

        # --- Gate 5: SPAKE2+ + Rate Limit + OIDC (PKCE S256 + ES256) + WebAuthn ---
        oidc_ca_crt, oidc_crt, oidc_key = make_ca_and_leaf(tmp, "oidc")
        oidc_srv, oidc_state = start_mock_oidc(oidc_crt, oidc_key)
        oidc_iss = f"https://127.0.0.1:{oidc_state['port']}"
        subprocess.run([
            BIN, "web", "oauth", "set",
            "--issuer", oidc_iss,
            "--client-id", "backmux-test",
            "--allow-sub", "alice-allowed",
        ], env=env, check=True, capture_output=True)

        p_full = free_port()
        proc = subprocess.Popen([
            BIN, "web", "--https-addr", f"127.0.0.1:{p_full}", "--self-signed",
            "--acme-ca-cert", oidc_ca_crt, "--project", proj,
        ], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        wait_up(p_full, tls_ca=ca_path)

        # Wrong password -> 401; valid password -> 200 VerifiedOperator
        st_bad, _, _ = node_spake2_login(p_full, ca_path, js_path, "wrong-password-xx")
        assert st_bad == 401, f"expected 401 bad password, got {st_bad}"
        st_ok, h_ok, _ = node_spake2_login(p_full, ca_path, js_path, pw)
        assert st_ok == 200, f"expected 200 SPAKE2+ login, got {st_ok}"
        op_cookie = cookie_kv(h_ok)
        assert op_cookie
        st_mint, _, _ = raw_http(p_full, "POST", "/api/auth/mint-code", {"Cookie": op_cookie}, "{}", tls_ca=ca_path)
        assert st_mint == 200, f"VerifiedOperator SPAKE2+ session must pass step-up mint-code, got {st_mint}"

        # Register real ES256 WebAuthn passkey using VerifiedOperator session.
        st_rs, _, raw_rs = raw_http(p_full, "POST", "/api/auth/webauthn/register/start", {"Cookie": op_cookie, "Content-Type": "application/json"}, json.dumps({"label": "test-key"}), tls_ca=ca_path)
        assert st_rs == 200
        rs = json.loads(raw_rs)
        wa_key = ec.generate_private_key(ec.SECP256R1())
        pub = wa_key.public_key().public_numbers()
        cred_id = b"backmux-passkey-1"
        cose = cbor_encode({1: 2, 3: -7, -1: 1, -2: pub.x.to_bytes(32, "big"), -3: pub.y.to_bytes(32, "big")})
        rp_hash = hashlib.sha256(b"127.0.0.1").digest()
        auth_data_reg = rp_hash + bytes([0x41]) + struct.pack("!I", 0) + (b"\x00" * 16) + struct.pack("!H", len(cred_id)) + cred_id + cose
        att_obj = cbor_encode({"fmt": "none", "attStmt": {}, "authData": auth_data_reg})
        cd_reg = json.dumps({"type": "webauthn.create", "challenge": rs["challenge"], "origin": f"https://127.0.0.1:{p_full}"}).encode()
        st_rf, _, _ = raw_http(p_full, "POST", "/api/auth/webauthn/register/finish", {"Cookie": op_cookie, "Content-Type": "application/json"}, json.dumps({
            "challenge": rs["challenge"],
            "client_data_json": b64u(cd_reg),
            "attestation_object": b64u(att_obj),
            "label": "test-key",
        }), tls_ca=ca_path)
        assert st_rf == 200, f"WebAuthn registration failed: {st_rf}"

        def wa_login(counter: int):
            st_ls, _, r_ls = raw_http(p_full, "POST", "/api/auth/webauthn/login/start", tls_ca=ca_path)
            assert st_ls == 200
            ls = json.loads(r_ls)
            cd = json.dumps({"type": "webauthn.get", "challenge": ls["challenge"], "origin": f"https://127.0.0.1:{p_full}"}).encode()
            ad = rp_hash + bytes([0x01]) + struct.pack("!I", counter)
            sig = wa_key.sign(ad + hashlib.sha256(cd).digest(), ec.ECDSA(hashes.SHA256()))
            return raw_http(p_full, "POST", "/api/auth/webauthn/login/finish", {"Content-Type": "application/json"}, json.dumps({
                "challenge": ls["challenge"],
                "credential_id": b64u(cred_id),
                "client_data_json": b64u(cd),
                "authenticator_data": b64u(ad),
                "signature": b64u(sig),
            }), tls_ca=ca_path)

        st_w1, _, _ = wa_login(1)
        assert st_w1 == 200, f"WebAuthn login #1 failed: {st_w1}"
        st_rep, _, _ = wa_login(1)
        assert st_rep == 401, f"WebAuthn replay signCount must fail 401, got {st_rep}"

        # Test OIDC flow: allowed sub -> 302 with VerifiedOperator; disallowed -> 403.
        def run_oidc(sub):
            oidc_state["next_sub"] = sub
            st_o, h_o, _ = raw_http(p_full, "GET", "/api/auth/oauth/start?return_to=/board", tls_ca=ca_path)
            assert st_o in (302, 307), f"oauth start got {st_o}"
            oc = cookie_kv(h_o, "backmux_oauth_state")
            ctx = ssl.create_default_context(cafile=oidc_ca_crt)
            import urllib.request
            class NoRedir(urllib.request.HTTPRedirectHandler):
                def redirect_request(self, req, fp, code, msg, headers, newurl):
                    return None
            op = urllib.request.build_opener(urllib.request.HTTPSHandler(context=ctx), NoRedir)
            try:
                op.open(h_o["location"], timeout=5)
                raise AssertionError("expected redirect from IdP")
            except urllib.error.HTTPError as e:
                cb_url = urllib.parse.urlparse(e.headers["Location"])
            return raw_http(p_full, "GET", f"{cb_url.path}?{cb_url.query}", {"Cookie": oc}, tls_ca=ca_path)

        st_good, h_good, _ = run_oidc("alice-allowed")
        assert st_good in (302, 307) and h_good.get("location") == "/board" and cookie_kv(h_good)
        st_deny, _, _ = run_oidc("mallory-denied")
        assert st_deny == 403, f"expected 403 disallowed sub, got {st_deny}"

        # Enable required-2fa and restart: OIDC must gate behind PendingWebAuthn2fa, while SPAKE2+ break-glass still logs in!
        subprocess.run([BIN, "web", "passkey", "mode", "required-2fa"], env=env, check=True, capture_output=True)
        proc.terminate(); proc.wait(timeout=5); proc = None
        proc = subprocess.Popen([BIN, "web", "--https-addr", f"127.0.0.1:{p_full}", "--self-signed", "--acme-ca-cert", oidc_ca_crt, "--project", proj], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        wait_up(p_full, tls_ca=ca_path)
        st_2fa, h_2fa, _ = run_oidc("alice-allowed")
        assert st_2fa in (302, 307) and "2fa=1" in h_2fa.get("location", ""), h_2fa
        pend = cookie_kv(h_2fa)
        st_blk, _, _ = raw_http(p_full, "POST", "/api/action", {"Cookie": pend, "Content-Type": "application/json"}, json.dumps({"action": "todo.status"}), tls_ca=ca_path)
        assert st_blk == 401, f"Pending 2FA cookie must be rejected on /api/action, got {st_blk}"
        st_w2, _, _ = wa_login(2)
        assert st_w2 == 200
        # Break-glass SPAKE2+ password still works directly!
        st_bg, _, _ = node_spake2_login(p_full, ca_path, js_path, pw)
        assert st_bg == 200

        # Rate-limit check: 6 rapid wrong passwords -> 429
        codes = [node_spake2_login(p_full, ca_path, js_path, "bad-pass-rate!")[0] for _ in range(7)]
        assert 429 in codes, f"expected 429 rate limit, got {codes}"

        print("test_phase1_web_auth: PASS (loopback fence, fail-closed bind, SPAKE2+ Node interop, 429 rate limit, LAN CA persistence, off-LAN 403/200, OIDC ES256+PKCE, WebAuthn ES256+replay+2FA)")
    finally:
        if proc and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
        if oidc_srv:
            oidc_srv.shutdown()
            oidc_srv.server_close()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
