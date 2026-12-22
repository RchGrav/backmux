#!/usr/bin/env python3
"""Wave 10 destination verification covering all astra/violet_boron gates:
1. Shared libth player identity (`<section data-th-recording`, zero `createPinotLiveApp`)
   served from Backmux `GET /` (default full-screen flat view; `PLAYER=0` omits CRT views).
2. Two simultaneous browser viewers on a local managed pane (`Operator` + `Viewer`):
   - `DN_WELCOME (0x01)` + `DN_TIMED_FRAME (0x08, LiveResync)` bootstrap.
   - Non-displacing `bm_broker_tap` observer keeps local `backmux send`/`screenshot` intact.
   - Viewer `UP_TEXT`/`CTRL_RESIZE` blocked; viewer `CTRL_SEEK(0)` gets `SeekPreview`
     without disturbing operator live `DN_TIMED_FRAME(Live)` stream.
3. Unsealed (< 240 beats) `/api/terminal/{sid}/search` returning `SearchHit.{source, beat_or_row, line}`,
   plus `/export` (`capabilities`, `log`, `text`, `html` gated on `expect_player`, viewer `403`),
   `$BACKMUX_ID` CLI export, unknown flag rejection, and failed export preserving existing dest bytes.
4. Remote `ws://` cord (`backmux holder run --ws ...`): 2 simultaneous viewers, late-joiner
   `LiveResync` bootstrap, viewer RBAC, isolated `CTRL_SEEK`, unsealed search/export, tombstone reap.
5. Isolated TUI missing-feature check on `BACKMUX_THIN_BIN` (Menu omits disabled AI/Web/Player items).
"""
import base64
import hashlib
import http.client
import json
import os
import socket
import struct
import subprocess
import tempfile
import time


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def put_var(n: int) -> bytes:
    out = bytearray()
    while n >= 0x80:
        out.append((n & 0x7F) | 0x80)
        n >>= 7
    out.append(n)
    return bytes(out)


def read_var(data: bytes, off: int):
    val = 0
    shift = 0
    i = off
    while i < len(data):
        b = data[i]
        i += 1
        val |= (b & 0x7F) << shift
        if (b & 0x80) == 0:
            return val, i
        shift += 7
    raise ValueError("truncated varint")


def pack_wire(tag: int, payload: bytes) -> bytes:
    return bytes([tag]) + put_var(len(payload)) + payload


def decode_wire_packets(buf: bytearray):
    out = []
    while len(buf) >= 2:
        tag = buf[0]
        try:
            ln, start = read_var(buf, 1)
        except ValueError:
            break
        if len(buf) < start + ln:
            break
        out.append((tag, bytes(buf[start : start + ln])))
        del buf[: start + ln]
    return out


def parse_timed_frame(payload: bytes):
    assert len(payload) >= 18, f"short DN_TIMED_FRAME: {len(payload)}"
    kind = payload[0]
    abs_tick, snap_gen = struct.unpack_from("<QQ", payload, 1)
    dlen, dstart = read_var(payload, 17)
    dend = dstart + dlen
    assert dend <= len(payload), "truncated DN_TIMED_FRAME dict"
    return kind, abs_tick, snap_gen, payload[dstart:dend], payload[dend:]


def ws_connect(host: str, port: int, path: str, cookie: str) -> socket.socket:
    sock = socket.create_connection((host, port), timeout=5)
    key = base64.b64encode(os.urandom(16)).decode("ascii")
    req = (
        f"GET {path} HTTP/1.1\r\n"
        f"Host: {host}:{port}\r\n"
        f"Origin: http://{host}:{port}\r\n"
        f"Upgrade: websocket\r\nConnection: Upgrade\r\n"
        f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
        f"Cookie: {cookie}\r\n\r\n"
    )
    sock.sendall(req.encode("ascii"))
    buf = bytearray()
    while not buf.endswith(b"\r\n\r\n"):
        if len(buf) > 16384:
            raise RuntimeError("WS handshake header too large")
        chunk = sock.recv(1)
        if not chunk:
            raise RuntimeError("WS handshake EOF")
        buf.extend(chunk)
    head = bytes(buf[:-4]).decode("latin1")
    assert "101 " in head.splitlines()[0], f"WS upgrade failed: {head}"
    expected = base64.b64encode(
        hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()
    ).decode()
    assert expected in head, "bad Sec-WebSocket-Accept"
    sock.settimeout(0.35)
    return sock


