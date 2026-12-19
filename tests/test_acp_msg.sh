#!/usr/bin/env bash
# E2E tests for `backmux msg` -> durable ACP broker delivery, persistent queue
# across broker restarts, slow startup, purge protection + orphan sweep, NUL
# stdin, secret masking, 20/min rate limit, 64 queue cap, and MCP `backmux_msg`.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_acp_msg: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
if [ ! -x "$BM" ]; then
  echo "test_acp_msg: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
AGENT="$ROOT/tests/fake_acp_msg_agent.py"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-acp-msg.XXXXXX")"
export HOME="$TEST_ROOT"
export XDG_STATE_HOME="$TEST_ROOT/.local/state"
export XDG_CONFIG_HOME="$TEST_ROOT/.config"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_LINK_SENDER
STORE="$TEST_ROOT/.local/state/backmux"

cleanup() {
  local id
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
  done
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  echo "test_acp_msg: FAIL: $*" >&2
  exit 1
}

wait_sock() {
  local id="$1"
  python3 "$AGENT" --wait-sock "$STORE/console/$id.acp.sock" 15 \
    || fail "broker socket $id.acp.sock never appeared"
}

wait_broker_ready() {
  local id="$1" log="$2" count="$3"
  python3 "$AGENT" --wait-ready "$STORE/console/$id.acp.sock" "$log" "$count" 15 \
    || fail "broker $id never finished session setup"
}

wait_broker_down() {
  local id="$1"
  python3 "$AGENT" --wait-exit "$STORE/$id.json" 15 \
    || fail "broker $id did not exit in time"
}

wait_log_lines() {
  local log="$1" want="$2" timeout="${3:-15}"
  python3 "$AGENT" --wait-prompts "$log" "$want" "$timeout" \
    || fail "$log never reached $want session/prompt lines"
}

is_hex6() {
  [[ "$1" =~ ^[0-9a-f]{6}$ ]]
}

TEST_ROOT="$TEST_ROOT" BACKMUX_ACTOR_HOME="$HOME" python3 -B "$ROOT/tests/acp_mcp_observation.py" "$BM"

# A completed prompt must survive a history write failure without being sent again.
RLOG="$TEST_ROOT/recovery.jsonl"
RGATE="$TEST_ROOT/recovery.done"
RID="$(FAKE_ACP_LOG="$RLOG" FAKE_ACP_EXIT_GATE="$RGATE" "$BM" acp --serve --name recovery -- python3 "$AGENT")"
wait_broker_ready "$RID" "$RLOG" 1
mkdir "$STORE/$RID.msgs"
RMID="$("$BM" msg recovery "EXIT_AFTER_TURN save this result")"
wait_log_lines "$RLOG" 1
touch "$RGATE"
wait_broker_down "$RID"
rmdir "$STORE/$RID.msgs"
"$BM" msg recovery --received "$RMID" | grep -q 'status: acknowledged' ||
  fail "the broker discarded the outcome after a history write error"
FAKE_ACP_LOG="$RLOG" FAKE_ACP_EXIT_GATE="$RGATE" "$BM" recall recovery >/dev/null
wait_broker_ready "$RID" "$RLOG" 2
"$BM" msg recovery "next message" >/dev/null
wait_log_lines "$RLOG" 2
python3 "$AGENT" --wait-gone "$STORE/$RID.acp.queue" 10 || fail "receipt still queued after recovery"
python3 - "$RLOG" "$STORE/$RID.msgs" "$RMID" <<'PY' || fail "receipt or prompt duplicated"
import json, sys
wire = [json.loads(line) for line in open(sys.argv[1])]
messages = [m["params"]["prompt"][0]["text"] for m in wire if m.get("method") == "session/prompt"]
assert len(messages) == 2 and messages[-1].endswith("] next message"), messages
assert sum(line.startswith(sys.argv[3]+" ") for line in open(sys.argv[2])) == 1
PY
"$BM" end recovery >/dev/null
wait_broker_down "$RID"
"$BM" rm recovery >/dev/null

