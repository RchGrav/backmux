#!/usr/bin/env bash
# Default-deny pivot_root sandbox tests: credential/socket ENOENT, /mnt|/media|/srv
# absence, private devpts isolation, dangerous cwd/-v refusal, linked git worktree
# commit, ~/.gitconfig + ~/.config/git/config, -v ~/bin:~/bin:ro + PATH filtering,
# and private per-launch HOME cleanup.
set -euo pipefail

BIN="${BACKMUX_TEST_BIN:-./backmux-test}"
if [ ! -x "$BIN" ]; then
    echo "FAIL: test binary not found: $BIN" >&2
    exit 1
fi
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"

if [ "$(uname -s)" != "Linux" ] || ! unshare -Umr true 2>/dev/null; then
    echo "=== test_sandbox_root.sh: SKIP (unprivileged user namespaces unavailable) ==="
    exit 0
fi
# --sandbox refuses root; test_sandbox.sh checks that refusal with
# BACKMUX_TEST_FAKE_ROOT, so the suite run as root skips the sandbox itself.
if [ "$(id -u)" -eq 0 ]; then
    echo "=== test_sandbox_root.sh: SKIP (--sandbox refuses to run as root) ==="
    exit 0
fi

TEST_ROOT="$(mktemp -d)"
SOCK_PIDS=()
cleanup() {
    for p in "${SOCK_PIDS[@]:-}"; do
        [ -n "$p" ] && kill "$p" 2>/dev/null || true
    done
    chmod -R u+w "$TEST_ROOT" 2>/dev/null || true
    rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

export HOME="$TEST_ROOT/home"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_STATE_HOME="$HOME/.local/state"
mkdir -p "$HOME/.config/backmux" "$HOME/.local/state/backmux/vault" "$TEST_ROOT/work"
cd "$TEST_ROOT/work"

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

echo "=== test_sandbox_root.sh ==="

# 1. Host credentials, live Unix sockets, and /mnt|/media|/srv are ENOENT inside sandbox.
mkdir -p "$HOME/.ssh" "$HOME/.aws" "$HOME/.config/gh" "$HOME/.cargo" "$HOME/.docker" \
         "$HOME/.local/state/callbox" "$HOME/.local/state/hold" "$HOME/.metaform"
printf 'FAKE_KEY\n' > "$HOME/.ssh/id_ed25519"
printf '[default]\naws_secret_access_key=FAKE\n' > "$HOME/.aws/credentials"
printf 'github.com:\n  oauth_token: FAKE\n' > "$HOME/.config/gh/hosts.yml"
printf 'machine example.com password FAKE\n' > "$HOME/.netrc"
printf 'https://u:p@example.com\n' > "$HOME/.git-credentials"
printf '[registry]\ntoken = "FAKE"\n' > "$HOME/.cargo/credentials.toml"
printf '{"auths":{}}\n' > "$HOME/.docker/config.json"

if command -v python3 >/dev/null 2>&1; then
    for sp in \
        "$HOME/.local/state/backmux/live.sock" \
        "$HOME/.local/state/callbox/live.sock" \
        "$HOME/.local/state/hold/live.sock" \
        "$HOME/.metaform/live.sock"; do
        SOCK_PATH="$sp" python3 -c 'import os, socket, time
p = os.environ["SOCK_PATH"]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.bind(p); s.listen(2); time.sleep(30)' &
        SOCK_PIDS+=("$!")
    done
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        [ -S "$HOME/.metaform/live.sock" ] && break
        sleep 0.05
    done
fi

out=""
rc=0
out="$("$BIN" run --sandbox --network none -- /bin/sh -c '
    set -e
    for p in \
        "$HOME/.ssh/id_ed25519" \
        "$HOME/.aws/credentials" \
        "$HOME/.config/gh/hosts.yml" \
        "$HOME/.netrc" \
        "$HOME/.git-credentials" \
        "$HOME/.cargo/credentials.toml" \
        "$HOME/.docker/config.json" \
        "$HOME/.local/state/backmux/live.sock" \
        "$HOME/.local/state/callbox/live.sock" \
        "$HOME/.local/state/hold/live.sock" \
        "$HOME/.metaform/live.sock" \
        /mnt /media /srv; do
        ! test -e "$p"
    done
    echo DEFAULT_DENY_ENOENT_OK
' 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "DEFAULT_DENY_ENOENT_OK"; then
    pass "host credentials, live sockets, and /mnt|/media|/srv are ENOENT"
else
    fail "default-deny ENOENT check (rc=$rc out=$out)"
fi

# 2. Host /dev/pts/N cannot be opened from inside the sandbox; private devpts works.
HOST_PTS_LIST="$(ls /dev/pts 2>/dev/null | grep -E '^[0-9]+$' | tr '\n' ' ' || true)"
out=""
rc=0
out="$("$BIN" run --sandbox --network none -- /bin/sh -c '
    set -e
    test -c /dev/ptmx
    test -L /dev/ptmx
    test -d /dev/pts
    for n in '"$HOST_PTS_LIST"'; do
        ! test -e "/dev/pts/$n"
    done
    if command -v python3 >/dev/null 2>&1; then
        python3 -c "import os, pty; m, s = pty.openpty(); os.close(m); os.close(s)"
    fi
    echo PRIVATE_DEVPTS_OK
' 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "PRIVATE_DEVPTS_OK"; then
    pass "host /dev/pts/N unreachable and private devpts openpty succeeds"
else
    fail "private devpts isolation (rc=$rc out=$out)"
fi

# 3. Dangerous cwd (/, store ancestor) and dangerous -v ($HOME, /, store parent) refused;
# cwd=$HOME succeeds while masking Backmux store/config/vault and host credentials.
expect_fail_grep "refuse cwd=/" "refused|host root" \
    bash -c 'cd / && exec "$1" run --sandbox --network none -- true' _ "$BIN"
expect_fail_grep "refuse cwd=store ancestor" "refused|store|config|vault" \
    bash -c 'cd "$HOME/.local" && exec "$1" run --sandbox --network none -- true' _ "$BIN"
expect_fail_grep "refuse -v \$HOME:/work" "refused|host HOME" \
    "$BIN" run --sandbox --network none -v "$HOME:/work" -- true
expect_fail_grep "refuse -v /:/hostroot" "refused|host root" \
    "$BIN" run --sandbox --network none -v "/:/hostroot" -- true
expect_fail_grep "refuse -v store ancestor" "refused|store|config|vault" \
    "$BIN" run --sandbox --network none -v "$HOME/.local/state:/st" -- true

mkdir -p "$HOME/.ssh" "$HOME/.config/backmux"
printf 'SSH_SECRET\n' > "$HOME/.ssh/id_test"
printf 'NETRC_SECRET\n' > "$HOME/.netrc"
printf 'CFG_SECRET\n' > "$HOME/.config/backmux/secret.txt"
printf 'HOME_NOTE\n' > "$HOME/notes.txt"
out=""
rc=0
out="$(bash -c 'cd "$HOME" && exec "$1" run --sandbox --network none -- /bin/sh -c '\''
    set -e
    test "$(cat "$HOME/notes.txt")" = "HOME_NOTE"
    ! cat "$HOME/.ssh/id_test" >/dev/null 2>&1
    ! test -s "$HOME/.netrc"
    ! cat "$HOME/.config/backmux/secret.txt" >/dev/null 2>&1
    ! ls "$HOME/.local/state/backmux" >/dev/null 2>&1
    echo HOME_CWD_MASKED_OK
'\''' _ "$BIN" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "HOME_CWD_MASKED_OK"; then
    pass "cwd=\$HOME succeeds while masking Backmux config/store and host credentials"
else
    fail "cwd=\$HOME masking (rc=$rc out=$out)"
fi

# 4. Private per-launch HOME writable for caches and cleaned up on exit.
out=""
rc=0
out="$("$BIN" run --sandbox --network none -- /bin/sh -c '
    set -e
    mkdir -p "$HOME/.npm" "$HOME/.cache"
    echo cached > "$HOME/.npm/marker"
    test "$(cat "$HOME/.npm/marker")" = "cached"
    echo PRIVATE_HOME_OK
' 2>&1)" || rc=$?
LEFTOVER="$(find "$HOME/.local/state/backmux/sandbox" -mindepth 1 -maxdepth 1 \( -name 'home.*' -o -name 'root.*' \) 2>/dev/null | wc -l | tr -d ' ')"
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "PRIVATE_HOME_OK" && \
   [ ! -e "$HOME/.npm/marker" ] && [ "$LEFTOVER" = "0" ]; then
    pass "private per-launch HOME accepts cache writes and is deleted on exit"
else
    fail "private HOME lifecycle (rc=$rc leftover=$LEFTOVER out=$out)"
fi

# 5. ~/.gitconfig and ~/.config/git/config readable (read-only); linked git worktree commit succeeds.
mkdir -p "$HOME/.config/git"
printf '[user]\n\tname = Sandbox Tester\n\temail = sb@example.test\n' > "$HOME/.gitconfig"
printf '[core]\n\tautocrlf = false\n' > "$HOME/.config/git/config"

if command -v git >/dev/null 2>&1; then
    MAIN_REPO="$TEST_ROOT/main_repo"
    WT_DIR="$TEST_ROOT/linked_wt"
    mkdir -p "$MAIN_REPO"
    git -C "$MAIN_REPO" init -q
    git -C "$MAIN_REPO" config user.name "Host"
    git -C "$MAIN_REPO" config user.email "host@example.test"
    printf 'hello\n' > "$MAIN_REPO/README.md"
    git -C "$MAIN_REPO" add README.md
    git -C "$MAIN_REPO" commit -q -m "initial"
    git -C "$MAIN_REPO" worktree add -q -b wt-branch "$WT_DIR"

    out=""
    rc=0
    out="$(cd "$WT_DIR" && "$BIN" run --sandbox --network none -- /bin/sh -c '
        set -e
        grep -q "Sandbox Tester" "$HOME/.gitconfig"
        grep -q "autocrlf" "$HOME/.config/git/config"
        ! sh -c "echo bad >> \"$HOME/.gitconfig\"" 2>/dev/null
        ! test -e "$HOME/.git-credentials"
        git status --short >/dev/null
        printf "from-sandbox\n" > wt_file.txt
        git add wt_file.txt
        git commit -q -m "sandbox commit"
        git log -1 --oneline | grep -q "sandbox commit"
        echo LINKED_WORKTREE_COMMIT_OK
    ' 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "LINKED_WORKTREE_COMMIT_OK" && \
       git -C "$MAIN_REPO" log wt-branch -1 --oneline | grep -q "sandbox commit"; then
        pass "linked git worktree commit succeeds and ~/.gitconfig + ~/.config/git/config are ro"
    else
        fail "linked git worktree commit (rc=$rc out=$out)"
    fi

    # 5b. Under --sandbox --read-only: cwd + linked git worktree commit + harness state stay
    #     writable, while writing directly to private HOME fails with EROFS.
    mkdir -p "$TEST_ROOT/fakebin"
    cat > "$TEST_ROOT/fakebin/claude" <<'EOF'
#!/bin/sh
set -e
# 1. Writing to cwd and committing in linked git worktree succeeds under --read-only
printf 'ro-cwd-commit\n' > ro_wt_file.txt
git add ro_wt_file.txt
git commit -q -m "ro sandbox commit"
# 2. Writing to harness state succeeds under --read-only
mkdir -p "$HOME/.claude/sessions"
printf 'state-ok\n' > "$HOME/.claude/sessions/ro_s1"
# 3. Writing directly to private HOME fails with EROFS
if command -v python3 >/dev/null 2>&1; then
    python3 -c 'import errno, os, sys
try:
    open(os.path.join(os.environ["HOME"], "ro_test"), "w").close()
    sys.exit(1)
except OSError as e:
    sys.exit(0 if e.errno == errno.EROFS else 1)'
else
    ! touch "$HOME/ro_test" 2>/dev/null
fi
echo RO_CONTRACT_OK
EOF
    chmod 755 "$TEST_ROOT/fakebin/claude"
    out=""
    rc=0
    out="$(cd "$WT_DIR" && PATH="$TEST_ROOT/fakebin:$PATH" \
        "$BIN" run --sandbox --read-only --network none -- claude 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "RO_CONTRACT_OK" && \
       git -C "$MAIN_REPO" log wt-branch -1 --oneline | grep -q "ro sandbox commit" && \
       [ -f "$HOME/.claude/sessions/ro_s1" ]; then
        pass "--read-only keeps cwd/git worktree and harness state writable while private HOME fails EROFS"
    else
        fail "--read-only contract (rc=$rc out=$out)"
    fi
fi

# 6. -v ~/bin:~/bin:ro makes custom tool executable; unmounted $HOME/unmounted_bin filtered from PATH.
mkdir -p "$HOME/bin" "$HOME/unmounted_bin"
printf '#!/bin/sh\necho CUSTOM_TOOL_RAN\n' > "$HOME/bin/mytool"
chmod 755 "$HOME/bin/mytool"
out=""
rc=0
out="$(PATH="$HOME/bin:$HOME/unmounted_bin:$PATH" "$BIN" run --sandbox --network none \
    -v '~/bin:~/bin:ro' -- /bin/sh -c '
    set -e
    test "$(mytool)" = "CUSTOM_TOOL_RAN"
    ! sh -c "echo x > \"$HOME/bin/pwn\"" 2>/dev/null
    case ":$PATH:" in
        *":$HOME/bin:"*) ;;
        *) exit 1 ;;
    esac
    case ":$PATH:" in
        *":$HOME/unmounted_bin:"*) exit 1 ;;
    esac
    echo CUSTOM_BIN_PATH_OK
' 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "CUSTOM_BIN_PATH_OK"; then
    pass "-v ~/bin:~/bin:ro makes custom tool executable and filters unmounted HOME PATH entries"
else
    fail "-v ~/bin:~/bin:ro and PATH filtering (rc=$rc out=$out)"
fi

echo "=== test_sandbox_root.sh: $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]
