#!/usr/bin/env bash
# Integration test for operator context features:
# 1. `BACKMUX_ROLE` is stripped from child processes launched by Backmux.
# 2. `backmux open` (with BACKMUX_PANE/BACKMUX_ID unset) opens a command in a
#    visible pane, honors --cwd/--name, refuses invalid flags/inapplicable --cwd,
#    handles short-lived programs cleanly, fails cleanly when no terminal runs,
#    and reopens an ended record in a visible pane.
# 3. Role-aware `backmux help` with BACKMUX_ROLE=operator returns the operator
#    overview (with agent identity header) and real pane/command help while
#    keeping worker help unchanged.
# 4. ACP `--role` validates only `operator`, `backmux interface` delivers the
#    turn-1 `[Backmux operator context]` primer hidden from the UI transcript,
#    and a first prompt arriving via `backmux msg` also receives the primer once.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_operator_context: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_operator_context: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-operator-ctx.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PANE BACKMUX_ROLE

cleanup() {
  local id
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
    "$BM" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
  done
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "test_operator_context: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null || fail "$1 never showed '$2': $("$BM" peek "$1")"
}

# Wait for FILE to hold at least COUNT non-empty lines: inotify on Linux,
# kqueue on macOS. The watch is armed before each check.
wait_file_lines() {
  python3 - "$1" "$2" "${3:-8}" <<'PY' || fail "timed out waiting for $2 lines in $1"
import ctypes, os, select, sys, time
path, want, timeout = sys.argv[1], int(sys.argv[2]), float(sys.argv[3])
parent = os.path.dirname(os.path.abspath(path))
deadline = time.monotonic() + timeout

def lines():
    try:
        with open(path) as f:
            return sum(1 for l in f if l.strip())
    except FileNotFoundError:
        return 0

if sys.platform == "darwin":
    # The folder reports the file's creation; the file reports appends.
    kq, fds = select.kqueue(), {}
    def watch(p, fflags):
        fd = os.open(p, getattr(os, "O_EVTONLY", 0x8000))
        kq.control([select.kevent(fd, filter=select.KQ_FILTER_VNODE,
                                  flags=select.KQ_EV_ADD | select.KQ_EV_CLEAR, fflags=fflags)], 0, 0)
        fds[p] = fd
    watch(parent, select.KQ_NOTE_WRITE)
    def wait(rem):
        if path not in fds and os.path.exists(path):
            watch(path, select.KQ_NOTE_WRITE | select.KQ_NOTE_EXTEND)
            return True
        return bool(kq.control(None, 1, rem))
else:
    libc = ctypes.CDLL(None, use_errno=True)
    ifd = libc.inotify_init1(0o2004000)  # IN_NONBLOCK | IN_CLOEXEC
    if ifd < 0:
        sys.exit("inotify_init1 failed: " + os.strerror(ctypes.get_errno()))
    # IN_MODIFY | IN_CLOSE_WRITE | IN_MOVED_TO | IN_CREATE
    libc.inotify_add_watch(ifd, parent.encode(), 0x2 | 0x8 | 0x80 | 0x100)
    def wait(rem):
        r, _, _ = select.select([ifd], [], [], rem)
        if r:
            try:
                os.read(ifd, 4096)
            except BlockingIOError:
                pass
        return bool(r)

while lines() < want:
    rem = deadline - time.monotonic()
    if rem <= 0 or not wait(rem):
        sys.exit(1)
PY
}

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"
"$BM" config set chat-name tester >/dev/null || fail "config set chat-name failed"

# 1. Child processes launched by Backmux never inherit BACKMUX_ROLE.
BACKMUX_ROLE=operator "$BM" -dt --name stripped -- /bin/sh -c 'printf "ROLE=[%s]\n" "${BACKMUX_ROLE:-}"; exec cat' >/dev/null ||
  fail "failed to launch stripped child"
expect stripped 'ROLE=[]'
"$BM" end stripped >/dev/null || fail "failed to end stripped"
"$BM" wait stripped --exit --timeout 5000 >/dev/null || fail "stripped did not exit"

# 2. `backmux open` argument validation and no-terminal error.
if "$BM" open --name 2>"$TMP/open_noname.err"; then
  fail "backmux open --name without value succeeded"
fi
grep -q -- '--name requires a value' "$TMP/open_noname.err" ||
  fail "wrong error for missing --name value: $(cat "$TMP/open_noname.err")"

if "$BM" open --name stray -- /bin/sh -c 'sleep 30' 2>"$TMP/open_none.err"; then
  fail "backmux open succeeded with no terminal running"
fi
grep -q 'no terminal is showing panes' "$TMP/open_none.err" ||
  fail "missing clear error when no terminal runs: $(cat "$TMP/open_none.err")"
if "$BM" inspect stray >/dev/null 2>&1; then
  fail "backmux open launched stray process when no terminal was running"
fi