# ---- 1. Idle ACP broker + --no-enter refusal + --stdin NUL + --received ----
LOG1="$TEST_ROOT/agent1.jsonl"
GATE1="$TEST_ROOT/gate1"
EXIT1="$TEST_ROOT/exit1"
ID1="$(FAKE_ACP_PROTO=1 FAKE_ACP_LOG="$LOG1" FAKE_ACP_GATE="$GATE1" FAKE_ACP_EXIT_GATE="$EXIT1" \
  "$BM" acp --serve --name alpha -- python3 "$AGENT")"
[ -n "$ID1" ] || fail "acp --serve printed no ID"
wait_broker_ready "$ID1" "$LOG1" 1
grep -q '"acp_broker": true' "$STORE/$ID1.json" || fail "acp_broker flag missing from record"

rc=0
"$BM" msg alpha --no-enter "nope" >"$TEST_ROOT/ne.out" 2>"$TEST_ROOT/ne.err" || rc=$?
[ "$rc" -eq 1 ] || fail "--no-enter exited $rc (expected 1): $(cat "$TEST_ROOT/ne.err")"
[ ! -s "$TEST_ROOT/ne.out" ] || fail "--no-enter printed stdout"
grep -q -- '--no-enter' "$TEST_ROOT/ne.err" || fail "--no-enter error unclear"

MID1="$("$BM" msg alpha "hello idle" 2>"$TEST_ROOT/idle.err")"
is_hex6 "$MID1" || fail "idle msg ID not 6-hex: '$MID1'"
wait_log_lines "$LOG1" 1
python3 - "$LOG1" "$MID1" <<'PY' || fail "idle prompt verification failed"
import json, sys
prompts = [m for m in (json.loads(l) for l in open(sys.argv[1])) if m.get("method") == "session/prompt"]
msg = prompts[0]
mid = sys.argv[2]
assert msg["method"] == "session/prompt", msg
text = msg["params"]["prompt"][0]["text"]
assert "reply: backmux msg " in text and "--as" not in text, text
assert text.endswith("] hello idle"), text
meta = msg["params"]["_meta"]["backmux"]["msg"]
assert meta["id"] == mid and meta["reply"] is True, meta
assert meta["route"] == "direct" and f"; {mid} direct;" in text, (meta, text)
PY
"$BM" msg alpha --received | grep -q "^$MID1 " || fail "msg --received missing $MID1"
"$BM" msg alpha --received "$MID1" | grep -q "hello idle" || fail "msg --received ID missing text"

# --stdin with embedded NUL byte must not truncate at NUL.
MID_NUL="$(printf 'before\0after' | "$BM" msg alpha --stdin 2>/dev/null)"
is_hex6 "$MID_NUL" || fail "NUL stdin msg ID bad: '$MID_NUL'"
wait_log_lines "$LOG1" 2
python3 - "$LOG1" <<'PY' || fail "embedded NUL stdin truncated"
import json, sys
lines = [m for m in (json.loads(l) for l in open(sys.argv[1])) if m.get("method") == "session/prompt"]
text = lines[1]["params"]["prompt"][0]["text"]
assert text.endswith("] before\x00after"), repr(text)
PY

# ---- 2. Busy v1 broker -> queued, --received shows queued, drains in order -
MID_H="$("$BM" msg alpha "HOLD turn" 2>/dev/null)"
is_hex6 "$MID_H" || fail "HOLD msg ID not 6-hex: '$MID_H'"
wait_log_lines "$LOG1" 3

MID_Q1="$("$BM" msg alpha "queued one" 2>"$TEST_ROOT/q1.err")"
is_hex6 "$MID_Q1" || fail "q1 ID not 6-hex: '$MID_Q1'"
grep -q 'queued for alpha (position 1)' "$TEST_ROOT/q1.err" || fail "q1 stderr: $(cat "$TEST_ROOT/q1.err")"

MID_Q2="$("$BM" msg alpha "queued two" 2>"$TEST_ROOT/q2.err")"
is_hex6 "$MID_Q2" || fail "q2 ID not 6-hex: '$MID_Q2'"
grep -q 'queued for alpha (position 2)' "$TEST_ROOT/q2.err" || fail "q2 stderr: $(cat "$TEST_ROOT/q2.err")"

