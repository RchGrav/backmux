#!/usr/bin/env python3
"""Targeted E2E regression assertions for Wave 10 blockers #41, #43, and #44."""
import json
import os
import struct
import subprocess
import tempfile
import time


def wait_for_event(w, sock, buf, want_subkind, timeout=4.0):
    dl = time.monotonic() + timeout
    while time.monotonic() < dl:
        for tag, payload in w.recv_frames(sock, buf, max(0.05, dl - time.monotonic())):
            if tag == 0x05 and payload and payload[0] == want_subkind:
                return payload
    raise AssertionError(f"DN_EVENT subkind={want_subkind} not seen within {timeout}s")


def wait_for_welcome(w, sock, buf, timeout=4.0):
    dl = time.monotonic() + timeout
    while time.monotonic() < dl:
        for tag, payload in w.recv_frames(sock, buf, max(0.05, dl - time.monotonic())):
            if tag == 0x01:
                # PNSTRM02 adds active_thalt after epoch. Require the exact wire size.
                return struct.unpack("<HHHHQII", payload)
    raise AssertionError("DN_WELCOME not seen")


def wait_for_file(path, timeout=6.0):
    dl = time.monotonic() + timeout
    while time.monotonic() < dl:
        if os.path.isfile(path) and os.path.getsize(path) > 0:
            return open(path, "rb").read()
        time.sleep(0.05)
    raise AssertionError(f"file {path} not populated within {timeout}s")


def run_41_paste_ordering(w, bm_bin, env, port, op_cookie, tmp):
    """#41: Raw PTY with ?2004h receives exact 8205 B (8192+brackets+!) and 66013 B (>64KiB)."""
    for label, ch, nbytes in [("8k", b"a", 8192), ("66k", b"b", 66000)]:
        out_path = os.path.join(tmp, f"paste-{label}.bin")
        done_path = os.path.join(tmp, f"paste-{label}.done")
        want_len = 6 + nbytes + 6 + 1
        reader = (
            "import os,sys,termios,tty,time,select\n"
            f"out,done,want={out_path!r},{done_path!r},{want_len}\n"
            "fd=sys.stdin.fileno()\n"
            "old=termios.tcgetattr(fd); tty.setraw(fd)\n"
            "sys.stdout.write('\\x1b[?2004hREADY_PASTE\\r\\n'); sys.stdout.flush()\n"
            "time.sleep(0.25)\n"
            "buf=bytearray()\n"
            "dl=time.monotonic()+8.0\n"
            "while len(buf)<want and time.monotonic()<dl:\n"
            "  r,_,_=select.select([fd],[],[],0.1)\n"
            "  if r:\n"
            "    c=os.read(fd, 65536)\n"
            "    if not c: break\n"
            "    buf.extend(c)\n"
            "termios.tcsetattr(fd, termios.TCSADRAIN, old)\n"
            "open(out,'wb').write(buf)\n"
            "open(done,'w').write(str(len(buf)))\n"
        )
        st, _, raw = w.http_req(
            port, "POST", "/api/terminals",
            {"name": f"paste-{label}", "rows": 24, "cols": 80, "command": ["python3", "-c", reader]},
            op_cookie,
        )
        assert st == 200, f"#41 create failed: {st} {raw}"
        sid = json.loads(raw)["session_id"]
        try:
            w.wait_for_text(bm_bin, env, sid, "READY_PASTE", 5.0)
            ws = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}", op_cookie)
            try:
                w.ws_send_bin(ws, w.pack_wire(0x22, ch * nbytes))
                w.ws_send_bin(ws, w.pack_wire(0x20, b"!"))
                got_len = int(wait_for_file(done_path, 10.0).decode())
                got = open(out_path, "rb").read()
                want = b"\x1b[200~" + (ch * nbytes) + b"\x1b[201~!"
                assert got_len == want_len, f"#41 {label}: got {got_len} B, want {want_len} B"
                assert got == want, f"#41 {label}: payload mismatch (head={got[:16]!r}, tail={got[-16:]!r})"
            finally:
                ws.close()
        finally:
            subprocess.run([bm_bin, "kill", sid], env=env, check=False)
            subprocess.run([bm_bin, "wait", sid, "--exit", "--timeout", "4000"], env=env, check=False)
    print("PASS regression_41_bracketed_paste_and_backpressure (8205 B & 66013 B)")


