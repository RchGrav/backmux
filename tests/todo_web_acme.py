#!/usr/bin/env python3
"""End-to-end ACME (RFC 8555 + RFC 8738 shortlived IP + RFC 9773 ARI),
dynamic SNI/IP TLS resolver, WebSocket, persistence, --http-only, and
PROXY protocol v1/v2 verification for `backmux web`."""
import base64
import datetime
import hashlib
import http.server
import ipaddress
import json
import os
import secrets
import select
import shutil
import socket
import ssl
import struct
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request
try:
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    from cryptography.x509.oid import NameOID
except ImportError:
    x509 = None

BIN = os.path.abspath(os.environ.get("BACKMUX_TEST_BIN", "./backmux"))


def b64u(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def b64u_dec(text: str) -> bytes:
    pad = "=" * (-len(text) % 4)
    return base64.urlsafe_b64decode(text + pad)


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def make_ca():
    if x509 is None:
        raise RuntimeError('todo_web_acme.py requires the Python cryptography package.')
    key = ec.generate_private_key(ec.SECP256R1())
    subj = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Backmux Test CA")])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (
        x509.CertificateBuilder()
        .subject_name(subj)
        .issuer_name(subj)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(days=30))
        .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
        .add_extension(
            x509.KeyUsage(
                digital_signature=True,
                content_commitment=False,
                key_encipherment=False,
                data_encipherment=False,
                key_agreement=False,
                key_cert_sign=True,
                crl_sign=True,
                encipher_only=False,
                decipher_only=False,
            ),
            critical=True,
        )
        .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False)
        .sign(key, hashes.SHA256())
    )
    return key, cert


def sign_leaf(ca_key, ca_cert, csr_der: bytes, hours: int):
    csr = x509.load_der_x509_csr(csr_der)
    now = datetime.datetime.now(datetime.timezone.utc)
    builder = (
        x509.CertificateBuilder()
        .subject_name(csr.subject)
        .issuer_name(ca_cert.subject)
        .public_key(csr.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(minutes=2))
        .not_valid_after(now + datetime.timedelta(hours=hours))
        .add_extension(
            x509.AuthorityKeyIdentifier.from_issuer_public_key(ca_key.public_key()),
            critical=False,
        )
    )
    for ext in csr.extensions:
        if isinstance(ext.value, x509.SubjectAlternativeName):
            builder = builder.add_extension(ext.value, critical=not bool(csr.subject.rdns))
    leaf = builder.sign(ca_key, hashes.SHA256())
    return leaf