# Start a Backmux terminal showing a shell pane.
# The resolved path: on macOS the program's pwd -P shows /private/var, not /var.
mkdir -p "$TMP/open-cwd"
WORKDIR="$(cd "$TMP/open-cwd" && pwd -P)"
"$BM" -dt --size 120 30 --name term -- "$BM" shell --name myshell /bin/sh </dev/null >/dev/null ||
  fail "failed to start workspace terminal"
expect term '┤ myshell ├'
if "$BM" peek term | grep -q 'Chat'; then
  "$BM" send term -k C-Space c >/dev/null || true
fi

# Short-lived program via `backmux open` completes cleanly without spurious error.
QUICK_ID="$(env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open --name quick -- true 2>"$TMP/quick.err")" ||
  fail "backmux open short-lived program failed: $(cat "$TMP/quick.err")"
[ -n "$QUICK_ID" ] || fail "backmux open short-lived program printed no ID"
if grep -qi 'error\|has ended' "$TMP/quick.err"; then
  fail "spurious error on short-lived program: $(cat "$TMP/quick.err")"
fi

# Open a new command in a visible pane with BACKMUX_PANE and BACKMUX_ID unset.
OPEN_ID="$(env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open --name opened --cwd "$WORKDIR" -- /bin/sh -c 'echo OPEN-OK; [ "$(pwd -P)" = "$1" ] && echo CWD-OK; exec cat' sh "$WORKDIR")" ||
  fail "backmux open failed"
[ -n "$OPEN_ID" ] || fail "backmux open printed no ID"
expect term '┤ opened ├'
expect opened 'OPEN-OK'
expect opened 'CWD-OK'

# `--cwd` is refused when attaching an already-running process record.
if env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open --cwd "$WORKDIR" opened 2>"$TMP/open_cwd_run.err"; then
  fail "backmux open --cwd on running record should fail"
fi
grep -q -- '--cwd cannot be used' "$TMP/open_cwd_run.err" ||
  fail "missing --cwd refusal error: $(cat "$TMP/open_cwd_run.err")"

# End the record (event-driven wait), then reopen it via `backmux open <record>`.
"$BM" end opened >/dev/null || fail "failed to end opened"
"$BM" wait opened --exit --timeout 5000 >/dev/null || fail "opened did not exit"

REOPEN_ID="$(env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open opened)" ||
  fail "backmux open <ended_record> failed"
[ "$REOPEN_ID" = "$OPEN_ID" ] || fail "reopened ID mismatch: got $REOPEN_ID want $OPEN_ID"
expect term '┤ opened ├'
st="$("$BM" inspect --format '{{.State.Status}}' opened)"
[ "$st" = running ] || fail "reopened record is not running: $st"

"$BM" end opened myshell term >/dev/null 2>&1 || true
"$BM" wait term --exit --timeout 5000 >/dev/null 2>&1 || true

# 3. Role-aware `backmux help` (including agent identity header and `help operator`).
op_panes="$(BACKMUX_ROLE=operator BACKMUX_TEST_HELP_READER=agent "$BM" help panes)" ||
  fail "operator help panes failed"
grep -q 'THE MAP: ZONES, WINDOWS AND QUADS' <<<"$op_panes" || fail "operator help panes missing real content"
if grep -q "person's view" <<<"$op_panes"; then
  fail "operator help panes showed worker stub"
fi

op_swap="$(BACKMUX_ROLE=operator BACKMUX_TEST_HELP_READER=agent "$BM" help swap)" ||
  fail "operator help swap failed"
grep -q "Exchange two panes' places" <<<"$op_swap" || fail "operator help swap missing real content"
if grep -q "don't need this command" <<<"$op_swap"; then
  fail "operator help swap showed worker stub"
fi

op_bare="$(BACKMUX_ROLE=operator BACKMUX_NAME=myop BACKMUX_TEST_HELP_READER=agent "$BM" help)" ||
  fail "operator bare help failed"
grep -q 'backmux operator help' <<<"$op_bare" || fail "operator bare help missing header"
grep -q 'Your Agent ID: Myop (myop)' <<<"$op_bare" || fail "operator help missing agent identity header: $op_bare"
grep -q 'backmux open' <<<"$op_bare" || fail "operator bare help missing open"
grep -q 'backmux help panes' <<<"$op_bare" || fail "operator bare help missing panes guide"
grep -q 'backmux help messaging' <<<"$op_bare" || fail "operator bare help missing messaging guide"

op_topic="$(BACKMUX_TEST_HELP_READER=person "$BM" help operator)" ||
  fail "backmux help operator failed"
grep -q 'backmux operator help' <<<"$op_topic" || fail "help operator topic missing header"

worker_panes="$(env -u BACKMUX_ROLE BACKMUX_TEST_HELP_READER=agent "$BM" help panes)" ||
  fail "worker help panes failed"
grep -q "person's view" <<<"$worker_panes" || fail "worker help panes lost worker stub"

worker_swap="$(env -u BACKMUX_ROLE BACKMUX_TEST_HELP_READER=agent "$BM" help swap)" ||
  fail "worker help swap failed"