def run_43_cord_rewind(w, bm_bin, env, port, op_cookie, vw_cookie, tmp):
    """#43: /ws/cord A -> B -> rewind A returns real non-blank keyframes containing expected text."""
    cord_id = "cord-r43"
    st, _, raw = w.http_req(port, "POST", "/api/cord/register", {"session_id": cord_id}, op_cookie)
    assert st == 200
    tok = json.loads(raw)["token"]
    h_env = dict(env, BM10_R43_TOK=tok)
    h_proc = subprocess.Popen(
        [
            bm_bin, "holder", "run",
            "--ws", f"ws://127.0.0.1:{port}/ws/cord/{cord_id}?role=holder",
            "--token-env", "BM10_R43_TOK",
            "--spool-dir", os.path.join(tmp, "spool-r43"),
            "--session-id", cord_id, "--codec", "stored",
            "--", "/bin/sh",
        ],
        env=h_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    try:
        dl = time.monotonic() + 5.0
        while time.monotonic() < dl:
            _, _, rl = w.http_req(port, "GET", "/api/cord/list", cookie=op_cookie)
            if any(c["session_id"] == cord_id and c["connected"] for c in json.loads(rl).get("cords", [])):
                break
            time.sleep(0.05)

        ws_op = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{cord_id}", op_cookie)
        ws_vw = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{cord_id}", vw_cookie)
        ob, vb = bytearray(), bytearray()
        try:
            w.wait_for_timed_kind(ws_op, ob, 2, 3.0)
            w.wait_for_timed_kind(ws_vw, vb, 2, 3.0)

            w.ws_send_bin(ws_op, w.pack_wire(0x20, b"echo CORD_A_111\r"))
            tick_a = None
            dl = time.monotonic() + 5.0
            while time.monotonic() < dl and tick_a is None:
                for tag, pl in w.recv_frames(ws_op, ob, 0.25):
                    if tag == 0x08:
                        tf = w.parse_timed_frame(pl)
                        if tf[0] == 0 and b"CORD_A_111" in tf[4]:
                            tick_a = tf[1]
                            break
            assert tick_a is not None, "#43 did not capture Live frame with CORD_A_111"

            time.sleep(0.35)
            w.ws_send_bin(ws_op, w.pack_wire(0x20, b"echo CORD_LIVE_888\r"))
            tick_b = None
            dl = time.monotonic() + 5.0
            while time.monotonic() < dl and tick_b is None:
                for tag, pl in w.recv_frames(ws_op, ob, 0.25):
                    if tag == 0x08:
                        tf = w.parse_timed_frame(pl)
                        if tf[0] == 0 and b"CORD_LIVE_888" in tf[4]:
                            tick_b = tf[1]
                            break
            assert tick_b is not None and tick_b > tick_a, f"#43 bad ticks a={tick_a} b={tick_b}"

            # Seek to tick_b: must be real keyframe (>30 B) containing CORD_LIVE_888, NOT 21B blank.
            w.ws_send_bin(ws_vw, w.pack_wire(0x43, struct.pack("<Q", tick_b)))
            tf_b = w.wait_for_timed_kind(ws_vw, vb, 1, 3.0)
            assert len(tf_b[4]) > 30 and b"CORD_LIVE_888" in tf_b[4], f"#43 tick_b SeekPreview blank/wrong: len={len(tf_b[4])}"

            # Rewind to tick_a: must contain CORD_A_111 and NOT CORD_LIVE_888.
            w.ws_send_bin(ws_vw, w.pack_wire(0x43, struct.pack("<Q", tick_a)))
            tf_a = w.wait_for_timed_kind(ws_vw, vb, 1, 3.0)
            assert b"CORD_A_111" in tf_a[4] and b"CORD_LIVE_888" not in tf_a[4], f"#43 rewind A wrong: {tf_a[4]!r}"
        finally:
            ws_op.close()
            ws_vw.close()
        w.http_req(port, "POST", f"/api/cord/{cord_id}/tombstone", cookie=op_cookie)
        h_proc.wait(timeout=10)
    finally:
        if h_proc.poll() is None:
            h_proc.kill()
    print("PASS regression_43_cord_timed_rewind (A -> B -> rewind A)")


def ws_send_text(sock, obj):
    payload = json.dumps(obj).encode("utf-8")
    mask = os.urandom(4)
    hdr = bytearray([0x81])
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


def ws_recv_mixed(w, sock, bin_buf, text_msgs, timeout=3.0):
    dl = time.monotonic() + timeout
    out_frames = w.decode_wire_packets(bin_buf)
    got_text = False
    while not out_frames and not got_text and time.monotonic() < dl:
        sock.settimeout(max(0.05, dl - time.monotonic()))
        try:
            b = sock.recv(2)
        except OSError:
            break
        if len(b) < 2:
            break
        op = b[0] & 0x0F
        ln = b[1] & 0x7F
        if ln == 126:
            ln = struct.unpack("!H", w._recv_exact(sock, 2))[0]
        elif ln == 127:
            ln = struct.unpack("!Q", w._recv_exact(sock, 8))[0]
        data = w._recv_exact(sock, ln) if ln else b""
        if op == 1:
            text_msgs.append(json.loads(data.decode("utf-8")))
            got_text = True
        elif op == 2:
            bin_buf.extend(data)
            out_frames.extend(w.decode_wire_packets(bin_buf))
        elif op == 8:
            break
    return out_frames


def wait_for_size_msg(w, sock, bin_buf, text_msgs, pred, timeout=3.0):
    dl = time.monotonic() + timeout
    while time.monotonic() < dl:
        for idx, msg in enumerate(list(text_msgs)):
            if pred(msg):
                del text_msgs[idx]
                return msg
        ws_recv_mixed(w, sock, bin_buf, text_msgs, max(0.05, dl - time.monotonic()))
    raise AssertionError(f"Matching SizeStreamMsg not seen within {timeout}s (queued={text_msgs!r})")


def wait_for_event_mixed(w, sock, bin_buf, text_msgs, want_subkind, timeout=4.0):
    dl = time.monotonic() + timeout
    while time.monotonic() < dl:
        for tag, payload in ws_recv_mixed(w, sock, bin_buf, text_msgs, max(0.05, dl - time.monotonic())):
            if tag == 0x05 and payload and payload[0] == want_subkind:
                return payload
    raise AssertionError(f"DN_EVENT subkind={want_subkind} not seen within {timeout}s")


def run_44_resize_veto_and_handoff(w, bm_bin, env, port, op_cookie, tmp):
    """#44 + FluiTTY RC2 §6.1 / V07:
    - Opening additional browser viewers while local console is attached never steals sizing
      and un-elected CtrlResize leaves observer unmutated.
    - Explicit SetResolution(Fit) + ProposeSize from browser succeeds even while console is
      attached, while stale epochs are rejected with SizeResult(stale).
    - Disconnecting the active controller retains the last committed size without auto-promoting
      another viewer until that viewer explicitly elects SetResolution(Fit)."""
    st, _, raw = w.http_req(
        port, "POST", "/api/terminals",
        {"name": "r44", "rows": 24, "cols": 80, "command": ["/bin/sh"]}, op_cookie,
    )
    assert st == 200
    sid = json.loads(raw)["session_id"]
    att = subprocess.Popen(
        [bm_bin, "attach", sid],
        env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    try:
        time.sleep(0.25)
        ws1 = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}?view=op1", op_cookie)
        ws2 = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}?view=op2", op_cookie)
        b1, b2 = bytearray(), bytearray()
        t1, t2 = [], []
        try:
            # Local console attached first -> op1 and op2 attach as non-stealing observers (§6.1).
            ev1 = wait_for_event_mixed(w, ws1, b1, t1, 6, 3.0)
            ev2 = wait_for_event_mixed(w, ws2, b2, t2, 6, 3.0)
            assert ev1[1] == 0, f"#44 op1 must not steal sizing on attach: {ev1!r}"
            assert ev2[1] == 0, f"#44 op2 must not steal sizing on attach: {ev2!r}"
            st1 = wait_for_size_msg(w, ws1, b1, t1, lambda m: m.get("type") == "size_state", 3.0)
            console_epoch = st1["control_epoch"]
            assert st1["policy"] == {"mode": "fit", "controller": "console"}, f"unexpected initial policy: {st1!r}"

            # Un-elected CtrlResize(36, 112) from op1 must be rejected WITHOUT mutating observer!
            w.ws_send_bin(ws1, w.pack_wire(0x40, struct.pack("<HHHH", 36, 112, 0, 0)))
            obs_res = wait_for_size_msg(w, ws1, b1, t1, lambda m: m.get("type") == "size_result", 3.0)
            assert obs_res["status"] == "observer", f"expected observer rejection, got {obs_res!r}"
            probe = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}?view=probe1", op_cookie)
            wel = wait_for_welcome(w, probe, bytearray(), 3.0)
            probe.close()
            assert (wel[0], wel[1]) == (24, 80), f"#44 observer mutated despite observer rejection: {wel[:2]}"

            # V07: Explicit browser SetResolution(Fit) + ProposeSize succeeds WHILE console is attached!
            ws_send_text(ws1, {"type": "set_resolution", "request_id": 1, "target": {"mode": "fit", "view_id": "op1"}})
            promo1 = wait_for_event_mixed(w, ws1, b1, t1, 6, 3.0)
            assert promo1[1] == 1, f"#44 op1 did not receive ResizeOwner(true) on explicit Fit: {promo1!r}"
            st_op1 = wait_for_size_msg(
                w, ws1, b1, t1,
                lambda m: m.get("type") == "size_state" and m.get("policy", {}).get("controller") == "op1",
                3.0,
            )
            op1_epoch = st_op1["control_epoch"]
            assert op1_epoch > console_epoch

            # Stale epoch proposal must fail with status='stale' without resizing PTY (V07).
            ws_send_text(ws1, {
                "type": "propose_size", "view_id": "op1", "epoch": console_epoch,
                "request_id": 2, "cols": 112, "rows": 36,
            })
            stale_res = wait_for_size_msg(
                w, ws1, b1, t1, lambda m: m.get("type") == "size_result" and m.get("request_id") == 2, 3.0
            )
            assert stale_res["status"] == "stale", f"expected stale status, got {stale_res!r}"

            # Current epoch proposal resizes the live PTY even with local attach connected!
            ws_send_text(ws1, {
                "type": "propose_size", "view_id": "op1", "epoch": op1_epoch,
                "request_id": 3, "cols": 100, "rows": 32,
            })
            app_res = wait_for_size_msg(
                w, ws1, b1, t1, lambda m: m.get("type") == "size_result" and m.get("request_id") == 3, 3.0
            )
            assert app_res["status"] == "applied" and (app_res["effective_rows"], app_res["effective_cols"]) == (32, 100)
            committed = wait_for_size_msg(
                w, ws2, b2, t2, lambda m: m.get("type") == "size_committed" and m.get("cols") == 100, 3.0
            )
            assert (committed["rows"], committed["cols"]) == (32, 100)

            # Disconnect local attach and op1 -> §6.1 MUST retain 32x100 (controller=None) without auto-promoting op2!
            att.terminate()
            att.wait(timeout=4)
            ws1.close()
            st_retained = wait_for_size_msg(
                w, ws2, b2, t2,
                lambda m: m.get("type") == "size_state" and m.get("policy", {}).get("controller") is None,
                3.0,
            )
            assert (st_retained["committed_rows"], st_retained["committed_cols"]) == (32, 100)
            w.ws_send_bin(ws2, w.pack_wire(0x40, struct.pack("<HHHH", 30, 96, 0, 0)))
            obs2 = wait_for_size_msg(w, ws2, b2, t2, lambda m: m.get("type") == "size_result", 3.0)
            assert obs2["status"] == "observer"
            probe = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}?view=probe2", op_cookie)
            wel = wait_for_welcome(w, probe, bytearray(), 3.0)
            probe.close()
            assert (wel[0], wel[1]) == (32, 100), f"#44 size was not retained after controller disconnect: {wel[:2]}"

            # Explicit SetResolution(Fit) from surviving op2 promotes op2 and resizes to 30x96!
            ws_send_text(ws2, {"type": "set_resolution", "request_id": 10, "target": {"mode": "fit", "view_id": "op2"}})
            promo2 = wait_for_event_mixed(w, ws2, b2, t2, 6, 3.0)
            assert promo2[1] == 1, f"#44 op2 did not receive ResizeOwner(true) on explicit Fit: {promo2!r}"
            w.ws_send_bin(ws2, w.pack_wire(0x40, struct.pack("<HHHH", 30, 96, 0, 0)))
            dl = time.monotonic() + 3.0
            wel = (0, 0)
            while time.monotonic() < dl:
                probe = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}?view=probe3", op_cookie)
                wel = wait_for_welcome(w, probe, bytearray(), 3.0)
                probe.close()
                if (wel[0], wel[1]) == (30, 96):
                    break
                time.sleep(0.05)
            assert (wel[0], wel[1]) == (30, 96), f"#44 elected op2 resize failed: {wel[:2]}"
        finally:
            ws1.close()
            ws2.close()
    finally:
        if att.poll() is None:
            att.kill()
        subprocess.run([bm_bin, "kill", sid], env=env, check=False)
        subprocess.run([bm_bin, "wait", sid, "--exit", "--timeout", "4000"], env=env, check=False)
    print("PASS regression_44_resize_authority_retention_and_explicit_handoff")


