#!/usr/bin/env python3
"""Exercise managed listener preflight, restart and LAN sign-in without public network access."""

import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile
from contextlib import ExitStack

BIN = Path(os.environ.get("BACKMUX_TEST_BIN", "./backmux")).resolve()


def main(home):
    web = home / "state/backmux/web"
    web.mkdir(parents=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith("BACKMUX_")}
    env.update(HOME=str(home), XDG_STATE_HOME=str(home / "state"),
               XDG_CONFIG_HOME=str(home / "config"), BACKMUX_STORE=str(web.parent))

    def run(command, success=True, data=""):
        result = subprocess.run([BIN, "web", command], cwd=home, env=env,
                                capture_output=True, text=True, input=data, timeout=15)
        assert (result.returncode == 0) == success, (command, result.returncode, result.stderr)
        return result.stdout if success else result.stderr

    def config(**overrides):
        (web / "config.json").write_text(json.dumps({**settings, **overrides}))

    def status():
        return json.loads((web / "status.json").read_text())

    def tls_request(address, proxied):
        host, port = address.split(":")
        ctx = ssl.create_default_context(cafile=str(web / "lan_ca.crt"))
        with socket.create_connection((host, int(port)), timeout=5) as sock:
            if proxied:
                sock.sendall(b"PROXY TCP4 10.0.0.2 127.0.0.1 50000 443\r\n")
            with ctx.wrap_socket(sock, server_hostname=host) as tls:
                tls.sendall(f"GET / HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n".encode())
                assert tls.recv(256).startswith(b"HTTP/1.1 200")

    run("password", data=secrets.token_hex(16) + "\n")
    with ExitStack() as stack:
        addresses = []
        for _ in range(3):
            sock = stack.enter_context(socket.socket())
            sock.bind(("127.0.0.1", 0))
            addresses.append("127.0.0.1:%d" % sock.getsockname()[1])
    local, remote, proxy = addresses
    settings = dict(local_enabled=True, remote_enabled=True, proxy_enabled=True,
                    http_only_addr=local, https_addr=remote, proxy_addr=proxy,
                    self_signed=True, proxy_tls=False, trusted_proxies=["127.0.0.1"],
                    domains=["backmux.test"], proxy_protocol=True)
    config()
    try:
        run("start")
        st = status()
        assert st["local_http_addr"] == local and st["proxy_http_addr"] == proxy
        assert st["https_addr"] == remote and st["http_addr"] is None
        assert st["public_url"] == "https://backmux.test:" + remote.split(":")[1]
        assert run("link").startswith("http://" + local + "/#login=")
        tls_request(remote, proxied=False)
        config(proxy_tls=True, external_https_port=443)
        run("restart")
        active = status()
        assert active["pid"] != st["pid"] and active["public_url"] == "https://backmux.test"

        assert active["proxy_https_addr"] == proxy and active["proxy_http_addr"] is None
        tls_request(remote, proxied=False)
        tls_request(proxy, proxied=True)

        # A failed preflight must leave the original service usable.
        config(https_addr=local)
        assert "Two listeners" in run("restart", success=False)
        with socket.socket() as busy:
            busy.bind(("127.0.0.1", 0))
            busy.listen()
            taken = "127.0.0.1:%d" % busy.getsockname()[1]
            config(https_addr=taken)
            assert "already in use" in run("restart", success=False)
            config(http_addr=taken, self_signed=False)
            assert "already in use" in run("restart", success=False)
        assert status()["pid"] == active["pid"]
        assert run("link").startswith("http://" + local + "/#login=")

        # Bind an explicit address outside the literal localhost exception on Linux.
        host = "127.0.0.2" if os.uname().sysname == "Linux" else "127.0.0.1"
        with socket.socket() as sock:
            sock.bind((host, 0))
            addr = "%s:%d" % sock.getsockname()
        config(local_enabled=True, remote_enabled=False, proxy_enabled=False, lan_addr=addr)
        run("restart")
        assert run("link").startswith("https://" + addr + "/#login=")
        (web / "lan_ca.crt").write_bytes(b"invalid")
        run("link", success=False)
    finally:
        run("stop")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="backmux-web-listeners-") as tmp:
        main(Path(tmp).resolve())
    print("test_web_listeners: PASS")