"$BM" msg alpha --received | grep -q "^$MID_Q1 .*\[queued\] queued one" ||
  fail "msg --received missing queued marker"
"$BM" msg alpha --received "$MID_Q2" | grep -q "status: queued" ||
  fail "msg --received <id> missing status: queued"

touch "$GATE1"
wait_log_lines "$LOG1" 5
python3 - "$LOG1" <<'PY' || fail "queued drain order failed"
import json, sys
lines = [m for m in (json.loads(l) for l in open(sys.argv[1])) if m.get("method") == "session/prompt"]
texts = [m["params"]["prompt"][0]["text"] for m in lines]
assert " queued;" in texts[3] and texts[3].endswith("] queued one"), texts
assert texts[4].endswith("] queued two"), texts
PY
python3 "$AGENT" --wait-gone "$STORE/$ID1.acp.queue" 10 \
  || fail "queue file should be removed when drained"

# ---- 3. Agent exits right after turn with queued msg -> restart delivers ---
"$BM" msg alpha "EXIT_AFTER_TURN now" >/dev/null 2>&1
wait_log_lines "$LOG1" 6
MID_R1="$("$BM" msg alpha "survive-exit-1" 2>"$TEST_ROOT/r1.err")"
MID_R2="$("$BM" msg alpha "survive-exit-2" 2>"$TEST_ROOT/r2.err")"
is_hex6 "$MID_R1" && is_hex6 "$MID_R2" || fail "restart queue IDs bad"
grep -q 'position 1' "$TEST_ROOT/r1.err" || fail "r1 not queued"
grep -q 'position 2' "$TEST_ROOT/r2.err" || fail "r2 not queued"

touch "$EXIT1"
wait_broker_down "$ID1"

# ---- 4. Broker down + secret masking in --received + purge protection ------
printf 'super-secret-value-xyz' | "$BM" vault create TEST_SECRET >/dev/null || fail "vault create failed"
MID_D1="$("$BM" msg alpha "while-down secret=super-secret-value-xyz" 2>"$TEST_ROOT/d1.err")"
is_hex6 "$MID_D1" || fail "offline ID not 6-hex: '$MID_D1'"
grep -q "queued for alpha (position 3; alpha's broker is not running)" "$TEST_ROOT/d1.err" ||
  fail "offline stderr mismatch: $(cat "$TEST_ROOT/d1.err")"

# Queued text in `msg --received` must mask vault secrets.
RECV_LIST="$("$BM" msg alpha --received)"
RECV_ONE="$("$BM" msg alpha --received "$MID_D1")"
echo "$RECV_LIST" | grep -q '\[secret:TEST_SECRET\]' || fail "list --received did not mask secret: $RECV_LIST"
echo "$RECV_ONE" | grep -q '\[secret:TEST_SECRET\]' || fail "id --received did not mask secret: $RECV_ONE"
if echo "$RECV_LIST$RECV_ONE" | grep -q 'super-secret-value-xyz'; then
  fail "plaintext secret leaked in msg --received"
fi

# `backmux purge` must skip alpha (and say so!), sweep orphaned queue files, and
# clean stale `.acp-queue.tmp.*` crash temp files.
ORPHAN_ID="deadbeef1234"
printf '{"id":"abc123"}\n' >"$STORE/$ORPHAN_ID.acp.queue"
: >"$STORE/$ORPHAN_ID.acp.queue.lock"
: >"$STORE/.acp-queue.tmp.99999.0123456789abcdef"
touch -d "2 minutes ago" "$STORE/.acp-queue.tmp.99999.0123456789abcdef"
PURGE_OUT="$("$BM" purge 2>&1)" || fail "backmux purge failed: $PURGE_OUT"
echo "$PURGE_OUT" | grep -q 'Kept 1 ended ACP broker with queued messages' ||
  fail "purge did not explain why queued ACP broker was kept: $PURGE_OUT"