def run_46_persistent_sessions_and_web_cli(w, bm_bin, tmp):
    state_dir = os.path.join(tmp, "state-46")
    home_dir = os.path.join(tmp, "home-46")
    proj_dir = os.path.join(tmp, "proj-46")
    for d in (state_dir, home_dir, proj_dir):
        os.makedirs(d, exist_ok=True)
    env = w.clean_env(HOME=home_dir, XDG_STATE_HOME=state_dir, XDG_CONFIG_HOME=os.path.join(tmp, "cfg-46"))
    port = w.free_port()
    sp = os.path.join(tmp, "status-46.json")
    proc1 = w.start_web(bm_bin, env, proj_dir, port, sp)
    try:
        tok = w.find_token(state_dir, "operator.token")
        st_l, hdrs, _ = w.http_req(port, "POST", "/api/auth/login", {"token": tok})
        assert st_l == 200, f"#46 login failed: {st_l}"
        set_cookie = hdrs.get("set-cookie", hdrs.get("Set-Cookie", ""))
        assert "Max-Age=" in set_cookie, f"#46 missing Max-Age in Set-Cookie: {set_cookie!r}"
        cookie = set_cookie.split(";", 1)[0]

        st_cli_tok = subprocess.check_output([bm_bin, "web", "token"], env=env, text=True).strip()
        assert st_cli_tok == tok, "#46 web token mismatch"
        st_cli_stat = subprocess.check_output([bm_bin, "web", "status"], env=env, text=True)
        assert "running pid=" in st_cli_stat and "operator_token_file=" in st_cli_stat, st_cli_stat
    finally:
        proc1.terminate()
        try:
            proc1.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc1.kill()

    # Restart web server on same state dir; existing cookie MUST remain authenticated.
    proc2 = w.start_web(bm_bin, env, proj_dir, port, sp)
    try:
        st_s, _, raw_s = w.http_req(port, "GET", "/api/auth/session", cookie=cookie)
        assert st_s == 200 and json.loads(raw_s)["authenticated"] is True, f"#46 session lost after restart: {raw_s}"
        st_out, _, _ = w.http_req(port, "POST", "/api/auth/logout", {}, cookie=cookie)
        assert st_out == 200
    finally:
        proc2.terminate()
        try:
            proc2.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc2.kill()

    # Logout MUST persist revocation across restart.
    proc3 = w.start_web(bm_bin, env, proj_dir, port, sp)
    try:
        st_s3, _, raw_s3 = w.http_req(port, "GET", "/api/auth/session", cookie=cookie)
        assert st_s3 == 200 and json.loads(raw_s3)["authenticated"] is False, f"#46 logout not persisted: {raw_s3}"
    finally:
        proc3.terminate()
        try:
            proc3.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc3.kill()
    print("PASS regression_46_persistent_sessions_and_web_cli")


