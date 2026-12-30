# tests/test_msg_sender.sh - the pane a backmux msg is sent from
# (src/runtime/msg_sender.c). Sourced by test_backmux.sh, which calls
# register_msg_sender_tests.
#
# A program shared by several panes - an agent's app server, started from
# the first of them - runs commands for all of them, and passes the first
# pane's BACKMUX_ID to each. Here a small server outside every pane plays
# it: the panes' programs connect to it, and it runs each command it is
# given with the first pane's BACKMUX_ID. Only a command that claims a pane
# (BACKMUX_ID) or names one (--as) is traced.

# shared_server SOCK DIR: runs the command in DIR/req.N as DIR/res.N, until
# DIR/stop exists or DIR is removed.
shared_server() {
  as_user python3 - "$1" "$2" <<'PY' &
import os, socket, subprocess, sys, threading, time
path, d = sys.argv[1], sys.argv[2]
s = socket.socket(socket.AF_UNIX); s.bind(path); s.listen(8)
held = []
threading.Thread(target=lambda: [held.append(s.accept()[0]) for _ in iter(int, 1)], daemon=True).start()
n = 0
while os.path.isdir(d) and not os.path.exists(os.path.join(d, "stop")):  # a failed test leaves no stop file
    req = os.path.join(d, "req.%d" % n)
    if not os.path.exists(req):
        time.sleep(0.05); continue
    time.sleep(0.05)
    p = subprocess.run(["sh", "-c", open(req).read()], capture_output=True, text=True)
    with open(os.path.join(d, "res.%d.tmp" % n), "w") as f: f.write("rc=%d\n%s%s" % (p.returncode, p.stdout, p.stderr))
    os.rename(os.path.join(d, "res.%d.tmp" % n), os.path.join(d, "res.%d" % n))
    n += 1
PY
}

# serve DIR N COMMAND: the server's answer to COMMAND, its Nth.
serve() {
  local i
  printf '%s' "$3" >"$1/req.$2"
  for i in $(seq 1 100); do [ -f "$1/res.$2" ] && break; sleep 0.1; done
  cat "$1/res.$2" 2>/dev/null
}

test_msg_sender_shared_program() {
  unix_sockets_only || return $?
  command -v python3 >/dev/null || { skip "no python3"; return; }
  local adir
  adir=$(actor_dir) || return 1
  local d="$adir/shared" sock="$adir/shared.sock" ida out n
  mkdir -p "$d" && actor_chown "$d"
  shared_server "$sock" "$d"
  for n in $(seq 1 50); do [ -S "$sock" ] && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" -dt --name rcv -- sh -c 'echo ready; while IFS= read -r line; do echo "GOT $line"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait rcv --match ready --timeout 5000 >/dev/null || return 1
  local client="import socket,sys,time; c=socket.socket(socket.AF_UNIX); c.connect(sys.argv[1]); print('UP', flush=True); time.sleep(600)"
  ida=$("$BACKMUX_TEST_BIN" -dt --name pa -- python3 -c "$client" "$sock") || return 1
  "$BACKMUX_TEST_BIN" wait pa --match UP --timeout 5000 >/dev/null || return 1
  ida=$(printf '%s\n' "$ida" | sed -n '/^[0-9a-f]\{12\}$/p')
  # one pane connected: the message is from it, whatever BACKMUX_ID says
  out=$(serve "$d" 0 "BACKMUX_ID=000000000000 '$BACKMUX_TEST_REAL_BIN' msg rcv one")
  case "$out" in rc=0*) ;; *) echo "msg from the shared program failed: $out" >&2; return 1 ;; esac
  "$BACKMUX_TEST_BIN" wait rcv --regex '^GOT \[msg from pa to rcv; reply: backmux msg --as rcv pa "\.\.\."\] one ─── \[end msg from pa\] ───$' --timeout 5000 >/dev/null ||
    { echo "not sent as pa" >&2; "$BACKMUX_TEST_BIN" screenshot rcv >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --name pb -- python3 -c "$client" "$sock" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait pb --match UP --timeout 5000 >/dev/null || return 1
  # two: refused, naming both, even with the first pane's BACKMUX_ID
  out=$(serve "$d" 1 "BACKMUX_ID=$ida '$BACKMUX_TEST_REAL_BIN' msg rcv two")
  case "$out" in rc=1*"several panes share (pa, pb)"*|rc=1*"several panes share (pb, pa)"*) ;;
    *) echo "two panes sharing a program were not refused: $out" >&2; return 1 ;; esac
  # --as picks one of them, and only one of them
  out=$(serve "$d" 2 "BACKMUX_ID=$ida '$BACKMUX_TEST_REAL_BIN' msg --as pb rcv three")
  case "$out" in rc=0*) ;; *) echo "msg --as pb failed: $out" >&2; return 1 ;; esac
  "$BACKMUX_TEST_BIN" wait rcv --regex '^GOT \[msg from pb to rcv; reply: backmux msg --as rcv pb "\.\.\."\] three ─── \[end msg from pb\] ───$' --timeout 5000 >/dev/null ||
    { echo "not sent as pb" >&2; "$BACKMUX_TEST_BIN" screenshot rcv >&2; return 1; }
  out=$(serve "$d" 3 "'$BACKMUX_TEST_REAL_BIN' msg --as rcv rcv four")
  case "$out" in rc=1*"is not a pane this command runs for"*) ;; *) echo "msg --as a pane it does not run for was sent: $out" >&2; return 1 ;; esac
  # with no ancestor or pane claim, socket peers do not choose a sender
  # for a shell under ssh or tmux outside every pane.
  out=$(serve "$d" 4 "env -u BACKMUX_ID -u BACKMUX_NAME '$BACKMUX_TEST_REAL_BIN' msg rcv five")
  case "$out" in rc=0*) ;; *) echo "msg with no pane claimed failed: $out" >&2; return 1 ;; esac
  "$BACKMUX_TEST_BIN" wait rcv --regex '^GOT \[msg from [a-z0-9_-]+ to rcv; .*\] five ─── \[end msg from [a-z0-9_-]+\] ───$' --timeout 5000 >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" screenshot rcv | grep -Eq 'msg from (pa|pb) to rcv; .*five'; then echo "traced with no pane claimed" >&2; return 1; fi
  touch "$d/stop"
  "$BACKMUX_TEST_BIN" end rcv pa pb >/dev/null 2>&1 || true
}