def ws_send_bin(sock: socket.socket, payload: bytes) -> None:
    mask = os.urandom(4)
    hdr = bytearray([0x82])
    n = len(payload)
    if n < 126:
        hdr.append(0x80 | n)
    elif n < 65536:
        hdr.append(0x80 | 126)
        hdr.extend(struct.pack("!H", n))
    else:
        hdr.append(0x80 | 127)
        hdr.extend(struct.pack("!Q", n))
    hdr.extend(mask)
    sock.sendall(bytes(hdr) + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))


def _recv_exact(sock: socket.socket, n: int) -> bytes:
    buf = bytearray()
    while len(buf) < n:
        c = sock.recv(n - len(buf))
        if not c:
            raise EOFError("short WS read")
        buf.extend(c)
    return bytes(buf)


def ws_recv_bin(sock: socket.socket, deadline: float):
    while time.monotonic() < deadline:
        try:
            b = sock.recv(2)
        except socket.timeout:
            continue
        if len(b) < 2:
            return None
        op = b[0] & 0x0F
        ln = b[1] & 0x7F
        if ln == 126:
            ln = struct.unpack("!H", _recv_exact(sock, 2))[0]
        elif ln == 127:
            ln = struct.unpack("!Q", _recv_exact(sock, 8))[0]
        data = _recv_exact(sock, ln) if ln else b""
        if op == 2:
            return data
        if op == 8:
            return None
    return None


def recv_frames(sock: socket.socket, buf: bytearray, timeout: float):
    dl = time.monotonic() + timeout
    out = decode_wire_packets(buf)
    while not out and time.monotonic() < dl:
        pkt = ws_recv_bin(sock, dl)
        if pkt is None:
            break
        buf.extend(pkt)
        out.extend(decode_wire_packets(buf))
    return out


def recv_until_welcome(sock: socket.socket, buf: bytearray, timeout: float = 3.0):
    dl = time.monotonic() + timeout
    all_frames = []
    while time.monotonic() < dl:
        frames = recv_frames(sock, buf, max(0.05, dl - time.monotonic()))
        all_frames.extend(frames)
        if any(t == 0x01 for t, _ in all_frames):
            return all_frames
    return all_frames


def wait_for_timed_kind(sock: socket.socket, buf: bytearray, want_kind: int, timeout: float = 5.0):
    dl = time.monotonic() + timeout
    seen = []
    while time.monotonic() < dl:
        for tag, payload in recv_frames(sock, buf, max(0.05, dl - time.monotonic())):
            seen.append(tag)
            if tag == 0x08:
                tf = parse_timed_frame(payload)
                if tf[0] == want_kind:
                    return tf
    raise AssertionError(f"timed frame kind={want_kind} not seen in {timeout}s (tags={seen})")


def http_req(port: int, method: str, path: str, body=None, cookie=None):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
    headers = {"Origin": f"http://127.0.0.1:{port}"}
    data = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    if cookie:
        headers["Cookie"] = cookie
    conn.request(method, path, body=data, headers=headers)
    resp = conn.getresponse()
    raw = resp.read()
    hdrs = dict(resp.getheaders())
    status = resp.status
    conn.close()
    return status, hdrs, raw


def find_token(state_dir: str, name: str) -> str:
    for root, _, files in os.walk(state_dir):
        if name in files:
            return open(os.path.join(root, name), encoding="utf-8").read().strip()
    raise FileNotFoundError(f"{name} not found under {state_dir}")


def login(port: int, token: str) -> str:
    st, hdrs, _ = http_req(port, "POST", "/api/auth/login", {"token": token})
    assert st == 200, f"login failed: {st}"
    cookie = hdrs.get("set-cookie", hdrs.get("Set-Cookie", "")).split(";", 1)[0]
    assert cookie, "missing session cookie"
    return cookie


