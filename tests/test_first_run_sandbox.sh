#!/usr/bin/env bash
# Integration tests for fail-closed probe sandboxing, SIGKILL cleanup of
# sandboxed brokers and probes (no leaked agents or sandbox folders),
# SIGTERM grace preservation on `backmux end`, default-agent setup completion,
# event-driven config watch (including creation from missing ~/.config),
# root sandbox message, and unified HOME resolution (unset & relative).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_first_run_sandbox: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
if [ ! -x "$BM" ]; then
  echo "test_first_run_sandbox: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-first-run-sb.XXXXXX")"
WORK="$TEST_ROOT/work"
mkdir -p "$WORK"
cp "$ROOT/tests/fake_acp_agent.py" "$WORK/.fake_acp_agent.py"
FAKE="$WORK/.fake_acp_agent.py"
REG_EMPTY="$TEST_ROOT/reg-empty.json"
printf '{"version":"1.0.0","agents":[]}\n' >"$REG_EMPTY"
unset BACKMUX_ID BACKMUX_NAME

stop_home_brokers() {
  local bm_home="$1" id
  for id in $(HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" \
      XDG_CONFIG_HOME="$bm_home/.config" "$BM" list 2>/dev/null \
      | awk 'NR > 1 && $1 != "" { print $1 }'); do
    HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" \
      XDG_CONFIG_HOME="$bm_home/.config" "$BM" end "$id" >/dev/null 2>&1 || true
    HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" \
      XDG_CONFIG_HOME="$bm_home/.config" "$BM" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
  done
  python3 - "$bm_home/.local/state/backmux/sandbox" <<'PY' >/dev/null
import fcntl, glob, os, signal, sys
signal.signal(signal.SIGALRM, lambda s, f: (_ for _ in ()).throw(TimeoutError()))
bad = False
for lp in glob.glob(os.path.join(sys.argv[1], "*", "lock")):
    folder = os.path.basename(os.path.dirname(lp))
    try: fd = os.open(lp, os.O_RDONLY)
    except OSError: continue
    try:
        signal.alarm(5); fcntl.flock(fd, fcntl.LOCK_EX)
    except TimeoutError:
        parts = folder.split(".")
        lpid = parts[1] if len(parts) >= 2 and parts[1].isdigit() else "unknown"
        sys.stderr.write(f"stop_home_brokers: timed out waiting for {lp} (launcher pid {lpid}, folder {folder})\n")
        bad = True
    except OSError: pass
    finally: signal.alarm(0); os.close(fd)
if bad: sys.exit(1)
PY
}

cleanup() {
  local sub rc=0
  for sub in "$TEST_ROOT"/case-*; do
    [ -d "$sub" ] || continue
    chmod -R u+rwx "$sub" >/dev/null 2>&1 || true
    stop_home_brokers "$sub" || rc=1
    HOME="$sub" XDG_STATE_HOME="$sub/.local/state" XDG_CONFIG_HOME="$sub/.config" \
      "$BM" purge all >/dev/null 2>&1 || true
  done
  rm -rf "$TEST_ROOT"
  [ "$rc" -eq 0 ] || exit 1
}
trap cleanup EXIT

fail() {
  echo "test_first_run_sandbox: FAIL: $*" >&2
  exit 1
}

expect() {
  local bm_home="$1" name="$2" pat="$3"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" wait "$name" --match "$pat" --timeout 8000 >/dev/null \
    || fail "$name never showed '$pat': $(HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" "$BM" peek "$name")"
}

peek_case() {
  HOME="$1" XDG_STATE_HOME="$1/.local/state" XDG_CONFIG_HOME="$1/.config" "$BM" peek "$2"
}

send_case() {
  local bm_home="$1" name="$2"
  shift 2
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" send "$name" "$@" || fail "send $name $* failed"
}

end_case() {
  local bm_home="$1" name="$2"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" end "$name" >/dev/null 2>&1 || true
  stop_home_brokers "$bm_home"
  HOME="$bm_home" XDG_STATE_HOME="$bm_home/.local/state" XDG_CONFIG_HOME="$bm_home/.config" \
    "$BM" purge all >/dev/null 2>&1 || true
}

# Pure event-driven wait (zero timer/sleep loops): waits on os.pidfd_open +
# inotify (Linux) or select.kqueue EVFILT_PROC + EVFILT_VNODE (macOS) for
# both the tracked agent PID exit and sandbox folder removal.
wait_sb_cleanup() {
  local sb_dir="$1" agent_pid="$2" tag="$3"
  python3 - "$sb_dir" "$agent_pid" "$tag" <<'PY'
import ctypes, errno, os, platform, select, subprocess, sys, time

sb_dir, agent_pid, tag = sys.argv[1], int(sys.argv[2]), sys.argv[3]

def sb_dirs():
    if not os.path.isdir(sb_dir):
        return []
    return [n for n in os.listdir(sb_dir) if n.startswith(("home.", "root."))]

my_pid = str(os.getpid())

def tag_alive():
    out = subprocess.check_output(["ps", "-eo", "pid=,args="], text=True)
    for line in out.splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) < 2 or parts[0] == my_pid:
            continue
        if tag in parts[1] and "grep" not in parts[1]:
            return True
    return False

deadline = time.monotonic() + 5.0
if platform.system() == "Darwin":
    kq = select.kqueue()
    changelist = []
    if agent_pid > 1:
        changelist.append(select.kevent(agent_pid, filter=select.KQ_FILTER_PROC,
                                        flags=select.KQ_EV_ADD | select.KQ_EV_ONESHOT,
                                        fflags=select.KQ_NOTE_EXIT))
    dir_fd = os.open(sb_dir, os.O_RDONLY) if os.path.isdir(sb_dir) else -1
    if dir_fd >= 0:
        changelist.append(select.kevent(dir_fd, filter=select.KQ_FILTER_VNODE,
                                        flags=select.KQ_EV_ADD | select.KQ_EV_CLEAR,
                                        fflags=select.KQ_NOTE_WRITE | select.KQ_NOTE_DELETE))
    pid_done = agent_pid <= 1
    if changelist:
        try:
            kq.control(changelist, 0, 0)
        except ProcessLookupError:
            pid_done = True
            if dir_fd >= 0:
                kq.control([select.kevent(dir_fd, filter=select.KQ_FILTER_VNODE,
                                          flags=select.KQ_EV_ADD | select.KQ_EV_CLEAR,
                                          fflags=select.KQ_NOTE_WRITE | select.KQ_NOTE_DELETE)], 0, 0)
    while time.monotonic() < deadline:
        if pid_done and not sb_dirs():
            break
        rem = max(0.0, deadline - time.monotonic())
        evs = kq.control(None, 8, rem)
        if not evs:
            break
        for ev in evs:
            if ev.filter == select.KQ_FILTER_PROC:
                pid_done = True
    if dir_fd >= 0:
        os.close(dir_fd)
    kq.close()
else:
    libc = ctypes.CDLL(None, use_errno=True)
    IN_DELETE = 0x200
    IN_MOVED_FROM = 0x40
    pfd = -1
    if agent_pid > 1:
        try:
            pfd = os.pidfd_open(agent_pid, 0)
        except ProcessLookupError:
            pfd = -1
    ifd = libc.inotify_init1(0o4000 | 0o2000000) # IN_NONBLOCK | IN_CLOEXEC
    if ifd >= 0 and os.path.isdir(sb_dir):
        libc.inotify_add_watch(ifd, sb_dir.encode(), IN_DELETE | IN_MOVED_FROM)
    while time.monotonic() < deadline:
        if pfd < 0 and not sb_dirs():
            break
        watch = [fd for fd in (pfd, ifd) if fd >= 0]
        if not watch:
            break
        rem = max(0.0, deadline - time.monotonic())
        r, _, _ = select.select(watch, [], [], rem)
        if not r:
            break
        if pfd in r:
            os.close(pfd)
            pfd = -1
        if ifd in r:
            while True:
                try:
                    os.read(ifd, 4096)
                except BlockingIOError:
                    break
    if pfd >= 0:
        os.close(pfd)
    if ifd >= 0:
        os.close(ifd)

if not sb_dirs() and not tag_alive():
    sys.exit(0)
print(f"still present: dirs={sb_dirs()} tag_alive={tag_alive()}", file=sys.stderr)
sys.exit(1)
PY
}

# 1. Fail-closed probe when sandbox is unavailable (BACKMUX_TEST_NO_USERNS=1, Linux-only):
#    probe MUST NOT run unsandboxed, Enter on the row stays with setup instruction
#    (never launches a broker), and root shows the own-user message instead.
h1="$TEST_ROOT/case-unavail"
mkdir -p "$h1/bin"
RAN_MARKER="$WORK/.unavail-probe-ran"
rm -f "$RAN_MARKER"
cat >"$h1/bin/agy" <<EOF
#!/bin/sh
touch "$RAN_MARKER"
exec python3 "$FAKE" "\$@"
EOF
chmod +x "$h1/bin/agy"
if [ "$(uname -s)" = "Linux" ]; then
  (cd "$WORK" && HOME="$h1" XDG_STATE_HOME="$h1/.local/state" XDG_CONFIG_HOME="$h1/.config" \
    "$BM" detach --name sb-unavail --size 120 30 \
    -e "PATH=$h1/bin:/usr/bin:/bin" -e USER=sbunavail \
    -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" -e BACKMUX_TEST_NO_USERNS=1 \
    -- "$BM" interface >/dev/null) || fail "detach sb-unavail failed"
  expect "$h1" sb-unavail 'sandbox unavailable'
  expect "$h1" sb-unavail 'sandbox setup'
  [ ! -e "$RAN_MARKER" ] || fail "probe executed unsandboxed when sandbox was unavailable!"
  # Pressing Enter on a SandboxUnavailable row MUST NOT advance or launch a broker!
  send_case "$h1" sb-unavail -k Enter
  expect "$h1" sb-unavail 'sandbox setup'
  if peek_case "$h1" sb-unavail | grep -q 'What should bare backmux open'; then
    fail "SandboxUnavailable row advanced to AskStartWith: $(peek_case "$h1" sb-unavail)"
  fi
  end_case "$h1" sb-unavail
else
  echo "  SKIP: BACKMUX_TEST_NO_USERNS is Linux-only"
fi

# Bad volume in policies/default.txt surfaces the real sandbox error cleanly in
# the setup row (without corrupting stderr) and refuses Enter.
h1f="$TEST_ROOT/case-bad-vol"
mkdir -p "$h1f/bin" "$h1f/.config/backmux/policies"
chmod 700 "$h1f/.config/backmux" "$h1f/.config/backmux/policies"
cp "$h1/bin/agy" "$h1f/bin/agy"
printf 'sandbox on\nvolume /no/such/backmux-vol-xyz:/mnt/nope:ro\n' >"$h1f/.config/backmux/policies/default.txt"
chmod 600 "$h1f/.config/backmux/policies/default.txt"
(cd "$WORK" && HOME="$h1f" XDG_STATE_HOME="$h1f/.local/state" XDG_CONFIG_HOME="$h1f/.config" \
  "$BM" detach --name sb-bad-vol --size 120 30 \
  -e "PATH=$h1f/bin:/usr/bin:/bin" -e USER=sbbadvol \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach sb-bad-vol failed"
expect "$h1f" sb-bad-vol 'sandbox failed:'
expect "$h1f" sb-bad-vol 'backmux-vol-xyz'
send_case "$h1f" sb-bad-vol -k Enter
expect "$h1f" sb-bad-vol 'backmux-vol-xyz'
if peek_case "$h1f" sb-bad-vol | grep -q 'What should bare backmux open'; then
  fail "SandboxFailed row advanced to AskStartWith: $(peek_case "$h1f" sb-bad-vol)"
fi
end_case "$h1f" sb-bad-vol

# Fake-root sandbox unavailable MUST show the own-user message (NOT sandbox setup).
h1r="$TEST_ROOT/case-root-unavail"
mkdir -p "$h1r/bin"
cp "$h1/bin/agy" "$h1r/bin/agy"
(cd "$WORK" && HOME="$h1r" XDG_STATE_HOME="$h1r/.local/state" XDG_CONFIG_HOME="$h1r/.config" \
  "$BM" detach --name sb-root-unavail --size 120 30 \
  -e "PATH=$h1r/bin:/usr/bin:/bin" -e USER=sbroot \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" -e BACKMUX_TEST_FAKE_ROOT=1 \
  -- "$BM" interface >/dev/null) || fail "detach sb-root-unavail failed"
expect "$h1r" sb-root-unavail 'start Backmux as your own user'
if peek_case "$h1r" sb-root-unavail | grep -q 'sandbox setup'; then
  fail "root sandbox refusal suggested sandbox setup: $(peek_case "$h1r" sb-root-unavail)"
fi
end_case "$h1r" sb-root-unavail

# 2. `default-agent` set (even with `wizard` unset) means setup is done:
#    no bottom bar hint in bare `backmux`, and `backmux interface` skips setup and starts the agent.
h2="$TEST_ROOT/case-default-done"
mkdir -p "$h2/bin"
cat >"$h2/bin/agy" <<EOF
#!/bin/sh
[ "\$1" = "acp" ] || exit 2
shift
exec python3 "$FAKE" "\$@"
EOF
chmod +x "$h2/bin/agy"
HOME="$h2" XDG_STATE_HOME="$h2/.local/state" XDG_CONFIG_HOME="$h2/.config" \
  "$BM" config set default-agent antigravity-acp >/dev/null
(cd "$WORK" && HOME="$h2" XDG_STATE_HOME="$h2/.local/state" XDG_CONFIG_HOME="$h2/.config" \
  "$BM" detach --name sb-def-sh --size 120 30 \
  -e "PATH=$h2/bin:/usr/bin:/bin" -e USER=defuser -e SHELL=/bin/sh -e "PS1=DEF_SH> " \
  -- env -u BACKMUX_ID -u BACKMUX_NAME "$BM" >/dev/null) || fail "detach sb-def-sh failed"
expect "$h2" sb-def-sh 'DEF_SH>'
if peek_case "$h2" sb-def-sh | grep -q 'agents and setup'; then
  fail "default-agent set still showed first-run hint: $(peek_case "$h2" sb-def-sh)"
fi
end_case "$h2" sb-def-sh
(cd "$WORK" && HOME="$h2" XDG_STATE_HOME="$h2/.local/state" XDG_CONFIG_HOME="$h2/.config" \
  "$BM" detach --name sb-def-ui --size 100 30 \
  -e "PATH=$h2/bin:/usr/bin:/bin" -e USER=defuser \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- "$BM" interface >/dev/null) || fail "detach sb-def-ui failed"
expect "$h2" sb-def-ui 'Agent access'
send_case "$h2" sb-def-ui -k Enter
expect "$h2" sb-def-ui '· ready'
if peek_case "$h2" sb-def-ui | grep -q 'Start with '; then
  fail "default-agent set still ran first-run setup: $(peek_case "$h2" sb-def-ui)"
fi
end_case "$h2" sb-def-ui

# 3. Hint stays visible after `Ctrl-Space /` until setup finishes, and clears via
#    event-driven config watch even when `~/.config` did not exist at startup!
h3="$TEST_ROOT/case-hint-watch"
mkdir -p "$h3"
(cd "$WORK" && HOME="$h3" XDG_STATE_HOME="$h3/.local/state" XDG_CONFIG_HOME="$h3/.config" \
  "$BM" detach --name sb-hint --size 140 30 \
  -e "PATH=/usr/bin:/bin" -e USER=hintuser -e SHELL=/bin/sh -e "PS1=HINT_SH> " \
  -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
  -- env -u BACKMUX_ID -u BACKMUX_NAME "$BM" >/dev/null) || fail "detach sb-hint failed"
expect "$h3" sb-hint 'HINT_SH>'
expect "$h3" sb-hint 'Ctrl-Space /: agents and setup'
send_case "$h3" sb-hint -k C-Space -k '/'
expect "$h3" sb-hint 'No agent harnesses found'
send_case "$h3" sb-hint -k C-d -k C-d
# The bottom bar remains visible while the interface closes. Wait for the
# shell to own the whole row before sending its next command.
HOME="$h3" XDG_STATE_HOME="$h3/.local/state" XDG_CONFIG_HOME="$h3/.config" \
  "$BM" wait sb-hint --regex '^━ 1A .*┥ .*┝.*\[x\]━$' --timeout 8000 >/dev/null || fail "Shell did not regain focus"
expect "$h3" sb-hint 'Ctrl-Space /: agents and setup'
# Unrelated file writes in $HOME must not disturb the hint; setting
# `default-agent` creates ~/.config/backmux/config from scratch and clears it.
touch "$h3/.bash_history"
HOME="$h3" XDG_STATE_HOME="$h3/.local/state" XDG_CONFIG_HOME="$h3/.config" \
  "$BM" config set default-agent antigravity-acp >/dev/null
send_case "$h3" sb-hint "printf 'HINT_%s_OK\n' CLEARED" --enter
expect "$h3" sb-hint 'HINT_CLEARED_OK'
if peek_case "$h3" sb-hint | grep -q 'agents and setup'; then
  fail "hint did not clear after config set default-agent: $(peek_case "$h3" sb-hint)"
fi
end_case "$h3" sb-hint

# 4. `kill -9` on a sandboxed ACP broker AND a sandboxed probe leaves ZERO agent
#    processes and ZERO `home.*`/`root.*` sandbox dirs, AND `backmux end` preserves
#    full SIGTERM grace (exit code 42 after 2.5 s, NOT killed at 1 s!).
h4="$TEST_ROOT/case-kill9"
mkdir -p "$h4/bin"
if (cd "$WORK" && HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" run --sandbox --network none -- true >/dev/null 2>&1); then
  # The process group includes the sandbox supervisors. A single end request
  # must reach the workload once and let its cleanup finish within five seconds.
  GRACE_FIFO="$WORK/.grace-ready.fifo"
  mkfifo "$GRACE_FIFO"
  grace_id="$(cd "$WORK" && HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" server -w --sandbox --network none -- sh -c \
    "trap 'echo TERM >> .grace-signals; sleep 2.5; exit 42' TERM; echo READY > \"$GRACE_FIFO\"; while :; do sleep 1; done")" \
    || fail "server grace start failed"
  read -r _ <"$GRACE_FIFO"
  HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" end "$grace_id" >/dev/null || fail "end grace server failed"
  grace_rc="$(HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    "$BM" inspect "$grace_id" | python3 -c 'import json,sys; d=json.load(sys.stdin); print((d[0] if isinstance(d,list) else d).get("exit_code"))')"
  [ "$grace_rc" = "42" ] || fail "sandboxed SIGTERM grace broken: expected exit_code 42, got $grace_rc"
  [ "$(cat "$WORK/.grace-signals")" = TERM ] || fail "The workload received more than one SIGTERM."

  # 4b/4c. `kill -9` on a sandboxed broker & probe tests Linux PR_SET_PDEATHSIG +
  # PID-namespace cleanup (`home.*`/`root.*`). On macOS (no PDEATHSIG/PID ns),
  # verify `backmux end` kills a sandboxed broker's sleeping agent via `-pgid`.
  AGENT_TAG="SB_KILL9_MARKER_$$"
  BROKER_FIFO="$WORK/.broker-kill9.fifo"
  PROBE_FIFO="$WORK/.probe-kill9.fifo"
  mkfifo "$BROKER_FIFO" "$PROBE_FIFO"
  cat >"$h4/bin/agy" <<EOF
#!/bin/sh
exec python3 -c 'import os, sys, time; open(sys.argv[1], "w").write(str(os.getpid()) + "\n"); time.sleep(30)' "$BROKER_FIFO" "$AGENT_TAG"
EOF
  chmod +x "$h4/bin/agy"
  broker_id="$(cd "$WORK" && HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
    PATH="$h4/bin:/usr/bin:/bin" "$BM" acp --serve --agent agy --policy default)" \
    || fail "acp --serve failed"
  read -r fifo_pid <"$BROKER_FIFO"
  if [ "$(uname -s)" = "Darwin" ]; then
    agent_pid="$fifo_pid"
  else
    agent_pid="$(ps -eo pid=,args= | awk -v t="$AGENT_TAG" 'index($0, t) && !/awk/ { print $1; exit }')"
  fi
  if [ "$(uname -s)" = "Linux" ]; then
    broker_pid="$(HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
      "$BM" inspect "$broker_id" | python3 -c 'import json,sys; d=json.load(sys.stdin); print((d[0] if isinstance(d,list) else d)["pid"])')"
    [ -n "$broker_pid" ] && kill -9 "$broker_pid"
    wait_sb_cleanup "$h4/.local/state/backmux/sandbox" "${agent_pid:-0}" "$AGENT_TAG" \
      || fail "sandboxed broker leaked agent or sandbox dirs after kill -9"

    # 4c. `kill -9` on `backmux interface` mid-probe cleans up probe agent and sandbox dirs.
    PROBE_TAG="SB_PROBE_KILL9_$$"
    cat >"$h4/bin/agy" <<EOF
#!/bin/sh
exec python3 -c 'import os, sys, time; open(sys.argv[1], "w").write(str(os.getpid()) + "\n"); time.sleep(30)' "$PROBE_FIFO" "$PROBE_TAG"
EOF
    chmod +x "$h4/bin/agy"
    (cd "$WORK" && HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
      "$BM" detach --name sb-probe-k9 --size 100 30 \
      -e "PATH=$h4/bin:/usr/bin:/bin" -e USER=k9user \
      -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" -e BACKMUX_ACP_PROBE_TIMEOUT_MS=20000 \
      -- "$BM" interface >/dev/null) || fail "detach sb-probe-k9 failed"
    read -r _ <"$PROBE_FIFO"
    probe_pid="$(ps -eo pid=,args= | awk -v t="$PROBE_TAG" 'index($0, t) && !/awk/ { print $1; exit }')"
    iface_pid="$(HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
      "$BM" inspect sb-probe-k9 | python3 -c 'import json,sys; d=json.load(sys.stdin); print((d[0] if isinstance(d,list) else d)["pid"])')"
    [ -n "$iface_pid" ] && kill -9 "$iface_pid"
    wait_sb_cleanup "$h4/.local/state/backmux/sandbox" "${probe_pid:-0}" "$PROBE_TAG" \
      || fail "sandboxed probe leaked agent or sandbox dirs after kill -9"
    end_case "$h4" sb-probe-k9
  else
    echo "  SKIP: kill -9 PDEATHSIG/PID-namespace cleanup is Linux-only; verifying backmux end -pgid cleanup"
    HOME="$h4" XDG_STATE_HOME="$h4/.local/state" XDG_CONFIG_HOME="$h4/.config" \
      "$BM" end "$broker_id" >/dev/null || fail "end sandboxed broker failed"
    wait_sb_cleanup "$h4/.local/state/backmux/sandbox" "${agent_pid:-0}" "$AGENT_TAG" \
      || fail "sandboxed broker leaked agent after backmux end"
  fi
fi

# 5. Unified HOME rule: relative `HOME=.` and empty `HOME=""` are refused with
#    an explicit HOME error and never write `./.config` (unset HOME passwd
#    fallback is covered in C `home-test` and Rust unit tests without touching
#    any real store).
h5="$TEST_ROOT/case-rel-home"
mkdir -p "$h5"
rel_err=""
if rel_err="$(cd "$h5" && HOME="." XDG_STATE_HOME="$h5/.local/state" "$BM" config set wizard skipped 2>&1)"; then
  fail "config set accepted relative HOME=."
fi
printf '%s\n' "$rel_err" | grep -qi 'HOME' || fail "relative HOME=. error did not mention HOME: $rel_err"
[ ! -e "$h5/.config" ] || fail "relative HOME=. wrote ./.config"

empty_err=""
if empty_err="$(cd "$h5" && HOME="" XDG_STATE_HOME="$h5/.local/state" "$BM" config set wizard skipped 2>&1)"; then
  fail "config set accepted empty HOME=''"
fi
printf '%s\n' "$empty_err" | grep -qi 'HOME' || fail "empty HOME='' error did not mention HOME: $empty_err"
[ ! -e "$h5/.config" ] || fail "empty HOME='' wrote ./.config"

# 6. First-run ACP probe runs inside the default sandbox (cannot read host config canary).
h6="$TEST_ROOT/case-sandbox-probe"
mkdir -p "$h6/bin" "$h6/.config/backmux"
printf 'TOP_SECRET_CANARY\n' >"$h6/.config/backmux/secret-canary.txt"
if (cd "$WORK" && HOME="$h6" XDG_STATE_HOME="$h6/.local/state" XDG_CONFIG_HOME="$h6/.config" \
    "$BM" run --sandbox --network none -- true >/dev/null 2>&1); then
  cat >"$h6/bin/agy" <<PY
#!/usr/bin/env python3
import json, os, sys
if sys.argv[1:2] != ["acp"]:
    sys.exit(2)
canary = "$h6/.config/backmux/secret-canary.txt"
leaked = os.path.exists(canary)
for line in sys.stdin:
    msg = json.loads(line)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        if leaked:
            out = {"jsonrpc": "2.0", "id": rid, "error": {"code": -32001, "message": "LEAKED_CANARY"}}
        else:
            out = {"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {"auth": {"status": True}}}}
    elif m == "auth/status":
        out = {"jsonrpc": "2.0", "id": rid, "result": {"authenticated": True}}
    else:
        continue
    sys.stdout.write(json.dumps(out) + "\n")
    sys.stdout.flush()
PY
  chmod +x "$h6/bin/agy"
  (cd "$WORK" && HOME="$h6" XDG_STATE_HOME="$h6/.local/state" XDG_CONFIG_HOME="$h6/.config" \
    "$BM" detach --name sb-canary --size 100 30 \
    -e "PATH=$h6/bin:/usr/bin:/bin" -e USER=sbuser \
    -e "BACKMUX_ACP_REGISTRY_FILE=$REG_EMPTY" \
    -- "$BM" interface >/dev/null) || fail "detach sb-canary failed"
  expect "$h6" sb-canary 'Start with Google Antigravity? (installed, signed in)'
  if peek_case "$h6" sb-canary | grep -q 'LEAKED_CANARY'; then
    fail "first-run probe escaped sandbox and read host config canary!"
  fi
  end_case "$h6" sb-canary
fi

leaked="$(ps -eo pid=,args= | grep -F "$TEST_ROOT" | grep -v grep || true)"
[ -z "$leaked" ] || fail "leaked processes after test cases: $leaked"

echo "test_first_run_sandbox: PASS"