class AcmeServer:
    def __init__(self, ca_key, ca_cert, http01_port: int, ca_cert_path: str):
        self.ca_key = ca_key
        self.ca_cert = ca_cert
        self.http01_port = http01_port
        self.lock = threading.Lock()
        self.orders = {}
        self.authz = {}
        self.challs = {}
        self.certs = {}
        self.registrations = 0
        self.recorded_orders = []
        self.ari_renew_now = False
        self.issued_serials = {"ip": [], "dns": []}

        parent = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, fmt, *args):
                pass

            def send_json(self, code, obj, extra_headers=None):
                data = json.dumps(obj).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Replay-Nonce", f"nonce-{time.time_ns()}")
                self.send_header("Content-Length", str(len(data)))
                if extra_headers:
                    for k, v in extra_headers.items():
                        self.send_header(k, v)
                self.end_headers()
                self.wfile.write(data)

            def read_jws_payload(self):
                length = int(self.headers.get("Content-Length", "0"))
                raw = self.rfile.read(length) if length else b"{}"
                env = json.loads(raw.decode("utf-8"))
                p = env.get("payload", "")
                if not p:
                    return None
                return json.loads(b64u_dec(p).decode("utf-8"))

            def base_url(self):
                return f"https://127.0.0.1:{parent.port}"

            def do_HEAD(self):
                self.send_response(200)
                self.send_header("Replay-Nonce", f"nonce-{time.time_ns()}")
                self.end_headers()

            def do_GET(self):
                if self.path == "/directory":
                    b = self.base_url()
                    return self.send_json(200, {
                        "newNonce": f"{b}/new-nonce",
                        "newAccount": f"{b}/new-acct",
                        "newOrder": f"{b}/new-order",
                        "renewalInfo": f"{b}/ari",
                        "meta": {"profiles": {"classic": "classic", "shortlived": "shortlived"}},
                    })
                if self.path.startswith("/ari/"):
                    now = datetime.datetime.now(datetime.timezone.utc)
                    if parent.ari_renew_now:
                        start = now - datetime.timedelta(minutes=5)
                        end = now + datetime.timedelta(minutes=5)
                    else:
                        start = now + datetime.timedelta(days=2)
                        end = now + datetime.timedelta(days=3)
                    return self.send_json(
                        200,
                        {"suggestedWindow": {"start": start.isoformat(), "end": end.isoformat()}},
                        {"Retry-After": "1"},
                    )
                self.send_response(404)
                self.end_headers()

            def do_POST(self):
                b = self.base_url()
                if self.path == "/new-acct":
                    with parent.lock:
                        parent.registrations += 1
                    self.read_jws_payload()
                    return self.send_json(201, {"status": "valid"}, {"Location": f"{b}/acct/1"})
                if self.path == "/new-order":
                    payload = self.read_jws_payload() or {}
                    oid = str(len(parent.orders) + 1)
                    profile = payload.get("profile")
                    identifiers = payload.get("identifiers", [])
                    with parent.lock:
                        parent.recorded_orders.append({"id": oid, "identifiers": identifiers, "profile": profile})
                        authz_urls = []
                        for idx, ident in enumerate(identifiers):
                            aid = f"{oid}-{idx}"
                            cid = f"{aid}-http"
                            token = f"tok-{aid}-{time.time_ns()}"
                            parent.challs[cid] = {"aid": aid, "oid": oid, "token": token, "ident": ident, "status": "pending"}
                            parent.authz[aid] = {
                                "identifier": ident,
                                "status": "pending",
                                "challenges": [{"type": "http-01", "url": f"{b}/chall/{cid}", "token": token, "status": "pending"}],
                            }
                            authz_urls.append(f"{b}/authz/{aid}")
                        parent.orders[oid] = {
                            "status": "pending",
                            "identifiers": identifiers,
                            "profile": profile,
                            "replaces": payload.get("replaces"),
                            "authorizations": authz_urls,
                            "finalize": f"{b}/order/{oid}/finalize",
                        }
                        if payload.get("replaces"):
                            order_obj = parent.orders[oid]
                        else:
                            order_obj = {k: v for k, v in parent.orders[oid].items() if k != "replaces"}
                    return self.send_json(201, order_obj, {"Location": f"{b}/order/{oid}"})
                if self.path.startswith("/authz/"):
                    self.read_jws_payload()
                    aid = self.path.split("/")[-1]
                    return self.send_json(200, parent.authz[aid])
                if self.path.startswith("/chall/"):
                    self.read_jws_payload()
                    cid = self.path.split("/")[-1]
                    ch = parent.challs[cid]
                    if getattr(parent, "block_validation", False):
                        return self.send_json(400, {"type": "urn:ietf:params:acme:error:connection",
                                                    "detail": "Public listener blocked"})
                    # Verify HTTP-01 challenge live against `backmux web`'s HTTP listener!
                    url = f"http://127.0.0.1:{parent.http01_port}/.well-known/acme-challenge/{ch['token']}"
                    with urllib.request.urlopen(url, timeout=5) as resp:
                        body = resp.read().decode("utf-8")
                    assert body.startswith(ch["token"] + "."), f"bad key_auth: {body}"
                    with parent.lock:
                        ch["status"] = "valid"
                        parent.authz[ch["aid"]]["status"] = "valid"
                        parent.authz[ch["aid"]]["challenges"][0]["status"] = "valid"
                        oid = ch["oid"]
                        all_ok = all(
                            parent.authz[u.split("/")[-1]]["status"] == "valid"
                            for u in parent.orders[oid]["authorizations"]
                        )
                        if all_ok:
                            parent.orders[oid]["status"] = "ready"
                    return self.send_json(200, {"type": "http-01", "url": f"{b}/chall/{cid}", "token": ch["token"], "status": "valid"})
                if self.path.startswith("/order/") and self.path.endswith("/finalize"):
                    payload = self.read_jws_payload() or {}
                    oid = self.path.split("/")[2]
                    csr_der = b64u_dec(payload["csr"])
                    with parent.lock:
                        order = parent.orders[oid]
                        is_ip = any(i["type"] == "ip" for i in order["identifiers"])
                        hours = 160 if is_ip else 2160
                        if getattr(parent, "expired", False):
                            hours = -1 / 60  # inside the two-minute backdate, already expired
                        leaf = sign_leaf(parent.ca_key, parent.ca_cert, csr_der, hours=hours)
                        parent.issued_serials["ip" if is_ip else "dns"].append(leaf.serial_number)
                        pem = leaf.public_bytes(serialization.Encoding.PEM) + parent.ca_cert.public_bytes(serialization.Encoding.PEM)
                        parent.certs[oid] = pem
                        order["status"] = "valid"
                        order["certificate"] = f"{b}/cert/{oid}"
                        resp_order = dict(order)
                        if not resp_order.get("replaces"):
                            resp_order.pop("replaces", None)
                    return self.send_json(200, resp_order)
                if self.path.startswith("/order/"):
                    self.read_jws_payload()
                    oid = self.path.split("/")[-1]
                    with parent.lock:
                        resp_order = dict(parent.orders[oid])
                        if not resp_order.get("replaces"):
                            resp_order.pop("replaces", None)
                    return self.send_json(200, resp_order)
                if self.path.startswith("/cert/"):
                    self.read_jws_payload()
                    oid = self.path.split("/")[-1]
                    pem = parent.certs[oid]
                    self.send_response(200)
                    self.send_header("Content-Type", "application/pem-certificate-chain")
                    self.send_header("Replay-Nonce", f"nonce-{time.time_ns()}")
                    self.send_header("Content-Length", str(len(pem)))
                    self.end_headers()
                    self.wfile.write(pem)
                    return
                self.send_response(404)
                self.end_headers()

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_address[1]
        # Give the ACME server a TLS cert signed by the same test CA.
        srv_key = ec.generate_private_key(ec.SECP256R1())
        now = datetime.datetime.now(datetime.timezone.utc)
        srv_cert = (
            x509.CertificateBuilder()
            .subject_name(x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "127.0.0.1")]))
            .issuer_name(ca_cert.subject)
            .public_key(srv_key.public_key())
            .serial_number(x509.random_serial_number())
            .not_valid_before(now - datetime.timedelta(minutes=5))
            .not_valid_after(now + datetime.timedelta(days=10))
            .add_extension(x509.SubjectAlternativeName([x509.IPAddress(ipaddress.ip_address("127.0.0.1"))]), critical=False)
            .sign(ca_key, hashes.SHA256())
        )
        self.srv_cert_path = ca_cert_path + ".srv.pem"
        self.srv_key_path = ca_cert_path + ".srv.key"
        with open(self.srv_cert_path, "wb") as f:
            f.write(srv_cert.public_bytes(serialization.Encoding.PEM))
        with open(self.srv_key_path, "wb") as f:
            f.write(srv_key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(self.srv_cert_path, self.srv_key_path)
        self.httpd.socket = ctx.wrap_socket(self.httpd.socket, server_side=True)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def stop(self):
        self.httpd.shutdown()
        self.httpd.server_close()


class WsClient:
    """Minimal stdlib RFC 6455 WebSocket client over TLS or plain TCP."""
    def __init__(self, port: int, host_header: str, ca_file: str = None, sni: str = None, tls: bool = True, proxy_header: bytes = None):
        raw = socket.create_connection(("127.0.0.1", port), timeout=5)
        if proxy_header:
            raw.sendall(proxy_header)
        if tls:
            ctx = ssl.create_default_context(cafile=ca_file)
            ctx.check_hostname = False
            self.sock = ctx.wrap_socket(raw, server_hostname=sni)
        else:
            self.sock = raw
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        req = (
            f"GET /ws HTTP/1.1\r\nHost: {host_header}\r\n"
            f"Upgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        self.sock.sendall(req.encode("ascii"))
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = self.sock.recv(4096)
            assert chunk, "EOF waiting for WS upgrade"
            buf += chunk
        hdr = buf.split(b"\r\n\r\n", 1)[0].decode("ascii")
        assert "101" in hdr.splitlines()[0], f"WS upgrade failed: {hdr}"
        self.leftover = buf.split(b"\r\n\r\n", 1)[1]

    def _read_exact(self, n: int) -> bytes:
        while len(self.leftover) < n:
            chunk = self.sock.recv(4096)
            assert chunk, "EOF reading WS frame"
            self.leftover += chunk
        out, self.leftover = self.leftover[:n], self.leftover[n:]
        return out

    def send_text(self, text: str):
        payload = text.encode("utf-8")
        mask = os.urandom(4)
        hdr = bytearray([0x81])
        ln = len(payload)
        if ln < 126:
            hdr.append(0x80 | ln)
        else:
            hdr.append(0x80 | 126)
            hdr.extend(struct.pack("!H", ln))
        hdr.extend(mask)
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self.sock.sendall(bytes(hdr) + masked)

    def recv_json(self):
        b0, b1 = self._read_exact(2)
        ln = b1 & 0x7F
        if ln == 126:
            ln = struct.unpack("!H", self._read_exact(2))[0]
        elif ln == 127:
            ln = struct.unpack("!Q", self._read_exact(8))[0]
        data = self._read_exact(ln)
        assert (b0 & 0x0F) == 1, f"expected text frame, opcode={b0 & 0x0F}"
        return json.loads(data.decode("utf-8"))

    def close(self):
        try:
            self.sock.close()
        except Exception:
            pass


def start_web(env, args):
    return subprocess.Popen([BIN, "web"] + args, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)


def wait_for_certs(acme: AcmeServer, expected_types, acme_dir: str, timeout=15):
    deadline = time.time() + timeout
    while time.time() < deadline:
        with acme.lock:
            seen = {i["type"] for o in acme.recorded_orders for i in o["identifiers"]}
            valid = expected_types.issubset(seen) and all(o["status"] == "valid" for o in acme.orders.values())
        if valid and os.path.isdir(acme_dir):
            files = os.listdir(acme_dir)
            if any(f.startswith("ip-") and f.endswith(".crt.pem") for f in files) and any(f.startswith("fqdn-") and f.endswith(".crt.pem") for f in files):
                time.sleep(0.2)
                return
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for ACME orders: {acme.recorded_orders}")


def main():
    tmp = tempfile.mkdtemp(prefix="bm-acme-")
    proc = None
    acme = None
    try:
        ca_key, ca_cert = make_ca()
        ca_path = os.path.join(tmp, "ca.pem")
        with open(ca_path, "wb") as f:
            f.write(ca_cert.public_bytes(serialization.Encoding.PEM))

        http_port = free_port()
        https_port = free_port()
        acme = AcmeServer(ca_key, ca_cert, http_port, ca_path)
        env = dict(os.environ, HOME=tmp, XDG_STATE_HOME=os.path.join(tmp, "state"), XDG_CONFIG_HOME=os.path.join(tmp, "cfg"))
        status_file = os.path.join(tmp, "status.json")
        common_args = [
            "--http-addr", f"127.0.0.1:{http_port}",
            "--https-addr", f"127.0.0.1:{https_port}",
            "--acme-dir", f"https://127.0.0.1:{acme.port}/directory",
            "--acme-ca-cert", ca_path,
            "--public-ip", "127.0.0.1",
            "--domain", "todo.backmux.test",
            "--status-file", status_file,
            "--project", tmp,
        ]
        proc = start_web(env, common_args)
        wait_for_certs(acme, {"ip", "dns"}, os.path.join(tmp, "state", "backmux", "web", "acme"))

        # 1. Verify wire orders: IP uses shortlived profile, DNS uses default profile.
        ip_orders = [o for o in acme.recorded_orders if any(i["type"] == "ip" for i in o["identifiers"])]
        dns_orders = [o for o in acme.recorded_orders if any(i["type"] == "dns" for i in o["identifiers"])]
        assert ip_orders and ip_orders[0]["profile"] == "shortlived", ip_orders
        assert dns_orders and dns_orders[0]["profile"] is None, dns_orders

        # 2. Verify HTTP -> HTTPS 308 redirect.
        conn = socket.create_connection(("127.0.0.1", http_port), timeout=5)
        conn.sendall(b"GET /hello?x=1 HTTP/1.1\r\nHost: todo.backmux.test\r\nConnection: close\r\n\r\n")
        resp = conn.recv(4096).decode("ascii")
        conn.close()
        assert resp.startswith("HTTP/1.1 308"), resp
        assert f"https://todo.backmux.test:{https_port}/hello?x=1" in resp, resp

        # 3. Verify raw-IP HTTPS + WSS (no SNI per RFC 6066).
        ws_ip = WsClient(https_port, f"127.0.0.1:{https_port}", ca_file=ca_path, sni=None, tls=True)
        hello = ws_ip.recv_json()
        assert hello["type"] == "hello"
        ws_ip.send_text(json.dumps({"type": "ping", "payload": "raw-ip"}))
        pong = ws_ip.recv_json()
        assert pong["type"] == "pong" and pong["payload"] == "raw-ip", pong

        # 4. Verify FQDN SNI HTTPS + WSS.
        ws_dns = WsClient(https_port, f"todo.backmux.test:{https_port}", ca_file=ca_path, sni="todo.backmux.test", tls=True)
        assert ws_dns.recv_json()["type"] == "hello"
        ws_dns.send_text(json.dumps({"type": "ping", "payload": "fqdn"}))
        assert ws_dns.recv_json()["payload"] == "fqdn"
        ws_dns.close()

        # 5. Verify unknown SNI handshake rejected cleanly (never leaks IP cert).
        try:
            ctx = ssl.create_default_context(cafile=ca_path)
            ctx.check_hostname = False
            raw = socket.create_connection(("127.0.0.1", https_port), timeout=5)
            ctx.wrap_socket(raw, server_hostname="other.backmux.test")
            raise AssertionError("Unknown SNI unexpectedly succeeded!")
        except ssl.SSLError:
            pass

        # 6. Keep raw-IP WebSocket alive across restart check (verify cache reload = 0 new orders).
        ws_ip.close()
        proc.terminate()
        proc.wait(timeout=5)
        orders_before_restart = len(acme.recorded_orders)
        proc = start_web(env, common_args)
        time.sleep(1.5)
        assert len(acme.recorded_orders) == orders_before_restart, "Restart re-issued valid cached certs!"
        ws_after = WsClient(https_port, f"127.0.0.1:{https_port}", ca_file=ca_path, sni=None, tls=True)
        assert ws_after.recv_json()["type"] == "hello"
        ws_after.send_text(json.dumps({"type": "ping", "payload": "reloaded"}))
        assert ws_after.recv_json()["payload"] == "reloaded"
        ws_after.close()
        proc.terminate()
        proc.wait(timeout=5)

        # 7. Verify --http-only + --proxy-protocol v1 & v2.
        plain_port = free_port()
        # Proxy listeners require authentication and explicit trust of the TCP peer.
        subprocess.run([BIN, "web", "password"], input=secrets.token_urlsafe(32) + "\n",
                       env=env, check=True, capture_output=True, text=True, timeout=15)
        proc = start_web(env, ["--http-only", f"127.0.0.1:{plain_port}", "--proxy-protocol",
                               "--trusted-proxy", "127.0.0.1", "--project", tmp])
        assert select.select([proc.stderr], [], [], 8)[0], "No proxy startup message"
        message = proc.stderr.readline()
        assert "listening on" in message, message
        ws_plain = WsClient(
            plain_port,
            f"127.0.0.1:{plain_port}",
            tls=False,
            proxy_header=b"PROXY TCP4 203.0.113.5 127.0.0.1 44321 80\r\n",
        )
        assert ws_plain.recv_json()["type"] == "hello"
        ws_plain.send_text(json.dumps({"type": "ping", "payload": "proxy-v1"}))
        assert ws_plain.recv_json()["payload"] == "proxy-v1"
        ws_plain.close()

        v2_hdr = b"\r\n\r\n\x00\r\nQUIT\n" + bytes([0x21, 0x11, 0x00, 0x0c, 198, 51, 100, 9, 127, 0, 0, 1]) + struct.pack("!HH", 50000, 80)
        ws_v2 = WsClient(plain_port, f"127.0.0.1:{plain_port}", tls=False, proxy_header=v2_hdr)
        assert ws_v2.recv_json()["type"] == "hello"
        ws_v2.send_text(json.dumps({"type": "ping", "payload": "proxy-v2"}))
        assert ws_v2.recv_json()["payload"] == "proxy-v2"
        ws_v2.close()
        proc.terminate()
        proc.wait(timeout=5)

        # 8. Live Let's Encrypt staging probe: account creation + graceful warning on unreachable TEST-NET-1 IP.
        st_http = free_port()
        st_https = free_port()
        st_cache = os.path.join(tmp, "le-staging")
        proc = start_web(env, [
            "--acme-staging",
            "--acme-cache-dir", st_cache,
            "--http-addr", f"127.0.0.1:{st_http}",
            "--https-addr", f"127.0.0.1:{st_https}",
            "--public-ip", "192.0.2.1",
            "--acme-timeout-secs", "5",
            "--project", tmp,
        ])
        deadline = time.time() + 12
        acct_files = []
        while time.time() < deadline:
            if os.path.isdir(st_cache):
                acct_files = [f for f in os.listdir(st_cache) if f.startswith("account-") and f.endswith(".json")]
                if acct_files:
                    break
            time.sleep(0.1)
        assert acct_files, "Expected Let's Encrypt staging account file to be created"
        mode = os.stat(os.path.join(st_cache, acct_files[0])).st_mode & 0o777
        assert mode == 0o600, f"Expected 0600 on account file, got {oct(mode)}"
        time.sleep(2.5)
        assert proc.poll() is None, "Server crashed when IP HTTP-01 validation failed"
        proc.terminate()
        _, st_err = proc.communicate(timeout=5)
        assert "warning" in st_err.lower() or "failed" in st_err.lower(), st_err

        print("todo_web_acme: PASS (IP shortlived, FQDN default, unknown SNI rejected, 308 redirect, cache reload 0 dup orders, WSS, --http-only, PROXY v1/v2, LE staging graceful warning)")
    finally:
        if proc and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
        if acme:
            acme.stop()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