# Inside a pane, the pane is the sender, whatever BACKMUX_ID says, and
# --as must name it.
test_msg_sender_inside_a_pane() {
  "$BACKMUX_TEST_BIN" -dt --name rcv2 -- sh -c 'echo ready; while IFS= read -r line; do echo "GOT $line"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait rcv2 --match ready --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name inner -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send inner --text "BACKMUX_ID=000000000000 '$BACKMUX_TEST_REAL_BIN' msg rcv2 hi; env -u BACKMUX_ID -u BACKMUX_NAME sh -c '\"$BACKMUX_TEST_REAL_BIN\" msg rcv2 nested'; '$BACKMUX_TEST_REAL_BIN' msg --as rcv2 rcv2 no; exit" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait inner --timeout 5000 >/dev/null 2>&1
  "$BACKMUX_TEST_BIN" wait rcv2 --regex '^GOT \[msg from inner to rcv2; reply: backmux msg --as rcv2 inner "\.\.\."\] hi ─── \[end msg from inner\] ───$' --timeout 5000 >/dev/null ||
    { echo "not sent as inner" >&2; "$BACKMUX_TEST_BIN" screenshot rcv2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait rcv2 --regex '^GOT \[msg from inner to rcv2; .*\] nested ─── \[end msg from inner\] ───$' --timeout 5000 >/dev/null ||
    { echo "missing nested sender" >&2; "$BACKMUX_TEST_BIN" screenshot rcv2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" logs inner | grep -q 'this command runs in inner, not rcv2' || { "$BACKMUX_TEST_BIN" logs inner >&2; return 1; }
  "$BACKMUX_TEST_BIN" end rcv2 >/dev/null 2>&1 || true
}

test_msg_terminal_delivery_ids() {
  as_user env BACKMUX_TEST_BIN="$BACKMUX_TEST_REAL_BIN" python3 - <"$(dirname "${BASH_SOURCE[0]}")/test_terminal_message_ids.py"
}

test_agy_messages() {
  as_user env BACKMUX_TEST_BIN="$BACKMUX_TEST_REAL_BIN" python3 - <"$(dirname "${BASH_SOURCE[0]}")/test_agy_messages.py"
}

test_msg_header_prefers_mcp_when_attached() {
  local rid store dead_pid
  "$BACKMUX_TEST_BIN" -dt --name recv_p -- sh -c 'echo ready; while IFS= read -r line; do echo "GOT $line"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait recv_p --match ready --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name sender_p -- /bin/sh >/dev/null || return 1
  rid=$("$BACKMUX_TEST_BIN" inspect recv_p | python3 -c 'import json,sys; d=json.load(sys.stdin); d=d[0] if isinstance(d,list) else d; print(d.get("id") or d.get("Id"))') || return 1
  store="${XDG_STATE_HOME:-$HOME/.local/state}/backmux"
  printf '%s\n' "$$" >"$store/console/$rid.mcp" || return 1
  "$BACKMUX_TEST_BIN" send sender_p --text "'$BACKMUX_TEST_REAL_BIN' msg recv_p via_mcp" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait recv_p --regex '^GOT \[msg from sender_p to recv_p; reply with the backmux_msg tool to sender_p\] via_mcp ─── \[end msg from sender_p\] ───$' --timeout 5000 >/dev/null ||
    { echo "missing backmux_msg header with live .mcp marker" >&2; "$BACKMUX_TEST_BIN" screenshot recv_p >&2; return 1; }
  dead_pid=$(python3 -c 'import subprocess; p=subprocess.Popen(["true"]); p.wait(); print(p.pid)') || return 1
  printf '%s\n' "$dead_pid" >"$store/console/$rid.mcp" || return 1
  "$BACKMUX_TEST_BIN" send sender_p --text "'$BACKMUX_TEST_REAL_BIN' msg recv_p via_cli" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait recv_p --regex '^GOT \[msg from sender_p to recv_p; reply: backmux msg --as recv_p sender_p "\.\.\."\] via_cli ─── \[end msg from sender_p\] ───$' --timeout 5000 >/dev/null ||
    { echo "stale .mcp marker should fall back to CLI header" >&2; "$BACKMUX_TEST_BIN" screenshot recv_p >&2; return 1; }
  rm -f "$store/console/$rid.mcp"
  "$BACKMUX_TEST_BIN" end recv_p sender_p >/dev/null 2>&1 || true
}

test_msg_pty_closing_divider() {
  # Verify bracketed-paste PTY injection places the closing divider on its own
  # bottom rule line, cleanly separated from subsequent user input.
  "$BACKMUX_TEST_BIN" -dt --size 120 24 --name bp_recv -- python3 -c '
import os, sys, tty
tty.setraw(0)
os.write(1, b"\x1b[?2004hREADY\r\n")
buf = b""
while b"\x1b[201~" not in buf:
    buf += os.read(0, 1)
os.write(1, b"PASTE_END\r\n")
while b"USER_AFTER\r" not in buf:
    buf += os.read(0, 1)
text = buf.decode("utf-8", "replace").replace("\x1b[200~", "<P>").replace("\x1b[201~", "</P>")
for line in text.replace("\r", "\n").splitlines():
    if line:
        os.write(1, (line + "\r\n").encode())
os.write(1, b"DONE\r\n")
' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait bp_recv --match READY --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name bp_sender -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send bp_sender --text "'$BACKMUX_TEST_REAL_BIN' msg bp_recv --no-enter 'first line'" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait bp_recv --match PASTE_END --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot bp_recv >&2; return 1; }
  "$BACKMUX_TEST_BIN" send bp_recv --text 'USER_AFTER' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait bp_recv --match DONE --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot bp_recv >&2; return 1; }
  "$BACKMUX_TEST_BIN" screenshot bp_recv | grep -qx '─── \[end msg from bp_sender\] ───' ||
    { echo "missing standalone bottom divider line" >&2; "$BACKMUX_TEST_BIN" screenshot bp_recv >&2; return 1; }
  "$BACKMUX_TEST_BIN" screenshot bp_recv | grep -qx '</P>USER_AFTER' ||
    { echo "subsequent user input was not separated by closing paste/divider" >&2; "$BACKMUX_TEST_BIN" screenshot bp_recv >&2; return 1; }
  "$BACKMUX_TEST_BIN" end bp_recv bp_sender >/dev/null 2>&1 || true
}

test_msg_sender_siblings() {
  as_user env BACKMUX_TEST_BIN="$BACKMUX_TEST_REAL_BIN" python3 - <"$(dirname "${BASH_SOURCE[0]}")/test_msg_sender_siblings.py"
}

test_msg_sender_policy() {
  local root out
  root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd) || return 1
  out=$(actor_dir) || return 1
  as_user cc -std=c11 -Wall -Wextra -Werror "$root/tests/msg_sender_policy_test.c" -o "$out/sender-policy" || return 1
  as_user "$out/sender-policy" || return 1
  if [ "$(uname -s)" = Darwin ]; then
    as_user cc -std=c11 -Wall -Wextra -Werror -I"$root/include" \
      "$root/tests/unix_peers_test.c" "$root/src/platform/unix_peers.c" -o "$out/unix-peers" || return 1
    as_user "$out/unix-peers" || return 1
  elif [ "$(uname -s)" = Linux ]; then
    as_user cc -std=c11 -Wall -Wextra -Werror -ffunction-sections -fdata-sections -I"$root/include" \
      "$root/tests/unix_peers_test.c" "$root/src/platform/unix_peers.c" \
      "$root/src/platform/process.c" "$root/src/core/util.c" -Wl,--gc-sections -o "$out/unix-peers" || return 1
    as_user "$out/unix-peers" || return 1
  fi
}

register_msg_sender_tests() {
  run_test "msg: shared daemon recognition and socket ownership" test_msg_sender_policy
  run_test "msg: managed app server verifies sibling pane socket ownership" test_msg_sender_siblings
  run_test "Antigravity sends queued Backmux messages during the current turn" test_agy_messages
  run_test "Terminal delivery IDs remain unique after collisions and restarts" test_msg_terminal_delivery_ids
  run_test "msg: from a program several panes share, the sender is the one connected pane, or --as among several" test_msg_sender_shared_program
  run_test "msg: inside a pane, the pane is the sender whatever BACKMUX_ID says" test_msg_sender_inside_a_pane
  run_test "msg: terminal pane header prefers backmux_msg when a live .mcp marker exists" test_msg_header_prefers_mcp_when_attached
  run_test "msg: injected PTY payload closes with bottom divider separating subsequent input" test_msg_pty_closing_divider
}