[ -f "$STORE/$ID1.json" ] && [ -f "$STORE/$ID1.acp.queue" ] ||
  fail "backmux purge removed broker record or queue with pending messages"
[ ! -f "$STORE/$ORPHAN_ID.acp.queue" ] && [ ! -f "$STORE/$ORPHAN_ID.acp.queue.lock" ] ||
  fail "backmux purge did not sweep orphaned .acp.queue files"
[ ! -f "$STORE/.acp-queue.tmp.99999.0123456789abcdef" ] ||
  fail "backmux purge did not sweep stale .acp-queue.tmp.* file"

# Restart broker via recall: all 3 queued messages deliver in order!
rm -f "$EXIT1"
FAKE_ACP_PROTO=1 FAKE_ACP_LOG="$LOG1" FAKE_ACP_GATE="$GATE1" FAKE_ACP_EXIT_GATE="$EXIT1" \
  "$BM" recall alpha >/dev/null || fail "recall alpha failed"
wait_broker_ready "$ID1" "$LOG1" 2
wait_log_lines "$LOG1" 9
python3 - "$LOG1" <<'PY' || fail "restart delivery order failed"
import json, sys
lines = [m for m in (json.loads(l) for l in open(sys.argv[1])) if m.get("method") == "session/prompt"]
texts = [m["params"]["prompt"][0]["text"] for m in lines]
assert texts[6].endswith("] survive-exit-1"), texts[6:]
assert texts[7].endswith("] survive-exit-2"), texts[6:]
assert texts[8].endswith("] while-down secret=super-secret-value-xyz"), texts[6:]
PY

# Delivered text must have the same protection as the queued text.
for received in "$("$BM" msg alpha --received)" "$("$BM" msg alpha --received "$MID_D1")"; do
  [[ "$received" == *'[secret:TEST_SECRET]'* ]] || fail "Missing mask after delivery"
  [[ "$received" != *'super-secret-value-xyz'* ]] || fail "Delivered message included a vault value"
done

# ---- 5. MCP backmux_msg running as real child of alpha (no --as bypass) ----
LOG2="$TEST_ROOT/agent2.jsonl"
GATE2="$TEST_ROOT/gate2"
ID2="$(FAKE_ACP_PROTO=1 FAKE_ACP_LOG="$LOG2" FAKE_ACP_GATE="$GATE2" "$BM" acp --serve --name beta -- python3 "$AGENT")"
wait_broker_ready "$ID2" "$LOG2" 1
MCP_FILE="$TEST_ROOT/mcp.out"
"$BM" msg alpha "RUN_MCP_TEST beta $MCP_FILE" >/dev/null 2>&1
wait_log_lines "$LOG2" 1
python3 "$AGENT" --wait-nonempty "$MCP_FILE" 15 \
  || fail "MCP_FILE never written"
python3 - "$MCP_FILE" "$LOG2" <<'PY' || fail "MCP backmux_msg verification failed"
import json, sys
resps = [json.loads(l) for l in open(sys.argv[1]).read().strip().splitlines()]
assert len(resps) == 4, resps
r2 = resps[1]["result"]
assert r2["isError"] is False, r2
p2 = json.loads(r2["content"][0]["text"])
assert p2["status"] == "sent" and len(p2["id"]) == 6, p2
r3 = resps[2]["result"]
assert r3["isError"] is False, r3
p3 = json.loads(r3["content"][0]["text"])
assert p3["status"] == "queued" and p3["position"] == 1 and len(p3["id"]) == 6, p3
assert "error" in resps[3], resps[3]
prompts = [m for m in (json.loads(l) for l in open(sys.argv[2])) if m.get("method") == "session/prompt"]
prompt = prompts[0]
text = prompt["params"]["prompt"][0]["text"]
assert f'[msg from alpha to beta; {p2["id"]} direct; reply: backmux msg alpha "..."] HOLD from mcp tool' == text, text
PY
touch "$GATE2"
wait_log_lines "$LOG2" 2

