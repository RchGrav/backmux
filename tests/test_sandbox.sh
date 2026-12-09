#!/usr/bin/env bash
# Sandbox isolation, fail-closed userns refusal, CLI gating, and recipe persistence tests.
set -euo pipefail

BIN="${BACKMUX_TEST_BIN:-./backmux-test}"
if [ ! -x "$BIN" ]; then
    echo "FAIL: test binary not found: $BIN" >&2
    exit 1
fi
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"

TEST_ROOT="$(mktemp -d)"
cleanup() {
    chmod -R u+w "$TEST_ROOT" 2>/dev/null || true
    rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

export HOME="$TEST_ROOT/home"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_STATE_HOME="$HOME/.local/state"
mkdir -p "$HOME/.config/backmux" "$HOME/.local/state/backmux/vault" "$TEST_ROOT/work" "$TEST_ROOT/outside"
mkdir -p "$TEST_ROOT/rw_host" "$TEST_ROOT/ro_host" "$TEST_ROOT/rw_tgt" "$TEST_ROOT/ro_tgt"

printf 'store-secret\n' > "$HOME/.local/state/backmux/sentinel.txt"
printf 'config-secret\n' > "$HOME/.config/backmux/sentinel.txt"
printf 'vault-secret\n' > "$HOME/.local/state/backmux/vault/sentinel.txt"
printf 'ro-data\n' > "$TEST_ROOT/ro_host/file.txt"

PASS=0
FAIL=0
pass() { PASS=$((PASS + 1)); printf '  PASS: %s\n' "$1"; }
fail() { FAIL=$((FAIL + 1)); printf '  FAIL: %s\n' "$1" >&2; }

expect_fail_grep() {
    local desc="$1" pat="$2"
    shift 2
    local out rc=0
    out="$("$@" 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ]; then
        fail "$desc (unexpectedly succeeded)"
    elif printf '%s\n' "$out" | grep -qiE -- "$pat"; then
        pass "$desc"
    else
        fail "$desc (output did not match '$pat': $out)"
    fi
}

echo "=== test_sandbox.sh ==="

# 1. Without --sandbox, isolation flags are refused with --sandbox hint.
expect_fail_grep "run -v without --sandbox refused with hint" \
    "does not mount or remap volumes.*--sandbox" \
    "$BIN" run -v "$TEST_ROOT/rw_host:/mnt/rw" true
expect_fail_grep "run --read-only without --sandbox refused with hint" \
    "--sandbox" \
    "$BIN" run --read-only true
expect_fail_grep "run --tmpfs without --sandbox refused with hint" \
    "--sandbox" \
    "$BIN" run --tmpfs /var/tmp true
expect_fail_grep "run --network without --sandbox refused with hint" \
    "--sandbox" \
    "$BIN" run --network none true
expect_fail_grep "run -p without --sandbox refused with hint" \
    "does not publish or forward ports.*--sandbox" \
    "$BIN" run -p 8080:80 true
expect_fail_grep "native -v without --sandbox refused with hint" \
    "does not mount or remap volumes.*--sandbox" \
    "$BIN" -v "$TEST_ROOT/rw_host:/mnt/rw" -d true
expect_fail_grep "native --read-only without --sandbox refused with hint" \
    "--sandbox" \
    "$BIN" --read-only -d true

# 2. --privileged is ALWAYS refused, even with --sandbox.
expect_fail_grep "--privileged refused without --sandbox" \
    "--privileged is not supported" \
    "$BIN" run --privileged true
expect_fail_grep "--privileged refused even with --sandbox" \
    "--privileged is not supported" \
    "$BIN" run --sandbox --privileged true
expect_fail_grep "native --privileged refused with --sandbox" \
    "--privileged is not supported" \
    "$BIN" --sandbox --privileged -d true

# 3. Spec validation rejects invalid mounts, tmpfs, and proxy-only networks.
expect_fail_grep "reject relative -v target" \
    "absolute path" \
    "$BIN" run --sandbox -v "$TEST_ROOT/rw_host:rel/path" true
expect_fail_grep "reject .. in -v target" \
    "\.\." \
    "$BIN" run --sandbox -v "$TEST_ROOT/rw_host:/tmp/../etc" true
expect_fail_grep "reject invalid -v mode" \
    "invalid volume mount mode" \
    "$BIN" run --sandbox -v "$TEST_ROOT/rw_host:/mnt/x:bad" true
expect_fail_grep "reject relative --tmpfs" \
    "absolute path" \
    "$BIN" run --sandbox --tmpfs relpath true
expect_fail_grep "reject --network default until proxy lands" \
    "network proxy" \
    "$BIN" run --sandbox --network default true

count_records() {
    find "$HOME/.local/state/backmux" -maxdepth 1 -name '*.json' 2>/dev/null | wc -l | tr -d ' '
}

# 4. Fail-closed userns refusal (BACKMUX_TEST_NO_USERNS=1) leaves no record behind.
if [ "$(uname -s)" = "Linux" ]; then
    BEFORE_COUNT="$(count_records)"
    out=""
    rc=0
    out="$(BACKMUX_TEST_NO_USERNS=1 "$BIN" run --sandbox --network none true 2>&1)" || rc=$?
    AFTER_COUNT="$(count_records)"
    if [ "$rc" -ne 0 ] && printf '%s\n' "$out" | grep -q "kernel.apparmor_restrict_unprivileged_userns=1" && \
       printf '%s\n' "$out" | grep -qi "AppArmor" && [ "$BEFORE_COUNT" = "$AFTER_COUNT" ]; then
        pass "BACKMUX_TEST_NO_USERNS=1 fails closed with AppArmor message and leaves no record"
    else
        fail "BACKMUX_TEST_NO_USERNS=1 (rc=$rc before=$BEFORE_COUNT after=$AFTER_COUNT out=$out)"
    fi

    # Also verify fail-closed on brokered PTY path (detach --sandbox).
    out=""
    rc=0
    out="$(BACKMUX_TEST_NO_USERNS=1 "$BIN" detach --sandbox --network none true 2>&1)" || rc=$?
    AFTER_PTY="$(count_records)"
    if [ "$rc" -ne 0 ] && printf '%s\n' "$out" | grep -q "kernel.apparmor_restrict_unprivileged_userns=1" && \
       [ "$BEFORE_COUNT" = "$AFTER_PTY" ]; then
        pass "BACKMUX_TEST_NO_USERNS=1 fails closed on brokered PTY path with no record"
    else
        fail "BACKMUX_TEST_NO_USERNS=1 PTY path (rc=$rc before=$BEFORE_COUNT after=$AFTER_PTY out=$out)"
    fi
fi

# 5. Live Linux namespace + Landlock + seccomp isolation tests.
if [ "$(uname -s)" = "Linux" ] && unshare -Umr true 2>/dev/null; then
    cd "$TEST_ROOT/work"

    # 5a. --sandbox --network none: hides store/config/vault, blocks network, strips BACKMUX_*, allows cwd & /tmp.
    HOST_TMP_SENTINEL="/tmp/backmux_sb_host_sentinel_$$"
    printf 'host-tmp\n' > "$HOST_TMP_SENTINEL"
    trap 'rm -f "$HOST_TMP_SENTINEL"; cleanup' EXIT

    out=""
    rc=0
    out="$(BACKMUX_EXTRA_LEAK=should_vanish "$BIN" run --sandbox --network none -- /bin/sh -c '
        set -e
        ! cat "$HOME/.local/state/backmux/sentinel.txt" 2>/dev/null
        ! cat "$HOME/.config/backmux/sentinel.txt" 2>/dev/null
        ! cat "$HOME/.local/state/backmux/vault/sentinel.txt" 2>/dev/null
        ! test -e "'"$HOST_TMP_SENTINEL"'"
        test -z "${BACKMUX_ID:-}"
        test -z "${BACKMUX_NAME:-}"
        test -z "${BACKMUX_EXTRA_LEAK:-}"
        echo ok-cwd > ./cwd_write.txt
        echo ok-tmp > /tmp/private_write.txt
        if command -v python3 >/dev/null 2>&1; then
            python3 -c "
import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.settimeout(0.5)
try:
    s.connect((\"1.1.1.1\", 80))
    sys.exit(1)
except OSError:
    sys.exit(0)
"
        fi
        echo SANDBOX_NET_NONE_OK
    ' 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SANDBOX_NET_NONE_OK" && \
       [ -f "$TEST_ROOT/work/cwd_write.txt" ]; then
        pass "--sandbox --network none hides store/config/vault, strips BACKMUX_*, blocks net, allows cwd & /tmp"
    else
        fail "--sandbox --network none (rc=$rc out=$out)"
    fi

    # 5b. --sandbox --read-only with writable -v and read-only -v:ro.
    out=""
    rc=0
    out="$("$BIN" run --sandbox --read-only --network none \
        -v "$TEST_ROOT/rw_host:$TEST_ROOT/rw_tgt" \
        -v "$TEST_ROOT/ro_host:$TEST_ROOT/ro_tgt:ro" -- /bin/sh -c '
        set -e
        echo rw-ok > "'"$TEST_ROOT/rw_tgt/written.txt"'"
        echo cwd-ro-ok > ./cwd_ro_write.txt
        test "$(cat "'"$TEST_ROOT/ro_tgt/file.txt"'")" = "ro-data"
        ! sh -c "echo nope > '"$TEST_ROOT/ro_tgt/blocked.txt"'" 2>/dev/null
        ! sh -c "echo nope > '"$TEST_ROOT/outside/blocked.txt"'" 2>/dev/null
        echo SANDBOX_RO_OK
    ' 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SANDBOX_RO_OK" && \
       [ -f "$TEST_ROOT/rw_host/written.txt" ] && [ ! -e "$TEST_ROOT/ro_host/blocked.txt" ] && \
       [ ! -e "$TEST_ROOT/outside/blocked.txt" ]; then
        pass "--sandbox --read-only enforces read-only outside cwd/-v and honors :ro bind mounts"
    else
        fail "--sandbox --read-only (rc=$rc out=$out)"
    fi

    # 5c. --sandbox --tmpfs /var/tmp.
    out=""
    rc=0
    out="$("$BIN" run --sandbox --read-only --network none --tmpfs /var/tmp -- /bin/sh -c '
        set -e
        echo tmpfs-ok > /var/tmp/sb_probe.txt
        test "$(cat /var/tmp/sb_probe.txt)" = "tmpfs-ok"
        echo SANDBOX_TMPFS_OK
    ' 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SANDBOX_TMPFS_OK" && \
       [ ! -e /var/tmp/sb_probe.txt ]; then
        pass "--sandbox --tmpfs /var/tmp mounts a private writable tmpfs"
    else
        fail "--sandbox --tmpfs /var/tmp (rc=$rc out=$out)"
    fi

    # 5d. Recipe persistence: create -> start -> recall preserves sandbox settings.
    cid="$("$BIN" create --name sb_persist --sandbox --read-only --network none -- /bin/sh -c '
        ! cat "$HOME/.local/state/backmux/sentinel.txt" 2>/dev/null &&
        ! sh -c "echo x > '"$TEST_ROOT/outside/persist_blocked.txt"'" 2>/dev/null &&
        echo PERSIST_SANDBOX_OK
    ')"
    rec_file="$HOME/.local/state/backmux/$cid.json"
    if grep -q '"sandbox": true' "$rec_file" && grep -q '"sandbox_read_only": true' "$rec_file" && \
       grep -q '"sandbox_network": "none"' "$rec_file"; then
        pass "create persists sandbox settings in record JSON"
    else
        fail "create did not persist sandbox settings in $rec_file"
    fi

    start_out="$("$BIN" start -a sb_persist 2>&1)"
    if printf '%s\n' "$start_out" | grep -q "PERSIST_SANDBOX_OK" && \
       [ ! -e "$TEST_ROOT/outside/persist_blocked.txt" ]; then
        pass "start executes created record with persisted sandbox settings"
    else
        fail "start persisted sandbox (out=$start_out)"
    fi

    recall_out="$("$BIN" recall sb_persist 2>&1)"
    if printf '%s\n' "$recall_out" | grep -q "PERSIST_SANDBOX_OK" && \
       [ ! -e "$TEST_ROOT/outside/persist_blocked.txt" ]; then
        pass "recall preserves sandbox settings on relaunch"
    else
        fail "recall persisted sandbox (out=$recall_out)"
    fi
else
    echo "  SKIP: live namespace isolation tests (unprivileged user namespaces unavailable in this environment)"
fi

echo "=== test_sandbox.sh: $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]