def run_41_js_1mib_plus_1_and_bad_envelope_recovery(w, bm_bin, env, port, op_cookie, tmp):
    """#41: Actual web/pinot_wire.js encodeUpPaste(1048577) + '!' -> exact 1048590 B, then bad >1MiB frame does not wedge '?'."""
    nbytes = 1048577
    want_len = 6 + nbytes + 6 + 1 + 1  # brackets + body + '!' + '?'
    out_path = os.path.join(tmp, "paste-1m1.bin")
    done_path = os.path.join(tmp, "paste-1m1.done")
    wire_js = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "crates", "libth", "web", "pinot_wire.js")
    pkt_path = os.path.join(tmp, "paste-1m1.pkt")
    subprocess.check_call(
        [
            "node", "-e",
            "const fs=require('fs'),w=require(process.argv[1]);"
            "const p=w.encodeUpPaste('a'.repeat(Number(process.argv[2])));"
            "if(!p)process.exit(2);fs.writeFileSync(process.argv[3],p);",
            wire_js, str(nbytes), pkt_path,
        ]
    )
    js_pkt = open(pkt_path, "rb").read()
    reader = (
        "import os,sys,termios,tty,time,select\n"
        f"out,done,want={out_path!r},{done_path!r},{want_len}\n"
        "fd=sys.stdin.fileno()\n"
        "old=termios.tcgetattr(fd); tty.setraw(fd)\n"
        "sys.stdout.write('\\x1b[?2004hREADY_1M1\\r\\n'); sys.stdout.flush()\n"
        "time.sleep(0.2)\n"
        "buf=bytearray()\n"
        "dl=time.monotonic()+20.0\n"
        "while len(buf)<want and time.monotonic()<dl:\n"
        "  r,_,_=select.select([fd],[],[],0.1)\n"
        "  if r:\n"
        "    c=os.read(fd, 65536)\n"
        "    if not c: break\n"
        "    buf.extend(c)\n"
        "termios.tcsetattr(fd, termios.TCSADRAIN, old)\n"
        "open(out,'wb').write(buf)\n"
        "open(done,'w').write(str(len(buf)))\n"
    )
    st, _, raw = w.http_req(
        port, "POST", "/api/terminals",
        {"name": "paste-1m1", "rows": 24, "cols": 80, "command": ["python3", "-c", reader]},
        op_cookie,
    )
    assert st == 200, f"#41 1m1 create failed: {st} {raw}"
    sid = json.loads(raw)["session_id"]
    try:
        w.wait_for_text(bm_bin, env, sid, "READY_1M1", 5.0)
        ws = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}", op_cookie)
        try:
            w.ws_send_bin(ws, js_pkt)
            w.ws_send_bin(ws, w.pack_wire(0x20, b"!"))
            # Intentionally invalid single unfragmented >1 MiB UP_PASTE MUST NOT wedge subsequent '?'
            w.ws_send_bin(ws, w.pack_wire(0x22, b"z" * (1024 * 1024 + 1)))
            w.ws_send_bin(ws, w.pack_wire(0x20, b"?"))
            got_len = int(wait_for_file(done_path, 22.0).decode())
            got = open(out_path, "rb").read()
            want = b"\x1b[200~" + (b"a" * nbytes) + b"\x1b[201~!?"
            assert got_len == want_len, f"#41 1m1: got {got_len} B, want {want_len} B"
            assert got == want, f"#41 1m1: mismatch (head={got[:16]!r}, tail={got[-16:]!r})"
        finally:
            ws.close()
    finally:
        subprocess.run([bm_bin, "kill", sid], env=env, check=False)
        subprocess.run([bm_bin, "wait", sid, "--exit", "--timeout", "4000"], env=env, check=False)
    print("PASS regression_41_js_1mib_plus_1_and_bad_envelope_recovery (1048590 B + '?')")