# ---- 6. Offline rate limit + queue full (64) refuses 65th + rm cleanup -----
"$BM" end beta >/dev/null || fail "end beta failed"
wait_broker_down "$ID2"
# Pre-fill 63 older (>60s) queued entries so #64 succeeds and #65 hits the 64 cap.
python3 - "$STORE/$ID2.acp.queue" <<'PY'
import json, sys
with open(sys.argv[1], "w", encoding="utf-8") as f:
    for i in range(1, 64):
        f.write(json.dumps({
            "id": f"aa{i:04x}",
            "idempotencyKey": f"{i:032x}",
            "state": "pending",
            "ts_ms": 1000,
            "text": f"fill-{i}",
            "operator": True,
            "reply": True,
        }) + "\n")
PY
"$BM" msg beta "fill-64" >"$TEST_ROOT/f64.out" 2>"$TEST_ROOT/f64.err" || fail "64th offline msg failed: $(cat "$TEST_ROOT/f64.err")"
grep -q 'position 64' "$TEST_ROOT/f64.err" || fail "64th stderr mismatch: $(cat "$TEST_ROOT/f64.err")"
rc=0
"$BM" msg beta "overflow-65" >"$TEST_ROOT/ovf.out" 2>"$TEST_ROOT/ovf.err" || rc=$?
[ "$rc" -ne 0 ] || fail "65th message succeeded unexpectedly"
[ ! -s "$TEST_ROOT/ovf.out" ] || fail "65th message wrote stdout"
grep -q 'message queue full (64 messages)' "$TEST_ROOT/ovf.err" || fail "65th error mismatch: $(cat "$TEST_ROOT/ovf.err")"

[ -f "$STORE/$ID2.acp.queue" ] || fail "expected queue file before rm"
"$BM" rm beta >/dev/null || fail "rm beta failed"
[ ! -f "$STORE/$ID2.acp.queue" ] && [ ! -f "$STORE/$ID2.acp.queue.lock" ] ||
  fail "rm beta left .acp.queue artifacts behind"

# Offline 20/min rate limit: 20 rapid offline sends succeed, 21st is refused.
ID_OFF="$(FAKE_ACP_PROTO=1 "$BM" acp --serve --name delta -- python3 "$AGENT")"
wait_sock "$ID_OFF"
"$BM" end delta >/dev/null || fail "end delta failed"
wait_broker_down "$ID_OFF"
for i in $(seq 1 20); do
  "$BM" msg delta "off-rate-$i" >/dev/null 2>&1 || fail "offline rate msg $i failed"
done
rc=0
"$BM" msg delta "off-rate-21" >"$TEST_ROOT/offr.out" 2>"$TEST_ROOT/offr.err" || rc=$?
[ "$rc" -ne 0 ] || fail "21st offline message succeeded unexpectedly"
[ ! -s "$TEST_ROOT/offr.out" ] || fail "21st offline message wrote stdout"
grep -q 'rate limit: 20 messages a minute to one process' "$TEST_ROOT/offr.err" ||
  fail "offline rate-limit error mismatch: $(cat "$TEST_ROOT/offr.err")"
"$BM" rm delta >/dev/null || fail "rm delta failed"

# ---- 7. Slow-initializing agent (14s): msg queues immediately, drains later -
LOG3="$TEST_ROOT/agent3.jsonl"
ID3="$(FAKE_ACP_PROTO=2 FAKE_ACP_LOG="$LOG3" FAKE_ACP_INIT_DELAY=14 \
  "$BM" acp --serve --name gamma -- python3 "$AGENT")"
wait_sock "$ID3"
T0="$(date +%s)"
MID_SLOW="$("$BM" msg gamma "during-slow-init" 2>"$TEST_ROOT/slow.err")"
T1="$(date +%s)"
ELAPSED=$((T1 - T0))
is_hex6 "$MID_SLOW" || fail "slow-init msg ID bad: '$MID_SLOW'"
[ "$ELAPSED" -lt 4 ] || fail "slow-init msg took ${ELAPSED}s (expected immediate queued reply)"
grep -q 'queued for gamma (position 1)' "$TEST_ROOT/slow.err" ||
  fail "slow-init stderr mismatch: $(cat "$TEST_ROOT/slow.err")"

