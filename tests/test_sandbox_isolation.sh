#!/usr/bin/env bash
# Live sandbox isolation on Linux: namespaces, hidden store, config, vault
# and host sockets, the environment allow-list, mounts, seccomp, Landlock,
# and recipe persistence.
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
    echo "=== test_sandbox_isolation.sh: SKIP (--sandbox refuses to run as root) ==="
    exit 0
fi

. "$(dirname "$0")/sandbox_fixture.sh"

echo "=== test_sandbox_isolation.sh ==="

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
        # Private disk-backed HOME writable for caches (never touches host HOME); cwd & /tmp writable
        echo cache-ok > "$HOME/cache_probe.txt"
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
       [ -f "$TEST_ROOT/work/cwd_write.txt" ] && [ ! -e "$HOME/cache_probe.txt" ] && \
       [ ! -e /dev/shm/sb_private_shm.txt ]; then
        pass "--sandbox isolates store/config/vault, D-Bus, /dev/shm, env allow-list, private HOME, net none"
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

    # 5e. --sandbox --read-only keeps private HOME read-only while cwd, writable -v stay rw and :ro stays ro.
    out=""
    rc=0
    out="$("$BIN" run --sandbox --read-only --network none \
        -v "$TEST_ROOT/rw_host:$TEST_ROOT/rw_tgt" \
        -v "$TEST_ROOT/ro_host:$TEST_ROOT/ro_tgt:ro" -- /bin/sh -c '
        set -e
        echo rw-ok > "'"$TEST_ROOT/rw_tgt/written.txt"'"
        echo cwd-ro-ok > ./cwd_ro_write.txt
        ! sh -c "echo nope > \"$HOME/home_ro_write.txt\"" 2>/dev/null
        test "$(cat "'"$TEST_ROOT/ro_tgt/file.txt"'")" = "ro-data"
        ! sh -c "echo nope > '"$TEST_ROOT/ro_tgt/blocked.txt"'" 2>/dev/null
        ! test -e "'"$TEST_ROOT/outside"'"
        echo SANDBOX_RO_OK
    ' 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SANDBOX_RO_OK" && \
       [ -f "$TEST_ROOT/rw_host/written.txt" ] && [ -f "$TEST_ROOT/work/cwd_ro_write.txt" ] && \
       [ ! -e "$TEST_ROOT/ro_host/blocked.txt" ] && [ ! -e "$TEST_ROOT/outside/blocked.txt" ]; then
        pass "--sandbox --read-only locks private HOME read-only while keeping cwd writable and honoring :ro"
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

    # 5j. /run, /var/run, and ~/.docker/run host sockets hidden; /etc/resolv.conf preserved.
    HOST_RESOLV_READABLE=0
    [ -r /etc/resolv.conf ] && HOST_RESOLV_READABLE=1
    HOST_RESOLV_IN_RUN=0
    if [ -L /etc/resolv.conf ]; then
        case "$(readlink -f /etc/resolv.conf 2>/dev/null || true)" in
            /run/*|/var/run/*) HOST_RESOLV_IN_RUN=1 ;;
        esac
    fi
    HOST_DBUS_SOCK=0
    [ -S /run/dbus/system_bus_socket ] && HOST_DBUS_SOCK=1

    mkdir -p "$HOME/.docker/run"
    DOCKER_TEST_SOCK="$HOME/.docker/run/test.sock"
    if command -v python3 >/dev/null 2>&1; then
        DOCKER_TEST_SOCK="$DOCKER_TEST_SOCK" python3 -c 'import os, socket, time; p = os.environ["DOCKER_TEST_SOCK"]; os.path.exists(p) and os.unlink(p); s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.bind(p); s.listen(4); time.sleep(30)' &
        DOCKER_SOCK_PID=$!
        for _ in 1 2 3 4 5 6 7 8 9 10; do [ -S "$DOCKER_TEST_SOCK" ] && break; sleep 0.05; done
    fi

    out=""
    rc=0
    out="$("$BIN" run --sandbox --network none -- /bin/sh -c '
        set -e
        # /run and /var/run have no host sockets and are read-only
        test -z "$(find /run -type s 2>/dev/null)"
        test -z "$(find /var/run/ -type s 2>/dev/null)"
        ! test -e /run/dbus/system_bus_socket
        ! test -e /run/docker.sock
        ! test -e /var/run/docker.sock
        ! touch /run/sb_probe 2>/dev/null
        if [ "'"$HOST_RESOLV_IN_RUN"'" = "0" ]; then
            test -z "$(ls -A /run)"
        fi
        # ~/.docker/run is absent in default-deny sandbox HOME
        ! test -e "$HOME/.docker/run"
        if command -v python3 >/dev/null 2>&1; then
            python3 -c "
import errno, os, socket, sys
for p, req in [(\"/run/dbus/system_bus_socket\", '"$HOST_DBUS_SOCK"'), (os.path.expanduser(\"~/.docker/run/test.sock\"), 1)]:
    if not req:
        continue
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        s.connect(p)
        sys.stderr.write(\"UNEXPECTED_CONNECT:\" + p + \"\n\")
        sys.exit(1)
    except FileNotFoundError:
        pass
    except OSError as e:
        if e.errno != errno.ENOENT:
            sys.stderr.write(\"WRONG_ERRNO:\" + p + \":\" + str(e) + \"\n\")
            sys.exit(1)
    finally:
        s.close()
"
        fi
        # Positive: /etc/resolv.conf remains readable when present on host
        if [ "'"$HOST_RESOLV_READABLE"'" = "1" ]; then
            test -r /etc/resolv.conf
            cat /etc/resolv.conf >/dev/null
        fi
        echo SANDBOX_RUN_HIDE_OK
    ' 2>&1)" || rc=$?
    [ -n "$DOCKER_SOCK_PID" ] && kill "$DOCKER_SOCK_PID" 2>/dev/null || true
    DOCKER_SOCK_PID=""
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SANDBOX_RUN_HIDE_OK"; then
        pass "/run, /var/run, and ~/.docker/run sockets hidden while /etc/resolv.conf stays readable"
    else
        fail "/run and ~/.docker/run isolation (rc=$rc out=$out)"
    fi

    # 5k. WSLg (/mnt/wslg) and /mnt/wsl hidden; /mnt/wslg/distro store socket escape blocked.
    if [ -d /mnt/wslg ]; then
        WSL_SOCK="$HOME/.local/state/backmux/planted.sock"
        if command -v python3 >/dev/null 2>&1; then
            WSL_SOCK="$WSL_SOCK" python3 -c 'import os, socket, time; p = os.environ["WSL_SOCK"]; os.path.exists(p) and os.unlink(p); s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.bind(p); s.listen(4); time.sleep(30)' &
            WSL_SOCK_PID=$!
            for _ in 1 2 3 4 5 6 7 8 9 10; do [ -S "$WSL_SOCK" ] && break; sleep 0.05; done
        fi
        out=""; rc=0
        out="$("$BIN" run --sandbox --network none -- /bin/sh -c '
            set -e
            ! test -e /mnt
            ! test -e /mnt/wslg
            ! test -e "/mnt/wslg/run/user/$(id -u)"
            ! test -e "/mnt/wslg/distro'"$WSL_SOCK"'"
            ! test -e /mnt/wsl
            if command -v python3 >/dev/null 2>&1; then
                python3 -c "import errno, socket, sys; s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
try: s.connect(\"/mnt/wslg/distro'"$WSL_SOCK"'\"); sys.exit(1)
except FileNotFoundError: pass
except OSError as e: sys.exit(0 if e.errno == errno.ENOENT else 1)
finally: s.close()"
            fi
            [ "'"$HOST_RESOLV_READABLE"'" = "0" ] || { test -r /etc/resolv.conf && cat /etc/resolv.conf >/dev/null; }
            echo SANDBOX_WSLG_HIDE_OK
        ' 2>&1)" || rc=$?
        [ -n "$WSL_SOCK_PID" ] && kill "$WSL_SOCK_PID" 2>/dev/null || true; WSL_SOCK_PID=""
        if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SANDBOX_WSLG_HIDE_OK"; then
            pass "/mnt and /mnt/wslg absent (/mnt/wslg/distro socket unreachable, /etc/resolv.conf readable)"
        else
            fail "/mnt/wslg isolation (rc=$rc out=$out)"
        fi
    fi

    # 5l. Symlink in agent-writable cwd cannot trick expose_program_dir_ro into
    #     exposing an unrelated host directory read-only.
    SECRET_HOST_DIR="$TEST_ROOT/secret_host_dir"
    mkdir -p "$SECRET_HOST_DIR"
    printf '#!/bin/sh\ntest ! -e "%s/secret.txt" && echo SYM_DIR_NOT_EXPOSED\n' "$SECRET_HOST_DIR" >"$SECRET_HOST_DIR/tool"
    printf 'TOP_SECRET_DATA\n' >"$SECRET_HOST_DIR/secret.txt"
    chmod +x "$SECRET_HOST_DIR/tool"
    SYM_WS="$TEST_ROOT/sym_ws"
    mkdir -p "$SYM_WS"
    ln -s "$SECRET_HOST_DIR/tool" "$SYM_WS/evil_tool"
    out=""; rc=0
    out="$(cd "$SYM_WS" && "$BIN" run --sandbox --network none -- "$SYM_WS/evil_tool" 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SYM_DIR_NOT_EXPOSED"; then
        pass "writable symlink target parent dir refused by expose_program_dir_ro"
    else
        fail "writable symlink exposed parent dir inside sandbox (rc=$rc out=$out)"
    fi

    # 5m. .git anti-rename mount + private writable copies for config/hooks/info,
    #     missing hooks dir, and linked worktree .git file isolation.
    if command -v git >/dev/null 2>&1; then
        GIT_WS="$TEST_ROOT/git_priv_ws"
        GIT_WT="$TEST_ROOT/git_priv_wt"
        mkdir -p "$GIT_WS"
        (
            cd "$GIT_WS"
            git init -q
            git config user.email "test@example.com"
            git config user.name "Test"
            echo "hello" >a.txt
            git add a.txt
            git commit -q -m "init"
            rm -rf .git/hooks
            mkdir -p .git/modules/sub
            printf '[core]\n\tbare = false\n' > .git/modules/sub/config
            printf 'ref: refs/heads/main\n' > .git/modules/sub/HEAD
            printf '[core]\n\t# host worktree cfg\n' > .git/config.worktree
            git worktree add -q -b wt-branch "$GIT_WT"
        )
        ORIG_CFG="$(cat "$GIT_WS/.git/config")"
        ORIG_WT_CFG="$(cat "$GIT_WS/.git/config.worktree")"
        ORIG_SUB_CFG="$(cat "$GIT_WS/.git/modules/sub/config")"
        ORIG_WT_DOTGIT="$(cat "$GIT_WT/.git")"
        WT_META_DIR="$GIT_WS/.git/worktrees/$(basename "$GIT_WT")"
        ORIG_WT_COMMONDIR="$(cat "$WT_META_DIR/commondir")"
        out=""; rc=0
        out="$(cd "$GIT_WS" && "$BIN" run --sandbox --network none -- /bin/sh -c '
            set -e
            ! mv .git .gitx 2>/dev/null
            ! mv .git/modules/sub .git/modules/subx 2>/dev/null
            echo "world" >> a.txt
            git add a.txt
            git commit -q -m "second"
            printf "#!/bin/sh\necho SANDBOX_HOOK\n" > .git/hooks/pre-commit
            chmod +x .git/hooks/pre-commit
            printf "\n# sandbox-only\n" >> .git/config
            printf "\n# sandbox-wt-cfg\n" >> .git/config.worktree
            printf "\n# sub-sandbox\n" >> .git/modules/sub/config
            printf "*.sb-tmp\n" >> .git/info/exclude
            grep -q "sandbox-only" .git/config
            test -x .git/hooks/pre-commit
            echo GIT_PRIV_OK
        ' 2>&1)" || rc=$?
        if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "GIT_PRIV_OK" && \
           [ "$(cat "$GIT_WS/.git/config")" = "$ORIG_CFG" ] && \
           [ "$(cat "$GIT_WS/.git/config.worktree")" = "$ORIG_WT_CFG" ] && \
           [ "$(cat "$GIT_WS/.git/modules/sub/config")" = "$ORIG_SUB_CFG" ] && \
           [ ! -e "$GIT_WS/.git/hooks/pre-commit" ] && \
           [ ! -e "$GIT_WS/.git/commondir" ] && \
           [ -z "$(git -C "$GIT_WS" status --short)" ] && \
           ! grep -q 'sb-tmp' "$GIT_WS/.git/info/exclude" 2>/dev/null; then
            pass ".git + modules anti-rename and private config/config.worktree/hooks/info isolation"
        else
            fail ".git private isolation (rc=$rc out=$out)"
        fi
        out=""; rc=0
        out="$(cd "$GIT_WT" && "$BIN" run --sandbox --network none -- /bin/sh -c '
            set -e
            ! mv .git .gitx 2>/dev/null
            printf "gitdir: /tmp/evil\n" > .git
            printf "/tmp/evil\n" > "'"$WT_META_DIR"'/commondir"
            echo WT_PRIV_OK
        ' 2>&1)" || rc=$?
        if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "WT_PRIV_OK" && \
           [ "$(cat "$GIT_WT/.git")" = "$ORIG_WT_DOTGIT" ] && \
           [ "$(cat "$WT_META_DIR/commondir")" = "$ORIG_WT_COMMONDIR" ]; then
            pass "linked worktree .git and commondir cannot be renamed or modified on host"
        else
            fail "linked worktree .git isolation (rc=$rc out=$out)"
        fi

        # 5o. Concurrent sandboxes in a repo with absent .git/hooks: A creates
        #     .git/hooks and exits while B is running; B writes .git/hooks/x and
        #     must NOT leak it to the host (proves A's exit does not detach B's mount).
        CONC_WS="$TEST_ROOT/git_conc_ws"
        mkdir -p "$CONC_WS"
        (cd "$CONC_WS" && git init -q && rm -rf .git/hooks)
        FIFO_A_RDY="$TEST_ROOT/conc_a_rdy.fifo"
        FIFO_A_GO="$TEST_ROOT/conc_a_go.fifo"
        FIFO_B_RDY="$TEST_ROOT/conc_b_rdy.fifo"
        FIFO_B_GO="$TEST_ROOT/conc_b_go.fifo"
        mkfifo "$FIFO_A_RDY" "$FIFO_A_GO" "$FIFO_B_RDY" "$FIFO_B_GO"
        (cd "$CONC_WS" && timeout 10 "$BIN" run --sandbox --network none \
            -v "$FIFO_A_RDY:$FIFO_A_RDY" -v "$FIFO_A_GO:$FIFO_A_GO" -- /bin/sh -c '
            test -d .git/hooks && printf ok > "'"$FIFO_A_RDY"'" && cat "'"$FIFO_A_GO"'" >/dev/null
        ' >/dev/null 2>&1) &
        SBA_PID=$!
        timeout 5 cat "$FIFO_A_RDY" >/dev/null || true
        (cd "$CONC_WS" && timeout 10 "$BIN" run --sandbox --network none \
            -v "$FIFO_B_RDY:$FIFO_B_RDY" -v "$FIFO_B_GO:$FIFO_B_GO" -- /bin/sh -c '
            printf ok > "'"$FIFO_B_RDY"'" && cat "'"$FIFO_B_GO"'" >/dev/null && \
            mkdir -p .git/hooks && printf "#!/bin/sh\necho LEAK\n" > .git/hooks/x && printf ok > b_wrote.txt
        ' >/dev/null 2>&1) &
        SBB_PID=$!
        timeout 5 cat "$FIFO_B_RDY" >/dev/null || true
        timeout 5 sh -c 'printf go > "$1"' _ "$FIFO_A_GO" || true
        wait "$SBA_PID" || true
        timeout 5 sh -c 'printf go > "$1"' _ "$FIFO_B_GO" || true
        wait "$SBB_PID" || true
        if [ -f "$CONC_WS/b_wrote.txt" ] && [ ! -e "$CONC_WS/.git/hooks/x" ]; then
            pass "concurrent sandbox keeps private .git/hooks mount after first sandbox exits"
        else
            fail "concurrent sandbox hooks isolation (b_wrote=$(test -f "$CONC_WS/b_wrote.txt" && echo yes || echo no) leak=$(test -e "$CONC_WS/.git/hooks/x" && echo yes || echo no))"
        fi
    fi
else
    echo "=== test_sandbox_isolation.sh: SKIP (unprivileged user namespaces unavailable) ==="
    exit 0
fi

echo "=== test_sandbox_isolation.sh: $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]