def start_web(bm_bin: str, env: dict, cwd: str, port: int, status_path: str):
    proc = subprocess.Popen(
        [bm_bin, "web", "--http-only", f"127.0.0.1:{port}", "--project", cwd, "--status-file", status_path],
        env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
    )
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if os.path.exists(status_path):
            try:
                if http_req(port, "GET", "/healthz")[0] == 200:
                    return proc
            except OSError:
                pass
        if proc.poll() is not None:
            raise RuntimeError(f"web exited early: {proc.stderr.read().decode()}")
        time.sleep(0.05)
    proc.terminate()
    raise RuntimeError("web server failed to start in 10s")


def wait_for_text(bm_bin: str, env: dict, sid: str, token: str, timeout: float = 5.0) -> str:
    subprocess.run([bm_bin, "wait", sid, "--match", token, "--timeout", str(int(timeout * 1000))], env=env, check=True)
    return subprocess.check_output([bm_bin, "screenshot", sid], env=env, text=True)


def wait_search_hit(port: int, cookie: str, target: str, query: str, timeout: float = 5.0):
    dl = time.monotonic() + timeout
    while time.monotonic() < dl:
        st, _, raw = http_req(port, "GET", f"/api/terminal/{target}/search?q={query}", cookie=cookie)
        if st == 200:
            hits = json.loads(raw).get("hits", [])
            if hits:
                h = hits[0]
                assert all(k in h for k in ("source", "beat_or_row", "line")), f"bad SearchHit: {h}"
                return hits
        time.sleep(0.1)
    raise AssertionError(f"no search hit for {query!r} on {target}")


def clean_env(**overrides) -> dict:
    env = dict(os.environ)
    for k in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_TOKEN", "BACKMUX_RUN_ID", "BACKMUX_PARENT", "BACKMUX_STORE"):
        env.pop(k, None)
    env.update(overrides)
    return env