grep -q "don't need this command" <<<"$worker_swap" || fail "worker help swap lost worker stub"

worker_bare="$(env -u BACKMUX_ROLE BACKMUX_TEST_HELP_READER=agent "$BM" help)" ||
  fail "worker bare help failed"
grep -q 'backmux agent help' <<<"$worker_bare" || fail "worker bare help changed unexpectedly"

# 4. ACP `--role` rejects unknown roles.
if "$BM" acp --serve --role bogus -- true 2>"$TMP/bad_role.err"; then
  fail "acp --serve accepted unknown role"
fi
grep -q "unknown role 'bogus'" "$TMP/bad_role.err" ||
  fail "missing unknown role error: $(cat "$TMP/bad_role.err")"

# 5. `backmux interface` operator broker: env + turn-1 primer + hidden from UI.
PROMPT_LOG="$TMP/prompts.jsonl"
"$BM" detach --name ui-a --size 80 24 -- "$BM" interface >/dev/null || fail "detach ui-a failed"
expect ui-a 'idle · no agent'
"$BM" send ui-a "/agent fake --no-sandbox -- python3 $FAKE --log $PROMPT_LOG" --enter || fail "send /agent failed"
expect ui-a 'idle · controller'

"$BM" send ui-a 'Hello operator' --enter || fail "send turn 1 failed"
expect ui-a 'Fake reply to Hello operator.'

"$BM" send ui-a 'Second turn' --enter || fail "send turn 2 failed"
expect ui-a 'Fake reply to Second turn.'

screen="$("$BM" peek ui-a)"
grep -q '> Hello operator' <<<"$screen" || fail "turn 1 user prompt missing from UI: $screen"
grep -q '> Second turn' <<<"$screen" || fail "turn 2 user prompt missing from UI: $screen"
if grep -q 'Backmux operator context' <<<"$screen"; then
  fail "operator context leaked into UI transcript: $screen"
fi

python3 - "$PROMPT_LOG" <<'PY' || fail "UI prompt log assertions failed"
import json, sys
rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
assert len(rows) == 2, f"expected 2 prompts, got {len(rows)}: {rows}"
assert rows[0]["env_role"] == "operator", f"turn 1 env_role={rows[0]['env_role']!r}"
assert rows[1]["env_role"] == "operator", f"turn 2 env_role={rows[1]['env_role']!r}"
p1 = rows[0]["prompt"]
assert len(p1) == 2, f"expected 2 blocks on turn 1, got {p1}"
primer = p1[0]["text"]
assert primer.startswith("[Backmux operator context]\n"), f"missing primer header: {primer}"
for needle in ("backmux_catalog", "backmux_describe", "backmux_call", "backmux_msg", "backmux_delegate",
               "backmux open [--name N]", "open | panes | swap | layout"):
    assert needle in primer, f"missing {needle!r} in primer: {primer}"
assert p1[1]["text"] == "Hello operator", f"unexpected turn 1 user block: {p1[1]}"
p2 = rows[1]["prompt"]
assert len(p2) == 1, f"expected 1 block on turn 2 (no repeated primer), got {p2}"
assert p2[0]["text"] == "Second turn", f"unexpected turn 2 block: {p2[0]}"
PY

# 6. First prompt arriving via `backmux msg` also receives the operator primer once.
MSG_LOG="$TMP/msg_prompts.jsonl"
MSG_BROKER_ID="$("$BM" acp --serve --no-sandbox --role operator --name msgop -- python3 "$FAKE" --log "$MSG_LOG")" ||
  fail "failed to start msgop operator broker"
"$BM" msg msgop "First via msg" >/dev/null || fail "first backmux msg failed"
wait_file_lines "$MSG_LOG" 1 8
"$BM" msg msgop "Second via msg" >/dev/null || fail "second backmux msg failed"
wait_file_lines "$MSG_LOG" 2 8

python3 - "$MSG_LOG" <<'PY' || fail "msg prompt log assertions failed"
import json, sys
rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
assert len(rows) == 2, f"expected 2 msg prompts, got {len(rows)}: {rows}"
assert rows[0]["env_role"] == "operator"
p1 = rows[0]["prompt"]
assert len(p1) == 2, f"expected primer + msg on first msg prompt, got {p1}"
assert p1[0]["text"].startswith("[Backmux operator context]\n")
assert "(self: msgop," in p1[0]["text"], f"expected current record name msgop in primer: {p1[0]['text']}"
assert "First via msg" in p1[1]["text"]
p2 = rows[1]["prompt"]
assert len(p2) == 1, f"expected no repeated primer on second msg prompt, got {p2}"
assert "Second via msg" in p2[0]["text"]
PY

"$BM" end "$MSG_BROKER_ID" ui-a >/dev/null 2>&1 || true
"$BM" wait "$MSG_BROKER_ID" --exit --timeout 5000 >/dev/null 2>&1 || true

echo "test_operator_context: PASS"