def run_44_large_bootstrap_packet_boundary(w, bm_bin, env, port, op_cookie):
    """#44: Late operator WS attaching after 90KB output gets intact Welcome -> ResizeOwner -> TimedFrame."""
    script = "import sys; sys.stdout.write('A'*90000 + '\\nBOOT_READY\\n'); sys.stdout.flush(); sys.stdin.read()"
    st, _, raw = w.http_req(
        port, "POST", "/api/terminals",
        {"name": "boot-90k", "rows": 24, "cols": 80, "command": ["python3", "-c", script]},
        op_cookie,
    )
    assert st == 200, f"#44 boot-90k create failed: {st} {raw}"
    sid = json.loads(raw)["session_id"]
    try:
        w.wait_for_text(bm_bin, env, sid, "BOOT_READY", 6.0)
        ws = w.ws_connect("127.0.0.1", port, f"/ws/terminal/{sid}", op_cookie)
        buf = bytearray()
        try:
            frames = []
            dl = time.monotonic() + 5.0
            while time.monotonic() < dl and len(frames) < 3:
                frames.extend(w.recv_frames(ws, buf, max(0.05, dl - time.monotonic())))
            assert len(frames) >= 3, f"#44 boot-90k: expected >=3 frames, got {len(frames)}"
            assert frames[0][0] == 0x01, f"#44 boot-90k: first frame tag={frames[0][0]}, want 0x01"
            assert frames[1][0] == 0x05 and frames[1][1] == b"\x06\x01", f"#44 boot-90k: second frame={frames[1]!r}"
            assert frames[2][0] == 0x08, f"#44 boot-90k: third frame tag={frames[2][0]}, want 0x08"
            assert b"BOOT_READY" in frames[2][1], "#44 boot-90k: TimedFrame missing BOOT_READY"
        finally:
            ws.close()
    finally:
        subprocess.run([bm_bin, "kill", sid], env=env, check=False)
        subprocess.run([bm_bin, "wait", sid, "--exit", "--timeout", "4000"], env=env, check=False)
    print("PASS regression_44_large_bootstrap_packet_boundary (90KB -> Welcome, ResizeOwner, TimedFrame)")


