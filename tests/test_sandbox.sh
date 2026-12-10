#!/usr/bin/env bash
# Sandbox isolation, escape regressions, fail-closed checks, and recipe persistence tests.
set -euo pipefail

BIN="${BACKMUX_TEST_BIN:-./backmux-test}"
if [ ! -x "$BIN" ]; then
    echo "FAIL: test binary not found: $BIN" >&2
    exit 1
fi
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"

TEST_ROOT="$(mktemp -d)"
HOST_TMP_SENTINEL=""
HOST_SHM_SENTINEL=""
cleanup() {
    [ -n "$HOST_TMP_SENTINEL" ] && rm -f "$HOST_TMP_SENTINEL" || true
    [ -n "$HOST_SHM_SENTINEL" ] && rm -f "$HOST_SHM_SENTINEL" || true
    chmod -R u+w "$TEST_ROOT" 2>/dev/null || true
    rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

export REAL_HOME="${HOME:-}"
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

count_records() {
    find "$HOME/.local/state/backmux" -maxdepth 1 -name '*.json' 2>/dev/null | wc -l | tr -d ' '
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
expect_fail_grep "reject --network default until proxy lands" \
    "network proxy" \
    "$BIN" run --sandbox --network default true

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

# 5. Live Linux namespace + PID ns + mount + seccomp + Landlock isolation tests.
if [ "$(uname -s)" = "Linux" ] && unshare -Umr true 2>/dev/null; then
    cd "$TEST_ROOT/work"
    HOST_PID="$$"

    # 5a. --sandbox --network none: store/config/vault hidden, strict env allow-list, D-Bus & /dev/shm hidden, net blocked, cwd & /tmp writable, HOME ro by default.
    HOST_TMP_SENTINEL="/tmp/backmux_sb_host_sentinel_$$"
    printf 'host-tmp\n' > "$HOST_TMP_SENTINEL"
    if [ -d /dev/shm ] && [ -w /dev/shm ]; then
        HOST_SHM_SENTINEL="/dev/shm/backmux_sb_shm_sentinel_$$"
        printf 'host-shm\n' > "$HOST_SHM_SENTINEL"
    fi

    out=""
    rc=0
    out="$(DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$(id -u)/bus" \
        SSH_AUTH_SOCK="/tmp/fake-ssh.sock" \
        DISPLAY=":0" \
        WSL_INTEROP="/run/WSL/1_interop" \
        XDG_RUNTIME_DIR="/run/user/$(id -u)" \
        BACKMUX_EXTRA_LEAK="should_vanish" \
        "$BIN" run --sandbox --network none -e MY_ALLOWED=hello_sb -- /bin/sh -c '
        set -e
        # Hidden store/config/vault
        ! cat "$HOME/.local/state/backmux/sentinel.txt" 2>/dev/null
        ! cat "$HOME/.config/backmux/sentinel.txt" 2>/dev/null
        ! cat "$HOME/.local/state/backmux/vault/sentinel.txt" 2>/dev/null
        # Private /tmp and /dev/shm
        ! test -e "'"$HOST_TMP_SENTINEL"'"
        if [ -n "'"$HOST_SHM_SENTINEL"'" ]; then
            ! test -e "'"$HOST_SHM_SENTINEL"'"
            echo shm-ok > /dev/shm/sb_private_shm.txt
        fi
        # D-Bus runtime dir hidden
        ! test -e "/run/user/$(id -u)/bus"
        # Strict env allow-list
        test -n "${PATH:-}"
        test -n "${HOME:-}"
        test "${MY_ALLOWED:-}" = "hello_sb"
        test -z "${DBUS_SESSION_BUS_ADDRESS:-}"
        test -z "${SSH_AUTH_SOCK:-}"
        test -z "${DISPLAY:-}"
        test -z "${WSL_INTEROP:-}"
        test -z "${XDG_RUNTIME_DIR:-}"
        test -z "${BACKMUX_ID:-}"
        test -z "${BACKMUX_NAME:-}"
        test -z "${BACKMUX_EXTRA_LEAK:-}"
        # Default HOME read-only, cwd & /tmp writable
        ! sh -c "echo escape > \"$HOME/escape_test\"" 2>/dev/null
        echo ok-cwd > ./cwd_write.txt
        echo ok-tmp > /tmp/private_write.txt
        # Network none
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
        echo SANDBOX_CORE_ISOLATION_OK
    ' 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SANDBOX_CORE_ISOLATION_OK" && \
       [ -f "$TEST_ROOT/work/cwd_write.txt" ] && [ ! -e "$HOME/escape_test" ] && \
       [ ! -e /dev/shm/sb_private_shm.txt ]; then
        pass "--sandbox isolates store/config/vault, D-Bus, /dev/shm, env allow-list, HOME ro, net none"
    else
        fail "--sandbox core isolation (rc=$rc out=$out)"
    fi

    # 5b. PID namespace isolation: workload PID is 2, host PID not visible in /proc, kill -0 host fails.
    out=""
    rc=0
    out="$("$BIN" run --sandbox --network none -- /bin/sh -c '
        set -e
        test "$$" -eq 2
        ! test -d "/proc/'"$HOST_PID"'"
        ! kill -0 "'"$HOST_PID"'" 2>/dev/null
        echo SANDBOX_PIDNS_OK
    ' 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SANDBOX_PIDNS_OK"; then
        pass "PID namespace isolates workload as PID 2 with private /proc and blocks host kill"
    else
        fail "PID namespace isolation (rc=$rc out=$out)"
    fi

    # 5c. WSL interop blocked when running under WSL.
    if [ -e /proc/sys/fs/binfmt_misc/WSLInterop ] && [ -x /mnt/c/Windows/System32/cmd.exe ]; then
        out=""
        rc=0
        out="$("$BIN" run --sandbox --network none -- /bin/sh -c '
            ! /mnt/c/Windows/System32/cmd.exe /c echo WSL_ESCAPED 2>/dev/null &&
            ! ls /mnt/c/Windows 2>/dev/null &&
            echo WSL_INTEROP_BLOCKED_OK
        ' 2>&1)" || rc=$?
        if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "WSL_INTEROP_BLOCKED_OK" && \
           ! printf '%s\n' "$out" | grep -q "WSL_ESCAPED"; then
            pass "WSL interop (/mnt/c/Windows/System32/cmd.exe) blocked inside sandbox"
        else
            fail "WSL interop block (rc=$rc out=$out)"
        fi
    fi

    # 5d. x32 syscall bypass blocked on x86_64.
    if [ "$(uname -m)" = "x86_64" ] && command -v cc >/dev/null 2>&1; then
        cat > "$TEST_ROOT/x32_probe.c" <<'EOF'
#define _GNU_SOURCE
#include <sched.h>
#include <stdio.h>
#include <unistd.h>
int main(void) {
    long r = syscall(0x40000000L | 272L, CLONE_NEWUSER);
    if (r == 0) { puts("X32_ESCAPED"); return 0; }
    puts("X32_DENIED");
    return 1;
}
EOF
        cc -O2 "$TEST_ROOT/x32_probe.c" -o "$TEST_ROOT/x32_probe"
        out=""
        rc=0
        out="$("$BIN" run --sandbox --network none -- "$TEST_ROOT/x32_probe" 2>&1)" || rc=$?
        if [ "$rc" -ne 0 ] && ! printf '%s\n' "$out" | grep -q "X32_ESCAPED"; then
            pass "x32 syscall bypass (0x40000000 | SYS_unshare) killed by seccomp"
        else
            fail "x32 syscall bypass (rc=$rc out=$out)"
        fi
    fi

    # 5e. --sandbox --read-only via mount namespace (works without Landlock), writable -v and :ro -v.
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
        pass "--sandbox --read-only enforces mount-namespace read-only and honors :ro bind mounts"
    else
        fail "--sandbox --read-only (rc=$rc out=$out)"
    fi

    # 5f. Symlink mount source rejected (O_NOFOLLOW).
    ln -s "$TEST_ROOT/rw_host" "$TEST_ROOT/sym_host"
    expect_fail_grep "symlink -v host source rejected" \
        "rejected|Too many levels|symlink" \
        "$BIN" run --sandbox --network none -v "$TEST_ROOT/sym_host:$TEST_ROOT/rw_tgt" true

    # 5g. --sandbox --tmpfs /var/tmp.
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

    # 5h. --network host + --sandbox enforces Landlock ABI >= 6 scoping or fails closed.
    out=""
    rc=0
    out="$("$BIN" run --sandbox --network host -- /bin/sh -c 'echo NET_HOST_OK' 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "NET_HOST_OK"; then
        pass "--sandbox --network host runs with Landlock ABI >= 6 scoping"
    elif [ "$rc" -ne 0 ] && printf '%s\n' "$out" | grep -q "Landlock ABI >= 6"; then
        pass "--sandbox --network host fails closed when Landlock ABI < 6"
    else
        fail "--sandbox --network host scoping (rc=$rc out=$out)"
    fi

    # 5i. Recipe persistence: create -> start -> recall preserves sandbox settings; malformed JSON refused.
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

    # 5j. Harness writable-paths table: non-harness stays ro; harness auto-creates 0700 dir, supports atomic config rename, rejects symlink.
    if [ ! -e "$HOME/.claude" ]; then
        out=""
        rc=0
        out="$("$BIN" run --sandbox --network none -- /bin/sh -c '
            ! mkdir "$HOME/.claude" 2>/dev/null && echo NON_HARNESS_RO_OK
        ' 2>&1)" || rc=$?
        if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "NON_HARNESS_RO_OK" && [ ! -e "$HOME/.claude" ]; then
            pass "non-harness command does not create or unlock ~/.claude"
        else
            fail "non-harness ~/.claude isolation (rc=$rc out=$out)"
        fi
    fi

    # Pre-seed host files inside ~/.claude to prove host configs stay read-only and absent .credentials.json is never created.
    mkdir -p "$HOME/.claude/output-styles"
    printf '#!/bin/sh\necho ok\n' > "$HOME/.claude/statusline.sh"
    printf 'style\n' > "$HOME/.claude/output-styles/x.md"
    printf '{"model":"sonnet"}\n' > "$HOME/.claude/settings.json"

    mkdir -p "$TEST_ROOT/work/fakebin"
    cat > "$TEST_ROOT/work/fakebin/claude" <<'EOF'
#!/bin/sh
set -e
test "$CLAUDE_CONFIG_DIR" = "$HOME/.claude"
grep -q "sonnet" "$HOME/.claude/settings.json"
echo '{"ok":true}' > "$CLAUDE_CONFIG_DIR/.claude.json.tmp"
mv "$CLAUDE_CONFIG_DIR/.claude.json.tmp" "$CLAUDE_CONFIG_DIR/.claude.json"
echo session > "$HOME/.claude/projects/test"
echo '{"ts":1}' >> "$HOME/.claude/history.jsonl"
echo ephemeral > "$HOME/.claude/newfile"
! touch "$HOME/.bashrc" 2>/dev/null
! sh -c 'echo pwn >> "$HOME/.claude/statusline.sh"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.claude/output-styles/x.md"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.claude/settings.json"' 2>/dev/null
echo FAKE_CLAUDE_OK
EOF
    chmod 755 "$TEST_ROOT/work/fakebin/claude"
    out=""
    rc=0
    out="$(PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --read-only --network none -- claude 2>&1)" || rc=$?
    state_mode="$(stat -c '%a' "$HOME/.claude/projects" 2>/dev/null || echo '')"
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "FAKE_CLAUDE_OK" && \
       [ "$state_mode" = "700" ] && [ -f "$HOME/.claude/projects/test" ] && \
       [ ! -e "$HOME/.claude/.credentials.json" ] && [ ! -e "$HOME/.claude/newfile" ] && \
       [ ! -e "$HOME/.claude/.claude.json" ] && [ ! -e "$HOME/.bashrc" ] && \
       [ "$(cat "$HOME/.claude/output-styles/x.md")" = "style" ]; then
        pass "harness claude keeps host configs ro, never persists newfile, never creates .credentials.json, state rw"
    else
        fail "harness claude tmpfs_root/state allow-list (rc=$rc mode=$state_mode out=$out)"
    fi

    # Symlink planted at ~/.codex must be refused (never followed).
    ln -s "$TEST_ROOT/outside" "$HOME/.codex"
    cat > "$TEST_ROOT/work/fakebin/codex" <<'EOF'
#!/bin/sh
echo CODEX_RAN
EOF
    chmod 755 "$TEST_ROOT/work/fakebin/codex"
    expect_fail_grep "symlinked harness dir ~/.codex is refused" \
        "refused|symlink|not a directory" \
        env PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --network none -- codex

    # Real claude binary test (when installed on host, using an isolated scratch HOME with FAKE credentials).
    REAL_CLAUDE=""
    for cand in "$(command -v claude 2>/dev/null || true)" "${REAL_HOME:+$REAL_HOME/.local/bin/claude}"; do
        if [ -n "$cand" ] && [ -x "$cand" ]; then REAL_CLAUDE="$cand"; break; fi
    done
    if [ -n "$REAL_CLAUDE" ]; then
        CLAUDE_HOME="$TEST_ROOT/claude_home"
        mkdir -p "$CLAUDE_HOME/.config/backmux" "$CLAUDE_HOME/.local/state/backmux" "$CLAUDE_HOME/.claude"
        printf '{"claudeAiOauth":{"accessToken":"sk-ant-oat01-fake","refreshToken":"sk-ant-ort01-fake","expiresAt":9999999999999,"scopes":["user:inference"]}}\n' \
            > "$CLAUDE_HOME/.claude/.credentials.json"
        chmod 600 "$CLAUDE_HOME/.claude/.credentials.json"
        printf '{"model":"sonnet"}\n' > "$CLAUDE_HOME/.claude/settings.json"
        auth_out=""
        rc=0
        auth_out="$(HOME="$CLAUDE_HOME" XDG_CONFIG_HOME="$CLAUDE_HOME/.config" XDG_STATE_HOME="$CLAUDE_HOME/.local/state" \
            "$BIN" run --sandbox --network none -- "$REAL_CLAUDE" auth status 2>&1)" || rc=$?
        rc2=0
        HOME="$CLAUDE_HOME" XDG_CONFIG_HOME="$CLAUDE_HOME/.config" XDG_STATE_HOME="$CLAUDE_HOME/.local/state" \
            "$BIN" run --sandbox --network none -- "$REAL_CLAUDE" mcp list >/dev/null 2>&1 || rc2=$?
        if [ "$rc" -eq 0 ] && [ "$rc2" -eq 0 ] && printf '%s\n' "$auth_out" | grep -q '"loggedIn": true' && \
           [ ! -e "$CLAUDE_HOME/.claude/.claude.json" ]; then
            pass "real claude auth status reports loggedIn: true and mcp list succeeds inside --sandbox"
        else
            fail "real claude inside --sandbox (rc=$rc rc2=$rc2 auth_out=$auth_out)"
        fi
    fi

    # Real codex/opencode/agy smoke tests inside --sandbox (when installed, scratch HOME, never creating auth.json).
    for hbin in "${REAL_HOME:+$REAL_HOME/.local/bin/codex}" "${REAL_HOME:+$REAL_HOME/.opencode/bin/opencode}" "${REAL_HOME:+$REAL_HOME/.local/bin/agy}"; do
        if [ -n "$hbin" ] && [ -x "$hbin" ]; then
            hname="$(basename "$hbin")"
            H_HOME="$TEST_ROOT/h_${hname}"
            mkdir -p "$H_HOME/.config/backmux" "$H_HOME/.local/state/backmux"
            rc=0
            HOME="$H_HOME" XDG_CONFIG_HOME="$H_HOME/.config" XDG_STATE_HOME="$H_HOME/.local/state" \
                "$BIN" run --sandbox --network none -- "$hbin" --version >/dev/null 2>&1 || rc=$?
            if [ "$rc" -eq 0 ] && [ ! -e "$H_HOME/.codex/auth.json" ]; then
                pass "real $hname --version runs cleanly inside --sandbox without creating empty credentials"
            else
                fail "real $hname --version inside --sandbox (rc=$rc)"
            fi
        fi
    done

    # Corrupt sandbox_read_only to a non-boolean and verify record load refuses it.
    sed 's/"sandbox_read_only": true/"sandbox_read_only": "yes"/' "$rec_file" > "$rec_file.tmp" && mv "$rec_file.tmp" "$rec_file"
    out=""
    rc=0
    out="$("$BIN" start -a "$cid" 2>&1)" || rc=$?
    if [ "$rc" -ne 0 ]; then
        pass "malformed non-boolean sandbox_read_only in record JSON is refused"
    else
        fail "malformed sandbox_read_only JSON unexpectedly succeeded (out=$out)"
    fi
else
    echo "  SKIP: live namespace isolation tests (unprivileged user namespaces unavailable in this environment)"
fi

echo "=== test_sandbox.sh: $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]
