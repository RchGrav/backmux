# tests/test_event_waits.sh - waits that block on events, not timers: a
# process's console (idle, at the program's exit, for a message's sender),
# the end of a foreground launch whose console closed, and remote link
# waiting for its link. Sourced by test_backmux.sh, which calls
# register_event_wait_tests; it uses the helpers of test_backmux.sh and
# test_link.sh. Why a file of its own: the 500-line rule (AGENTS.md).

# The console's process: the parent of the program's process.
broker_pid_of() {
  local record pid
  record=$(record_path "$1") || return 1
  pid=$(sed -n 's/.*"pid":[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$record" | head -n1)
  [ -n "$pid" ] && ps -o ppid= -p "$pid" | tr -d ' '
}

# Voluntary context switches of every thread of a process (Linux /proc).
switches_of() {
  cat /proc/"$1"/task/*/status 2>/dev/null | awk '/^voluntary_ctxt_switches:/ {n += $2} END {print n + 0}'
}

# An idle console sleeps until something happens. Its loop woke once a
# second, so 3 idle seconds cost at least 3 switches.
test_idle_console_waits_on_events() {
  [ "$(uname -s)" = Linux ] || skip "voluntary context switches are counted from Linux /proc"
  local id broker before after
  id=$("$BACKMUX_TEST_BIN" -dt --name idlecon -- sleep 30 2>/dev/null | head -n1) || return 1
  broker=$(broker_pid_of "$id") || { echo "no console process for $id" >&2; return 1; }
  sleep 1
  before=$(switches_of "$broker")
  sleep 3
  after=$(switches_of "$broker")
  "$BACKMUX_TEST_BIN" end idlecon >/dev/null 2>&1 || true
  echo "  idle console: $((after - before)) switches in 3 s" >&2
  [ $((after - before)) -le 1 ]
}

# A program on pipes (-i) that exits 0.3 s after its start while a child it
# started still holds its output pipe: the exit wakes the console, which
# reads the child's output until one second passes with none, then records
# the exit (1.3 s). Its loop found the exit at its next 1 s wake (2 s).
test_pipe_console_learns_of_the_exit() {
  command -v python3 >/dev/null 2>&1 || skip "python3 is not installed"
  "$BACKMUX_TEST_BIN" -di --name heldexit -- sh -c 'sleep 4 & sleep 0.3; exit 3' >/dev/null 2>&1 || return 1
  python3 - "$BACKMUX_TEST_BIN" <<'PY'
import subprocess, sys, time
start = time.monotonic()
p = subprocess.run([sys.argv[1], "wait", "heldexit", "--exit", "--timeout", "8000"], capture_output=True, text=True)
took = time.monotonic() - start
print(f"  exit {p.stdout.strip()} recorded after {took:.2f} s {p.stderr.strip()}", file=sys.stderr)
sys.exit(0 if p.stdout.strip() == "3" and took < 1.7 else 1)
PY
}

# A message from a sender with no record yet waits up to 2 s for one. A
# record written in that time wakes the console, which names the sender;
# with none, it delivers unnamed at 2 s. The wait looked every 50 ms, so 2 s
# cost about 40 switches (counted on Linux, from /proc). The request is sent
# directly, as a sender that messages the moment it starts would send it
# before its record exists.
test_msg_waits_on_the_sender_record() {
  command -v python3 >/dev/null 2>&1 || skip "python3 is not installed"
  local id broker
  id=$("$BACKMUX_TEST_BIN" -dt --name msgrcv -- cat 2>/dev/null | head -n1) || return 1
  broker=$(broker_pid_of "$id") || { echo "no console process for $id" >&2; return 1; }
  [ -S "$HOME/.local/state/backmux/console/$id.sock" ] || skip "the request is sent over a console socket (not FIFO)"
  python3 - "$BACKMUX_TEST_BIN" "$HOME/.local/state/backmux/console" "$id" "$broker" <<'PY' || return 1
import os, socket, struct, subprocess, sys, threading, time
bm, console_dir, rid, broker = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]

def switches():
    if not sys.platform.startswith("linux"):
        return 0
    n = 0
    for tid in os.listdir(f"/proc/{broker}/task"):
        for line in open(f"/proc/{broker}/task/{tid}/status"):
            if line.startswith("voluntary_ctxt_switches:"):
                n += int(line.split()[1])
    return n

def msg(sender, text):
    req = f"msg from={sender.encode().hex()}\n{text.encode().hex()}".encode()
    s = socket.socket(socket.AF_UNIX)
    here = os.getcwd()
    os.chdir(console_dir)  # the socket's short name keeps within sun_path
    try:
        s.connect(f"{rid}.sock")
    finally:
        os.chdir(here)
    s.sendall(b"holdctl1" + struct.pack(">I", len(req)) + req)
    s.settimeout(10)
    head = b""
    while len(head) < 4:
        head += s.recv(4 - len(head))
    body = b""
    while len(body) < struct.unpack(">I", head)[0]:
        body += s.recv(4096)
    s.close()
    return body.decode().strip()

bad = 0
# 1. Its record appears 0.5 s into the wait.
launch = threading.Timer(0.5, lambda: subprocess.run(
    [bm, "-dt", "--name", "latesend", "--", "sleep", "30"], capture_output=True))
before, start = switches(), time.monotonic()
launch.start()
reply = msg("latesend", "hello from latesend")
took, used = time.monotonic() - start, switches() - before
launch.join()
print(f"  named sender: {reply!r} after {took:.2f} s, {used} switches", file=sys.stderr)
bad |= not reply.startswith("ok") or not 0.4 <= took < 1.9 or used > 15
# 2. No record ever appears.
before, start = switches(), time.monotonic()
reply = msg("nosender", "hello from nobody")
took, used = time.monotonic() - start, switches() - before
print(f"  unknown sender: {reply!r} after {took:.2f} s, {used} switches", file=sys.stderr)
bad |= not reply.startswith("ok") or not 1.9 <= took < 3 or used > 10
sys.exit(bad)
PY
  out_has "latesend" "$BACKMUX_TEST_BIN" screenshot msgrcv || { echo "the message did not name its sender" >&2; return 1; }
  out_has "hello from nobody" "$BACKMUX_TEST_BIN" screenshot msgrcv || { echo "the unnamed message was not delivered" >&2; return 1; }
}

# A foreground launch whose program closes its terminal, then ends 1.4 s
# later. Its console closes 0.5 s after the terminal does; the launch then
# waits for the exit (up to 1 s) on the record folder and the program's exit.
# Between 0.8 s and 1.2 s nothing changes, and the launch does not wake; it
# looked every 100 ms. Linux only: a running macOS session leader keeps its
# terminal, and the count comes from /proc.
test_attach_end_waits_on_events() {
  [ "$(uname -s)" = Linux ] || skip "a running macOS session leader keeps its terminal"
  command -v python3 >/dev/null 2>&1 || skip "python3 is not installed"
  local fifo
  fifo="$(actor_dir)/lateend.fifo" || return 1
  rm -f "$fifo" && as_user mkfifo "$fifo" || return 1
  cat > "$TEST_ROOT/lateend.py" <<'PY'
import os, subprocess, sys, time
bm, fifo = sys.argv[1], sys.argv[2]
def switches(pid):
    n = 0
    for tid in os.listdir(f"/proc/{pid}/task"):
        for line in open(f"/proc/{pid}/task/{tid}/status"):
            if line.startswith("voluntary_ctxt_switches:"):
                n += int(line.split()[1])
    return n
p = subprocess.Popen([bm, "-it", "--name", "lateend", "--", "sh", "-c",
                      f"echo before-closing; echo closing > {fifo}; exec >/dev/null 2>&1 </dev/null; sleep 1.4; exit 4"])
with open(fifo) as f:
    f.read()  # it closes its terminal now
time.sleep(0.8)
before = switches(p.pid)
time.sleep(0.4)
idle = switches(p.pid) - before
print(f"LATEEND rc={p.wait()} idle={idle}", flush=True)
time.sleep(60)
PY
  "$BACKMUX_TEST_BIN" -dt --size 110 12 --name lateattach -- python3 "$TEST_ROOT/lateend.py" "$BACKMUX_TEST_REAL_BIN" "$fifo" </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lateattach --match 'LATEEND rc=' --timeout 15000 || { "$BACKMUX_TEST_BIN" screenshot lateattach >&2; return 1; }
  local line
  line=$("$BACKMUX_TEST_BIN" screenshot lateattach | grep -o 'LATEEND rc=[0-9]* idle=[0-9]*')
  echo "  $line" >&2
  "$BACKMUX_TEST_BIN" kill lateattach >/dev/null 2>&1 || true
  case "$line" in
    "LATEEND rc=4 idle="[01]) return 0 ;;
    *) return 1 ;;
  esac
}

# remote link waits for the link to say linked: a machine whose link takes
# 1.5 s to answer. The status is written whole into the links folder, which
# wakes the wait. From 0.5 s to 1.1 s nothing changes there, and remote link
# does not wake; it looked every 100 ms. Linux only: the count comes from /proc.
test_remote_link_waits_on_events() {
  [ "$(uname -s)" = Linux ] || skip "voluntary context switches are counted from Linux /proc"
  command -v python3 >/dev/null 2>&1 || skip "python3 is not installed"
  link_setup || return 1
  local there="$TEST_ROOT/there" rc=0
  "$BACKMUX_TEST_BIN" remote add slowbox -- sh -c 'case "$*" in *"serve --link"*) sleep 1.5;; esac; exec "$@"' sh \
    env HOME="$there" BACKMUX_TEST_INVOKING_HOME="$there" PATH="$there/bin:/usr/bin:/bin" sh -c >/dev/null || rc=1
  [ "$rc" -eq 0 ] && python3 - "$BACKMUX_TEST_BIN" <<'PY' || rc=1
import os, subprocess, sys, time
def switches(pid):
    n = 0
    for tid in os.listdir(f"/proc/{pid}/task"):
        for line in open(f"/proc/{pid}/task/{tid}/status"):
            if line.startswith("voluntary_ctxt_switches:"):
                n += int(line.split()[1])
    return n
p = subprocess.Popen([sys.argv[1], "remote", "link", "slowbox"], stdout=subprocess.PIPE, text=True)
time.sleep(0.5)
before = switches(p.pid)
time.sleep(0.6)
idle = switches(p.pid) - before
out = p.communicate()[0].strip()
print(f"  remote link: {out!r}, {idle} switches from 0.5 s to 1.1 s", file=sys.stderr)
sys.exit(0 if out.startswith("Linked slowbox: its processes") and idle <= 1 else 1)
PY
  "$BACKMUX_TEST_BIN" remote unlink slowbox >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" remote rm slowbox >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

register_event_wait_tests() {
  run_test "an idle console wakes only for events, not on a timer" test_idle_console_waits_on_events
  run_test "the console learns of the exit from the exit while a child still holds the output pipe" test_pipe_console_learns_of_the_exit
  run_test "a message waiting for its sender's record wakes when the record is written" test_msg_waits_on_the_sender_record
  run_test "a foreground launch waits for a program that closed its terminal on events, not a timer" test_attach_end_waits_on_events
  run_test "remote link waits for its link on events, not a timer" test_remote_link_waits_on_events
}