def run_all(w, bm_bin, label):
    with tempfile.TemporaryDirectory(prefix=f"bm-w10reg-{label}-") as tmp:
        state_dir = os.path.join(tmp, "state")
        home_dir = os.path.join(tmp, "home")
        proj_dir = os.path.join(tmp, "proj")
        for d in (state_dir, home_dir, proj_dir):
            os.makedirs(d, exist_ok=True)
        env = w.clean_env(HOME=home_dir, XDG_STATE_HOME=state_dir, XDG_CONFIG_HOME=os.path.join(tmp, "cfg"))
        port = w.free_port()
        sp = os.path.join(tmp, "status.json")
        proc = w.start_web(bm_bin, env, proj_dir, port, sp)
        try:
            op_cookie = w.login(port, w.find_token(state_dir, "operator.token"))
            vw_cookie = w.login(port, w.find_token(state_dir, "viewer.token"))
            run_41_paste_ordering(w, bm_bin, env, port, op_cookie, tmp)
            run_41_js_1mib_plus_1_and_bad_envelope_recovery(w, bm_bin, env, port, op_cookie, tmp)
            run_43_cord_rewind(w, bm_bin, env, port, op_cookie, vw_cookie, tmp)
            run_44_resize_veto_and_handoff(w, bm_bin, env, port, op_cookie, tmp)
            run_44_large_bootstrap_packet_boundary(w, bm_bin, env, port, op_cookie)
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
        run_46_persistent_sessions_and_web_cli(w, bm_bin, tmp)


if __name__ == "__main__":
    import sys
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import test_wave10_destination as wmod
    run_all(wmod, os.environ.get("BACKMUX_FULL_BIN", "./backmux"), "full")