# Wait up to 25s for initialize (14s) to finish and queued message to drain.
wait_log_lines "$LOG3" 1 25
python3 - "$LOG3" "$MID_SLOW" <<'PY' || fail "slow-init drain + v2 idempotencyKey failed"
import json, re, sys
prompts = [m for m in (json.loads(l) for l in open(sys.argv[1])) if m.get("method") == "session/prompt"]
msg = prompts[0]
mid = sys.argv[2]
assert msg["params"]["prompt"][0]["text"].endswith("] during-slow-init"), msg
key = msg["params"].get("idempotencyKey", "")
assert re.fullmatch(r"[0-9a-f]{32}", key) and key != mid, key
PY

# ---- 8. 20/min per-receiver rate limit on ACP broker -----------------------
# gamma already accepted 1 message during slow-init; 19 more succeed, 21st fails.
for i in $(seq 2 20); do
  "$BM" msg gamma "rate-$i" >/dev/null 2>&1 || fail "rate msg $i failed unexpectedly"
done
rc=0
"$BM" msg gamma "rate-21" >"$TEST_ROOT/rate.out" 2>"$TEST_ROOT/rate.err" || rc=$?
[ "$rc" -ne 0 ] || fail "21st rapid message succeeded unexpectedly"
[ ! -s "$TEST_ROOT/rate.out" ] || fail "21st message wrote stdout"
grep -q 'rate limit: 20 messages a minute to one process' "$TEST_ROOT/rate.err" ||
  fail "rate-limit error mismatch: $(cat "$TEST_ROOT/rate.err")"

# A person can select a service broker in chat and receive its MCP reply.
CHAT_LOG="$TEST_ROOT/chat.jsonl"
CHAT_ID="$(FAKE_ACP_LOG="$CHAT_LOG" "$BM" acp --serve --name chatagent -- python3 "$AGENT")"
wait_broker_ready "$CHAT_ID" "$CHAT_LOG" 1
"$BM" config set wizard skipped
"$BM" config set chat-name chatuser
"$BM" detach --name chathost --size 120 30 -- "$BM" shell /bin/sh >/dev/null
chat_expect() {
  "$BM" wait chathost --regex "$1" --timeout 8000 >/dev/null ||
    { "$BM" screenshot chathost >&2; fail "chat did not show $1"; }
}
chat_expect 'Records'
"$BM" send chathost -k C-Space -k c
chat_expect 'chatagent +Agent'
"$BM" send chathost chatagent --enter
chat_expect 'chat -> chatagent'
"$BM" send chathost "RUN_MCP_TEST :user $TEST_ROOT/chat-mcp.out" --enter
chat_expect 'HOLD from mcp tool'
chat_expect 'queued from mcp'
python3 "$AGENT" --wait-nonempty "$TEST_ROOT/chat-mcp.out" 15 || fail "Missing chat receipt"
python3 - "$TEST_ROOT/chat-mcp.out" <<'PY' || fail "Incorrect chat inbox receipt"
import json, sys
replies = [json.loads(line) for line in open(sys.argv[1])]
for reply in replies[1:3]:
    receipt = json.loads(reply["result"]["content"][0]["text"])
    assert receipt == {"status": "inbox"}, receipt
PY
grep -q 'reply: backmux msg chatuser' "$CHAT_LOG" || fail "missing chat reply address"
# Esc belongs to chat even when the Record Manager opens immediately.
"$BM" send chathost -k Escape -k C-Space r
chat_expect 'Record Manager'
"$BM" send chathost /chatagent --enter
chat_expect 'Attach agent'
"$BM" send chathost -k Enter
chat_expect 'idle · controller'
"$BM" send chathost preserve-first-key --enter
chat_expect 'ack: preserve-first-key'
"$BM" send chathost /exit --enter
"$BM" msg chatagent still-running >/dev/null
"$BM" end chathost >/dev/null 2>&1 || true
echo "test_acp_msg: PASS"