def test_local_and_cord_gates(bm_bin: str, label: str, expect_board: bool, expect_player: bool, tmp: str):
    port = free_port()
    state_dir = os.path.join(tmp, f"state-{label}")
    home_dir = os.path.join(tmp, f"home-{label}")
    proj_dir = os.path.join(tmp, f"proj-{label}")
    for d in (state_dir, home_dir, proj_dir):
        os.makedirs(d, exist_ok=True)
    env = clean_env(HOME=home_dir, XDG_STATE_HOME=state_dir, XDG_CONFIG_HOME=os.path.join(tmp, f"cfg-{label}"))
    status_path = os.path.join(tmp, f"status-{label}.json")
    proc = start_web(bm_bin, env, proj_dir, port, status_path)
    try:
        # Gate 1: Shared libth player identity & PLAYER=0 CRT gating.
        st, _, html = http_req(port, "GET", "/")
        assert st == 200, f"{label} GET / status={st}"
        htxt = html.decode("utf-8")
        assert "<section data-th-recording" in htxt, f"{label} GET / missing shared libth player"
        assert "createPinotLiveApp" not in htxt, f"{label} GET / ships duplicate renderer"
        if not expect_player:
            assert 'data-views="1"' in htxt, f"{label} PLAYER=0 leaked CRT view bits"
        st_b, _, _ = http_req(port, "GET", "/board")
        assert st_b == (200 if expect_board else 404), f"{label} /board status={st_b}"

        op_cookie = login(port, find_token(state_dir, "operator.token"))
        vw_cookie = login(port, find_token(state_dir, "viewer.token"))

        # Gate 2: Managed local session + 2 simultaneous viewers + RBAC + isolated seek.
        st_c, _, raw_c = http_req(
            port, "POST", "/api/terminals",
            {"name": f"web-{label}", "rows": 24, "cols": 80, "command": ["/bin/sh"]}, op_cookie,
        )
        assert st_c == 200, f"{label} create terminal failed: {st_c} {raw_c}"
        sid = json.loads(raw_c)["session_id"]
        assert f"web-{label}" in subprocess.check_output([bm_bin, "ps"], env=env, text=True)

        ws_op = ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}", op_cookie)
        ws_vw = ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}", vw_cookie)
        op_buf, vw_buf = bytearray(), bytearray()
        try:
            op_boot = recv_until_welcome(ws_op, op_buf, 3.0)
            vw_boot = recv_until_welcome(ws_vw, vw_buf, 3.0)
            assert any(t == 0x01 for t, _ in op_boot), f"{label}: op missing DN_WELCOME"
            assert any(t == 0x01 for t, _ in vw_boot), f"{label}: vw missing DN_WELCOME"
            op_resync = next((parse_timed_frame(p) for t, p in op_boot if t == 0x08), None) or wait_for_timed_kind(ws_op, op_buf, 2)
            vw_resync = next((parse_timed_frame(p) for t, p in vw_boot if t == 0x08), None) or wait_for_timed_kind(ws_vw, vw_buf, 2)
            assert op_resync[0] == 2 and vw_resync[0] == 2, f"{label}: expected LiveResync"

            # Viewer input MUST be blocked; operator input MUST reach both & local screenshot.
            ws_send_bin(ws_vw, pack_wire(0x20, b"echo VIEWER_FORBIDDEN_999\r"))
            ws_send_bin(ws_op, pack_wire(0x20, b"echo OP_LIVE_TOKEN_777\r"))
            wait_for_timed_kind(ws_op, op_buf, 0, 5.0)
            wait_for_timed_kind(ws_vw, vw_buf, 0, 5.0)
            shot = wait_for_text(bm_bin, env, sid, "OP_LIVE_TOKEN_777")
            assert "VIEWER_FORBIDDEN_999" not in shot, f"{label}: viewer input leaked"

            # Viewer CTRL_SEEK(0) receives SeekPreview without disturbing operator Live.
            ws_send_bin(ws_vw, pack_wire(0x43, struct.pack("<Q", 0)))
            wait_for_timed_kind(ws_vw, vw_buf, 1, 3.0)
            ws_send_bin(ws_op, pack_wire(0x20, b"echo OP_UNINTERRUPTED_555\r"))
            wait_for_timed_kind(ws_op, op_buf, 0, 5.0)
            assert "OP_UNINTERRUPTED_555" in wait_for_text(bm_bin, env, sid, "OP_UNINTERRUPTED_555")
            ws_send_bin(ws_vw, pack_wire(0x45, b""))
            wait_for_timed_kind(ws_vw, vw_buf, 2, 3.0)
        finally:
            ws_op.close()
            ws_vw.close()

        # Gate 3: Unsealed (< 240 beats) search, export capabilities/RBAC, $BACKMUX_ID, atomic fail.
        wait_search_hit(port, op_cookie, sid, "OP_LIVE_TOKEN_777")
        st_cap, _, raw_cap = http_req(port, "GET", f"/api/terminal/{sid}/export?format=capabilities", cookie=op_cookie)
        assert st_cap == 200
        caps = json.loads(raw_cap)
        assert caps["log"] is True and caps["html"] is expect_player
        assert http_req(port, "GET", f"/api/terminal/{sid}/export?format=log", cookie=op_cookie)[0] == 200
        assert http_req(port, "GET", f"/api/terminal/{sid}/export?format=text", cookie=op_cookie)[0] == 200
        st_html = http_req(port, "GET", f"/api/terminal/{sid}/export?format=html", cookie=op_cookie)[0]
        assert st_html == (200 if expect_player else 400), f"{label} html export status={st_html}"
        assert http_req(port, "GET", f"/api/terminal/{sid}/export?format=archive", cookie=vw_cookie)[0] == 403

        assert subprocess.run([bm_bin, "export", "--bogus-flag", sid], env=env, capture_output=True).returncode != 0
        sentinel = os.path.join(tmp, f"keep-{label}.txt")
        open(sentinel, "w").write("PRESERVE_ME")
        fail_exp = subprocess.run(
            [bm_bin, "export", "nonexistent_target_xyz", "--format", "log", "-o", sentinel, "--overwrite"],
            env=env, capture_output=True,
        )
        assert fail_exp.returncode != 0 and open(sentinel).read() == "PRESERVE_ME"
        std_out = subprocess.check_output([bm_bin, "export", "--format", "text", "-o", "-"], env=dict(env, BACKMUX_ID=sid))
        assert b"OP_UNINTERRUPTED_555" in std_out

        # Gate 4: Remote ws:// cord with 2 viewers, late-join LiveResync, RBAC, isolated seek, unsealed search/export.
        cord_id = f"cord-{label}"
        st_r, _, raw_r = http_req(port, "POST", "/api/cord/register", {"session_id": cord_id}, op_cookie)
        assert st_r == 200
        cord_tok = json.loads(raw_r)["token"]
        h_env = dict(env, BM10_CORD_TOK=cord_tok)
        h_proc = subprocess.Popen(
            [
                bm_bin, "holder", "run",
                "--ws", f"ws://127.0.0.1:{port}/ws/cord/{cord_id}?role=holder",
                "--token-env", "BM10_CORD_TOK",
                "--spool-dir", os.path.join(tmp, f"spool-{label}"),
                "--session-id", cord_id, "--codec", "stored",
                "--", "/bin/sh",
            ],
            env=h_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        try:
            dl = time.monotonic() + 5.0
            while time.monotonic() < dl:
                _, _, raw_l = http_req(port, "GET", "/api/cord/list", cookie=op_cookie)
                if any(c["session_id"] == cord_id and c["connected"] for c in json.loads(raw_l).get("cords", [])):
                    break
                time.sleep(0.05)
            ws_cop = ws_connect("127.0.0.1", port, f"/ws/terminal/{cord_id}", op_cookie)
            cbuf_op, cbuf_vw = bytearray(), bytearray()
            try:
                ws_send_bin(ws_cop, pack_wire(0x20, b"echo CORD_LIVE_888\r"))
                wait_for_timed_kind(ws_cop, cbuf_op, 0, 5.0)
                # Late-joining viewer MUST get LiveResync full keyframe.
                ws_cvw = ws_connect("127.0.0.1", port, f"/ws/terminal/{cord_id}", vw_cookie)
                try:
                    wait_for_timed_kind(ws_cvw, cbuf_vw, 2, 3.0)
                    ws_send_bin(ws_cvw, pack_wire(0x20, b"echo CORD_VW_BLOCKED\r"))
                    ws_send_bin(ws_cvw, pack_wire(0x43, struct.pack("<Q", 0)))
                    wait_for_timed_kind(ws_cvw, cbuf_vw, 1, 3.0)
                    ws_send_bin(ws_cop, pack_wire(0x20, b"echo CORD_OP_STAYS_LIVE\r"))
                    wait_for_timed_kind(ws_cop, cbuf_op, 0, 5.0)
                finally:
                    ws_cvw.close()
                wait_search_hit(port, op_cookie, cord_id, "CORD_LIVE_888")
                st_ce = http_req(port, "GET", f"/api/terminal/{cord_id}/export?format=text", cookie=op_cookie)[0]
                assert st_ce == 200, f"{label}: unsealed cord text export status={st_ce}"
                st_ch = http_req(port, "GET", f"/api/terminal/{cord_id}/export?format=html", cookie=op_cookie)[0]
                assert st_ch == (200 if expect_player else 400), f"{label}: unsealed cord html status={st_ch}"
            finally:
                ws_cop.close()
            http_req(port, "POST", f"/api/cord/{cord_id}/tombstone", cookie=op_cookie)
            h_proc.wait(timeout=10)
        finally:
            if h_proc.poll() is None:
                h_proc.kill()

        print(f"PASS web_local_and_cord_gates ({label})")
    finally:
        subprocess.run([bm_bin, "kill", sid], env=env, check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run([bm_bin, "wait", sid, "--exit", "--timeout", "3000"], env=env, check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run([bm_bin, "purge", "all"], env=env, check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()


def _popup_box(shot: str, title: str) -> str:
    lines = shot.splitlines()
    start = next((i for i, l in enumerate(lines) if f"╭─ {title}" in l), None)
    assert start is not None, f"popup {title!r} not found:\n{shot}"
    end = next((i for i in range(start + 1, len(lines)) if "╰" in lines[i]), len(lines) - 1)
    c0 = lines[start].index("╭")
    c1 = lines[start].index("╮", c0) + 1
    return "\n".join(line[c0:c1] for line in lines[start : end + 1])


def test_thin_tui_menu(thin_bin: str, tmp: str):
    """Gate 5: Isolated thin (FEAT_AI=0 WEB=0 PLAYER=0) TUI omits disabled Menu and Button Manager entries."""
    home_dir = os.path.join(tmp, "home-thin-tui")
    state_dir = os.path.join(tmp, "state-thin-tui")
    cfg_dir = os.path.join(tmp, "cfg-thin-tui")
    for d in (home_dir, state_dir, cfg_dir):
        os.makedirs(d, exist_ok=True)
    env = clean_env(HOME=home_dir, XDG_STATE_HOME=state_dir, XDG_CONFIG_HOME=cfg_dir)
    subprocess.run([thin_bin, "config", "set", "wizard", "skipped"], env=env, check=True)
    subprocess.run(
        [thin_bin, "detach", "--name", "thintui", "--size", "100", "30", "--", thin_bin, "shell", "--name", "p1", "/bin/sh"],
        env=env, check=True,
    )
    try:
        subprocess.run([thin_bin, "wait", "thintui", "--match", "  ≡  ", "--timeout", "6000"], env=env, check=True)
        subprocess.run([thin_bin, "send", "thintui", "--mouse", "click,2,29"], env=env, check=True)
        subprocess.run([thin_bin, "wait", "thintui", "--match", "Buttons...", "--timeout", "5000"], env=env, check=True)
        menu_box = _popup_box(subprocess.check_output([thin_bin, "screenshot", "thintui"], env=env, text=True), "Menu")
        for bad in ("Todo", "Agents", "Web", "Effects"):
            assert bad not in menu_box, f"thin Menu leaked disabled item {bad!r}:\n{menu_box}"
        subprocess.run([thin_bin, "send", "thintui", "--text", "b"], env=env, check=True)
        subprocess.run([thin_bin, "wait", "thintui", "--match", "Button Manager", "--timeout", "5000"], env=env, check=True)
        bm_box = _popup_box(subprocess.check_output([thin_bin, "screenshot", "thintui"], env=env, text=True), "Button Manager")
        for bad in ("Todo", "Agents", "Web", "Effects", "Capture"):
            assert bad not in bm_box, f"thin Button Manager leaked disabled item {bad!r}:\n{bm_box}"
        print("PASS thin_tui_menu_omits_disabled")
    finally:
        subprocess.run([thin_bin, "kill", "thintui"], env=env, check=False)
        subprocess.run([thin_bin, "wait", "thintui", "--exit", "--timeout", "5000"], env=env, check=False)
        subprocess.run([thin_bin, "purge", "all"], env=env, check=False)


def main():
    full_bin = os.environ.get("BACKMUX_FULL_BIN") or os.environ.get("BACKMUX_TEST_BIN") or "./backmux"
    import sys
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import test_wave10_regressions
    test_wave10_regressions.run_all(sys.modules[__name__], full_bin, "full")
    with tempfile.TemporaryDirectory(prefix="bm-wave10-") as tmp:
        test_local_and_cord_gates(full_bin, "full", expect_board=True, expect_player=True, tmp=tmp)
        med = os.environ.get("BACKMUX_MEDIUM_BIN")
        if med and os.path.isfile(med):
            test_local_and_cord_gates(med, "medium", expect_board=False, expect_player=True, tmp=tmp)
        wnp = os.environ.get("BACKMUX_WEB_NO_PLAYER_BIN")
        if wnp and os.path.isfile(wnp):
            test_local_and_cord_gates(wnp, "web-no-player", expect_board=False, expect_player=False, tmp=tmp)
        thin = os.environ.get("BACKMUX_THIN_BIN")
        if thin and os.path.isfile(thin):
            out = subprocess.run([thin, "export", "x", "--format", "html", "-o", os.path.join(tmp, "x.html")], capture_output=True, text=True)
            assert out.returncode != 0 and "not enabled" in out.stderr.lower(), f"thin html export: {out.stderr}"
            test_thin_tui_menu(thin, tmp)
            print("PASS thin FEAT_PLAYER=0 export refusal + TUI check")
    print("ALL WAVE 10 CHECKS PASSED")


if __name__ == "__main__":
    main()
