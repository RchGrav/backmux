#!/usr/bin/env bash
# Sandbox option checks: isolation flags refused without --sandbox, --privileged
# and invalid specs refused, and root and missing-userns refusals leaving no record.
set -euo pipefail

BIN="${BACKMUX_TEST_BIN:-./backmux-test}"
if [ ! -x "$BIN" ]; then
    echo "FAIL: test binary not found: $BIN" >&2
    exit 1
fi
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"
# --sandbox refuses root; test_sandbox.sh checks that refusal with
# BACKMUX_TEST_FAKE_ROOT, so the suite run as root skips the sandbox itself.
if [ "$(id -u)" -eq 0 ]; then
    echo "=== test_sandbox.sh: SKIP (--sandbox refuses to run as root) ==="
    exit 0
fi

. "$(dirname "$0")/sandbox_fixture.sh"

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

# 2. --privileged is ALWAYS refused, even with --sandbox; --host + --sandbox refused.
expect_fail_grep "--privileged refused without --sandbox" \
    "--privileged is not supported" \
    "$BIN" run --privileged true
expect_fail_grep "--privileged refused even with --sandbox" \
    "--privileged is not supported" \
    "$BIN" run --sandbox --privileged true
expect_fail_grep "native --privileged refused with --sandbox" \
    "--privileged is not supported" \
    "$BIN" --sandbox --privileged -d true
expect_fail_grep "--host combined with --sandbox refused" \
    "cannot be combined with --host" \
    "$BIN" --sandbox --host myremote -d true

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
expect_fail_grep "reject unknown --network name" \
    "no network named" \
    "$BIN" run --sandbox --network nonexistent_net true
expect_fail_grep "reject invalid -p port mapping" \
    "invalid port mapping" \
    "$BIN" run --sandbox -p badport true
expect_fail_grep "reject -p with --network host" \
    "cannot be combined with --network host" \
    "$BIN" run --sandbox --network host -p 8080:80 true

# 4. Root refusal & fail-closed userns refusal leave no record behind.
BEFORE_COUNT="$(count_records)"
out=""
rc=0
out="$(BACKMUX_TEST_FAKE_ROOT=1 "$BIN" run --sandbox --network none true 2>&1)" || rc=$?
AFTER_ROOT="$(count_records)"
if [ "$rc" -ne 0 ] && printf '%s\n' "$out" | grep -qi "cannot be used as root" && [ "$BEFORE_COUNT" = "$AFTER_ROOT" ]; then
    pass "--sandbox refused as root and leaves no record"
else
    fail "--sandbox root refusal (rc=$rc before=$BEFORE_COUNT after=$AFTER_ROOT out=$out)"
fi

if [ "$(uname -s)" = "Linux" ]; then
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

echo "=== test_sandbox.sh: $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]
