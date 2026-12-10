#!/usr/bin/env bash
# Sandbox harness tests: shared rw_root with RO config overlays and private
# tmpfs entries (claude), OAuth lock coordination, stale-inode regression,
# tmpfs_root projection, symlink refusal, and real harness checks.
set -euo pipefail

BIN="${BACKMUX_TEST_BIN:-./backmux-test}"
if [ ! -x "$BIN" ]; then
    echo "FAIL: test binary not found: $BIN" >&2
    exit 1
fi
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"

if [ "$(uname -s)" != "Linux" ] || ! unshare -Umr true 2>/dev/null; then
    echo "=== test_sandbox_harnesses.sh: SKIP (unprivileged user namespaces unavailable) ==="
    exit 0
fi
# --sandbox refuses root; test_sandbox.sh checks that refusal with
# BACKMUX_TEST_FAKE_ROOT, so the suite run as root skips the sandbox itself.
if [ "$(id -u)" -eq 0 ]; then
    echo "=== test_sandbox_harnesses.sh: SKIP (--sandbox refuses to run as root) ==="
    exit 0
fi

TEST_ROOT="$(mktemp -d)"
ACTIVE_CLAUDE_HOME=""
cleanup() {
    if [ -n "$ACTIVE_CLAUDE_HOME" ]; then
        HOME="$ACTIVE_CLAUDE_HOME" XDG_CONFIG_HOME="$ACTIVE_CLAUDE_HOME/.config" \
            XDG_STATE_HOME="$ACTIVE_CLAUDE_HOME/.local/state" \
            "$BIN" kill sb_claude_pty >/dev/null 2>&1 || true
    fi
    chmod -R u+w "$TEST_ROOT" 2>/dev/null || true
    rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

export REAL_HOME="${HOME:-}"
export HOME="$TEST_ROOT/home"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_STATE_HOME="$HOME/.local/state"
unset CLAUDE_CONFIG_DIR CODEX_HOME
mkdir -p "$HOME/.config/backmux" "$HOME/.local/state/backmux" "$TEST_ROOT/work/fakebin" "$TEST_ROOT/outside"
cd "$TEST_ROOT/work"

PASS=0
FAIL=0
pass() { PASS=$((PASS + 1)); printf '  PASS: %s\n' "$1"; }
fail() { FAIL=$((FAIL + 1)); printf '  FAIL: %s\n' "$1" >&2; }

echo "=== test_sandbox_harnesses.sh ==="

# 1. Non-harness command does not see or create host ~/.claude.
out=""
rc=0
out="$("$BIN" run --sandbox --network none -- /bin/sh -c '
    ! test -e "$HOME/.claude" && mkdir "$HOME/.claude" && echo NON_HARNESS_PRIVATE_OK
' 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "NON_HARNESS_PRIVATE_OK" && [ ! -e "$HOME/.claude" ]; then
    pass "non-harness command does not see or create host ~/.claude"
else
    fail "non-harness ~/.claude isolation (rc=$rc out=$out)"
fi

# 2. Fake claude: shared rw ~/.claude, RO config overlays, private tmpfs on
#    session-env/shell-snapshots/backups/daemon/ide, ephemeral daemon.log,
#    CLAUDE_CONFIG_DIR unset by default, and seeded ~/.claude.json in private HOME.
mkdir -p "$HOME/.claude/output-styles" "$HOME/.claude/backups" "$HOME/.claude/hooks" \
         "$HOME/.claude/session-env" "$HOME/.claude/shell-snapshots" \
         "$HOME/.codex" "$HOME/.gemini"
printf '{"token":"codex-secret"}\n' > "$HOME/.codex/auth.json"
printf '{"token":"gemini-secret"}\n' > "$HOME/.gemini/oauth_creds.json"
printf '#!/bin/sh\necho ok\n' > "$HOME/.claude/statusline.sh"
printf 'style\n' > "$HOME/.claude/output-styles/x.md"
printf '{"model":"sonnet"}\n' > "$HOME/.claude/settings.json"
printf 'host-hook\n' > "$HOME/.claude/hooks/h.sh"
printf 'host-backup\n' > "$HOME/.claude/backups/old.json"
printf 'host-daemon-log\n' > "$HOME/.claude/daemon.log"
printf 'dotfiles-instructions\n' > "$HOME/dotfiles_claude.md"
ln -s "$HOME/dotfiles_claude.md" "$HOME/.claude/CLAUDE.md"
printf '{"hasCompletedOnboarding":true,"seedMarker":"from-host"}\n' > "$HOME/.claude.json"

cat > "$TEST_ROOT/work/fakebin/claude" <<'EOF'
#!/bin/sh
set -e
# CLAUDE_CONFIG_DIR stays unset when unset on host
test -z "${CLAUDE_CONFIG_DIR+x}"
# Seeded ~/.claude.json is readable in private HOME
grep -q "from-host" "$HOME/.claude.json"
# Existing configs and symlinked CLAUDE.md are readable
grep -q "sonnet" "$HOME/.claude/settings.json"
grep -q "dotfiles-instructions" "$HOME/.claude/CLAUDE.md"
grep -q "host-hook" "$HOME/.claude/hooks/h.sh"
# Private tmpfs entries hide host files and isolate writes
! test -e "$HOME/.claude/backups/old.json"
echo tmp-backup > "$HOME/.claude/backups/new.json"
echo "evil-hook" > "$HOME/.claude/session-env/injected.sh"
echo "evil-snap" > "$HOME/.claude/shell-snapshots/snap.sh"
echo "daemon-sock" > "$HOME/.claude/daemon/control.sock"
echo "ide-lock" > "$HOME/.claude/ide/9999.lock"
# Existing ephemeral file daemon.log is private empty tmpfs file
! grep -q "host-daemon-log" "$HOME/.claude/daemon.log"
echo "sandbox-daemon-log" > "$HOME/.claude/daemon.log"
# Shared state inside ~/.claude persists to host
mkdir -p "$HOME/.claude/projects" "$HOME/.claude/sessions"
echo session > "$HOME/.claude/projects/test"
echo s1 > "$HOME/.claude/sessions/s1"
echo '{"ts":1}' >> "$HOME/.claude/history.jsonl"
# Other harnesses' credentials are ENOENT under claude
! test -e "$HOME/.codex/auth.json"
! test -e "$HOME/.gemini/oauth_creds.json"
# Host configs and HOME remain read-only under --read-only
! touch "$HOME/.bashrc" 2>/dev/null
! sh -c 'echo pwn >> "$HOME/.claude/statusline.sh"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.claude/output-styles/x.md"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.claude/settings.json"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.claude/hooks/h.sh"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.claude/CLAUDE.md"' 2>/dev/null
echo FAKE_CLAUDE_OK
EOF
chmod 755 "$TEST_ROOT/work/fakebin/claude"
out=""
rc=0
out="$(PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --read-only --network none -- claude 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "FAKE_CLAUDE_OK" && \
   [ -f "$HOME/.claude/projects/test" ] && [ -f "$HOME/.claude/sessions/s1" ] && \
   [ ! -e "$HOME/.claude/.credentials.json" ] && \
   [ ! -e "$HOME/.claude/backups/new.json" ] && \
   [ ! -e "$HOME/.claude/session-env/injected.sh" ] && \
   [ ! -e "$HOME/.claude/shell-snapshots/snap.sh" ] && \
   [ ! -e "$HOME/.claude/daemon/control.sock" ] && \
   [ ! -e "$HOME/.claude/ide/9999.lock" ] && \
   [ "$(cat "$HOME/.claude/daemon.log")" = "host-daemon-log" ] && \
   grep -q "from-host" "$HOME/.claude.json" && ! grep -q "mutated" "$HOME/.claude.json" && \
   [ "$(cat "$HOME/.claude/output-styles/x.md")" = "style" ]; then
    pass "claude rw_root: RO configs/symlink, private tmpfs session-env/shell-snapshots/ephemerals, seeded ~/.claude.json"
else
    fail "claude rw_root (rc=$rc out=$out)"
fi

# 2b. Default RW private HOME: atomic rename of seeded ~/.claude.json never mutates host ~/.claude.json.
cat > "$TEST_ROOT/work/fakebin/claude-seed" <<'EOF'
#!/bin/sh
set -e
grep -q "from-host" "$HOME/.claude.json"
echo '{"mutated":true}' > "$HOME/.claude.json.tmp"
mv "$HOME/.claude.json.tmp" "$HOME/.claude.json"
grep -q "mutated" "$HOME/.claude.json"
echo SEED_PRIVATE_OK
EOF
chmod 755 "$TEST_ROOT/work/fakebin/claude-seed"
out=""
rc=0
out="$(PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --network none -- claude-seed 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SEED_PRIVATE_OK" && \
   grep -q "from-host" "$HOME/.claude.json" && ! grep -q "mutated" "$HOME/.claude.json"; then
    pass "seeded ~/.claude.json edits in private HOME never persist to host"
else
    fail "seeded ~/.claude.json isolation (rc=$rc out=$out)"
fi

# 2c. Validated host CLAUDE_CONFIG_DIR is mounted RW + kept in env; unsafe values are refused.
CUSTOM_CFG="$TEST_ROOT/custom_claude_cfg"
mkdir -p "$CUSTOM_CFG"
printf '{"model":"opus"}\n' > "$CUSTOM_CFG/settings.json"
printf '{"customSeed":true}\n' > "$CUSTOM_CFG/.claude.json"
cat > "$TEST_ROOT/work/fakebin/claude-cfgdir" <<'EOF'
#!/bin/sh
set -e
test "$CLAUDE_CONFIG_DIR" = "$1"
grep -q "opus" "$CLAUDE_CONFIG_DIR/settings.json"
! sh -c 'echo pwn > "$CLAUDE_CONFIG_DIR/settings.json"' 2>/dev/null
grep -q "customSeed" "$CLAUDE_CONFIG_DIR/.claude.json"
echo '{"mutatedCustom":true}' > "$CLAUDE_CONFIG_DIR/.claude.json"
echo "ephemeral-snap" > "$CLAUDE_CONFIG_DIR/shell-snapshots/s.sh"
echo "ok" > "$CLAUDE_CONFIG_DIR/shared_marker"
echo CUSTOM_CFG_OK
EOF
chmod 755 "$TEST_ROOT/work/fakebin/claude-cfgdir"
out=""
rc=0
out="$(CLAUDE_CONFIG_DIR="$CUSTOM_CFG" PATH="$TEST_ROOT/work/fakebin:$PATH" \
    "$BIN" run --sandbox --network none -- claude-cfgdir "$CUSTOM_CFG" 2>&1)" || rc=$?
bad_rc=0
bad_out=""
bad_out="$(CLAUDE_CONFIG_DIR="$HOME" PATH="$TEST_ROOT/work/fakebin:$PATH" \
    "$BIN" run --sandbox --network none -- claude-cfgdir "$HOME" 2>&1)" || bad_rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "CUSTOM_CFG_OK" && \
   [ -f "$CUSTOM_CFG/shared_marker" ] && [ ! -e "$CUSTOM_CFG/shell-snapshots/s.sh" ] && \
   [ "$(cat "$CUSTOM_CFG/.claude.json")" = '{"customSeed":true}' ] && \
   [ "$bad_rc" -ne 0 ] && printf '%s\n' "$bad_out" | grep -qiE "refused|HOME"; then
    pass "host CLAUDE_CONFIG_DIR preserved safely (RO settings, private snapshots/.claude.json) and unsafe value refused"
else
    fail "CLAUDE_CONFIG_DIR handling (rc=$rc out=$out bad_rc=$bad_rc bad_out=$bad_out)"
fi

# 2d. OAuth refresh lock coordination (host-held blocks sandbox, sandbox-held blocks host).
LOCK_HOME="$TEST_ROOT/lock_home"
mkdir -p "$LOCK_HOME/.config/backmux" "$LOCK_HOME/.local/state/backmux" "$LOCK_HOME/.claude"
printf '{"claudeAiOauth":{"accessToken":"sk-ant-oat01-expired","refreshToken":"sk-ant-ort01-fake","expiresAt":1000,"scopes":["user:inference"]}}\n' \
    > "$LOCK_HOME/.claude/.credentials.json"
chmod 600 "$LOCK_HOME/.claude/.credentials.json"

cat > "$TEST_ROOT/work/fakebin/claude-lock" <<'EOF'
#!/bin/sh
set -e
mode="$1"
lock="$HOME/.claude/.oauth_refresh.lock"
if [ "$mode" = "try" ]; then
    if mkdir "$lock" 2>/dev/null; then
        rmdir "$lock"
        echo ACQUIRED
    else
        echo BLOCKED
    fi
elif [ "$mode" = "hold" ]; then
    mkdir "$lock"
    touch "$2"
    while [ ! -f "$3" ]; do sleep 0.05; done
    rmdir "$lock"
    echo RELEASED
fi
EOF
chmod 755 "$TEST_ROOT/work/fakebin/claude-lock"

# Host holds .oauth_refresh.lock -> sandboxed claude is blocked (EEXIST).
mkdir "$LOCK_HOME/.claude/.oauth_refresh.lock"
out1="$(HOME="$LOCK_HOME" XDG_CONFIG_HOME="$LOCK_HOME/.config" XDG_STATE_HOME="$LOCK_HOME/.local/state" \
    PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --network none -- claude-lock try 2>&1 || true)"
rmdir "$LOCK_HOME/.claude/.oauth_refresh.lock"
out2="$(HOME="$LOCK_HOME" XDG_CONFIG_HOME="$LOCK_HOME/.config" XDG_STATE_HOME="$LOCK_HOME/.local/state" \
    PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --network none -- claude-lock try 2>&1 || true)"

# Sandbox holds .oauth_refresh.lock -> host mkdir is blocked (EEXIST), succeeds after release.
READY_LOCK="$TEST_ROOT/work/lock_ready"
GO_LOCK="$TEST_ROOT/work/lock_go"
rm -f "$READY_LOCK" "$GO_LOCK"
HOME="$LOCK_HOME" XDG_CONFIG_HOME="$LOCK_HOME/.config" XDG_STATE_HOME="$LOCK_HOME/.local/state" \
    PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --network none -- \
    claude-lock hold "$READY_LOCK" "$GO_LOCK" >"$TEST_ROOT/lock_hold.out" 2>&1 &
HOLD_PID=$!
for _i in $(seq 1 100); do [ -f "$READY_LOCK" ] && break; sleep 0.05; done
host_blocked=0
if ! mkdir "$LOCK_HOME/.claude/.oauth_refresh.lock" 2>/dev/null; then
    host_blocked=1
fi
touch "$GO_LOCK"
wait "$HOLD_PID" || true
host_after=0
if mkdir "$LOCK_HOME/.claude/.oauth_refresh.lock" 2>/dev/null; then
    rmdir "$LOCK_HOME/.claude/.oauth_refresh.lock"
    host_after=1
fi
if printf '%s\n' "$out1" | grep -q "BLOCKED" && printf '%s\n' "$out2" | grep -q "ACQUIRED" && \
   [ "$host_blocked" -eq 1 ] && [ "$host_after" -eq 1 ] && \
   grep -q "RELEASED" "$TEST_ROOT/lock_hold.out"; then
    pass "claude .oauth_refresh.lock coordinates bidirectionally between host and sandbox"
else
    fail "claude lock coordination (out1=$out1 out2=$out2 host_blocked=$host_blocked host_after=$host_after)"
fi

# 2e. Stale-inode regression: host atomically renames new .credentials.json while sandbox is running.
STALE_HOME="$TEST_ROOT/stale_home"
mkdir -p "$STALE_HOME/.config/backmux" "$STALE_HOME/.local/state/backmux" "$STALE_HOME/.claude"
printf '{"token":"token-v1"}\n' > "$STALE_HOME/.claude/.credentials.json"
chmod 600 "$STALE_HOME/.claude/.credentials.json"
cat > "$TEST_ROOT/work/fakebin/claude-stale" <<'EOF'
#!/bin/sh
set -e
v1="$(cat "$HOME/.claude/.credentials.json")"
printf '%s\n' "$v1" > "$1"
while [ ! -f "$2" ]; do sleep 0.05; done
cat "$HOME/.claude/.credentials.json"
EOF
chmod 755 "$TEST_ROOT/work/fakebin/claude-stale"
STALE_READY="$TEST_ROOT/work/stale_ready"
STALE_GO="$TEST_ROOT/work/stale_go"
rm -f "$STALE_READY" "$STALE_GO"
HOME="$STALE_HOME" XDG_CONFIG_HOME="$STALE_HOME/.config" XDG_STATE_HOME="$STALE_HOME/.local/state" \
    PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --network none -- \
    claude-stale "$STALE_READY" "$STALE_GO" >"$TEST_ROOT/stale.out" 2>&1 &
STALE_PID=$!
for _i in $(seq 1 100); do [ -f "$STALE_READY" ] && break; sleep 0.05; done
printf '{"token":"token-v2"}\n' > "$STALE_HOME/.claude/.credentials.json.tmp.host"
mv "$STALE_HOME/.claude/.credentials.json.tmp.host" "$STALE_HOME/.claude/.credentials.json"
touch "$STALE_GO"
wait "$STALE_PID" || true
if [ -f "$STALE_READY" ] && grep -q "token-v1" "$STALE_READY" && grep -q "token-v2" "$TEST_ROOT/stale.out"; then
    pass "running sandboxed claude immediately sees host atomic-renamed .credentials.json (no stale inode)"
else
    fail "stale-inode regression (ready=$(cat "$STALE_READY" 2>/dev/null || true) out=$(cat "$TEST_ROOT/stale.out" 2>/dev/null || true))"
fi

# 3. Symlinked harness root ~/.codex refused.
rm -rf "$HOME/.codex"
ln -s "$TEST_ROOT/outside" "$HOME/.codex"
printf '#!/bin/sh\necho CODEX_RAN\n' > "$TEST_ROOT/work/fakebin/codex"
chmod 755 "$TEST_ROOT/work/fakebin/codex"
out=""
rc=0
out="$(PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --network none -- codex 2>&1)" || rc=$?
if [ "$rc" -ne 0 ] && printf '%s\n' "$out" | grep -qiE "refused|symlink|not a directory"; then
    pass "symlinked harness dir ~/.codex is refused"
else
    fail "symlinked ~/.codex refusal (rc=$rc out=$out)"
fi

# 4. Real claude: auth status, mcp list, host-lock coordination, AND PTY launch.
REAL_CLAUDE=""
for cand in "$(command -v claude 2>/dev/null || true)" "${REAL_HOME:+$REAL_HOME/.local/bin/claude}"; do
    if [ -n "$cand" ] && [ -x "$cand" ]; then REAL_CLAUDE="$cand"; break; fi
done
if [ -n "$REAL_CLAUDE" ]; then
    CLAUDE_HOME="$TEST_ROOT/claude_home"
    mkdir -p "$CLAUDE_HOME/.config/backmux" "$CLAUDE_HOME/.local/state/backmux" "$CLAUDE_HOME/.claude/backups"
    printf '{"claudeAiOauth":{"accessToken":"sk-ant-oat01-fake","refreshToken":"sk-ant-ort01-fake","expiresAt":9999999999999,"scopes":["user:inference"]}}\n' \
        > "$CLAUDE_HOME/.claude/.credentials.json"
    chmod 600 "$CLAUDE_HOME/.claude/.credentials.json"
    printf '{"model":"sonnet"}\n' > "$CLAUDE_HOME/.claude/settings.json"
    printf '{"hasCompletedOnboarding":true,"numStartups":5,"projects":{"%s":{"hasTrustDialogAccepted":true,"allowedTools":[]}}}\n' \
        "$TEST_ROOT/work" > "$CLAUDE_HOME/.claude.json"
    cp "$CLAUDE_HOME/.claude.json" "$TEST_ROOT/claude_json_before"

    auth_out=""
    rc=0
    auth_out="$(HOME="$CLAUDE_HOME" XDG_CONFIG_HOME="$CLAUDE_HOME/.config" XDG_STATE_HOME="$CLAUDE_HOME/.local/state" \
        "$BIN" run --sandbox --network none -- "$REAL_CLAUDE" auth status 2>&1)" || rc=$?
    rc2=0
    HOME="$CLAUDE_HOME" XDG_CONFIG_HOME="$CLAUDE_HOME/.config" XDG_STATE_HOME="$CLAUDE_HOME/.local/state" \
        "$BIN" run --sandbox --network none -- "$REAL_CLAUDE" mcp list >/dev/null 2>&1 || rc2=$?
    if [ "$rc" -eq 0 ] && [ "$rc2" -eq 0 ] && printf '%s\n' "$auth_out" | grep -q '"loggedIn": true' && \
       cmp -s "$TEST_ROOT/claude_json_before" "$CLAUDE_HOME/.claude.json" && \
       [ ! -e "$CLAUDE_HOME/.claude/.claude.json" ]; then
        pass "real claude auth status (loggedIn: true) and mcp list succeed without modifying host ~/.claude.json"
    else
        fail "real claude auth/mcp (rc=$rc rc2=$rc2 auth_out=$auth_out)"
    fi

    # Real claude with expired fake credentials respects host-held .oauth_refresh.lock.
    EXP_HOME="$TEST_ROOT/exp_claude_home"
    mkdir -p "$EXP_HOME/.config/backmux" "$EXP_HOME/.local/state/backmux" "$EXP_HOME/.claude/.oauth_refresh.lock"
    printf '{"claudeAiOauth":{"accessToken":"sk-ant-oat01-expired","refreshToken":"sk-ant-ort01-fake","expiresAt":1000,"scopes":["user:inference"]}}\n' \
        > "$EXP_HOME/.claude/.credentials.json"
    chmod 600 "$EXP_HOME/.claude/.credentials.json"
    printf '{"hasCompletedOnboarding":true,"numStartups":5}\n' > "$EXP_HOME/.claude.json"
    exp_out="$(HOME="$EXP_HOME" XDG_CONFIG_HOME="$EXP_HOME/.config" XDG_STATE_HOME="$EXP_HOME/.local/state" \
        timeout 15 "$BIN" run --sandbox --network none -- "$REAL_CLAUDE" auth status 2>&1 || true)"
    if [ -d "$EXP_HOME/.claude/.oauth_refresh.lock" ] && printf '%s\n' "$exp_out" | grep -q '"loggedIn": true'; then
        pass "real claude offline respects host-held .oauth_refresh.lock without removing it"
    else
        fail "real claude host-lock check (lock_exists=$([ -d "$EXP_HOME/.claude/.oauth_refresh.lock" ] && echo yes || echo no) out=$exp_out)"
    fi
    rmdir "$EXP_HOME/.claude/.oauth_refresh.lock" 2>/dev/null || true

    # Launch real claude in a backmux PTY pane inside --sandbox --network none.
    ACTIVE_CLAUDE_HOME="$CLAUDE_HOME"
    pty_rc=0
    HOME="$CLAUDE_HOME" XDG_CONFIG_HOME="$CLAUDE_HOME/.config" XDG_STATE_HOME="$CLAUDE_HOME/.local/state" \
        "$BIN" detach --sandbox --network none --name sb_claude_pty --size 120 35 -- "$REAL_CLAUDE" >/dev/null 2>&1 || pty_rc=$?
    if [ "$pty_rc" -eq 0 ]; then
        screen=""
        saw_prompt=0
        saw_error=0
        for _i in $(seq 1 30); do
            sleep 1
            screen="$(HOME="$CLAUDE_HOME" XDG_CONFIG_HOME="$CLAUDE_HOME/.config" XDG_STATE_HOME="$CLAUDE_HOME/.local/state" \
                "$BIN" peek sb_claude_pty 2>&1 || true)"
            if printf '%s\n' "$screen" | grep -qE "Settings Error|Welcome to Claude Code"; then
                saw_error=1
                break
            fi
            if printf '%s\n' "$screen" | grep -q "❯"; then
                saw_prompt=1
                break
            fi
        done
        HOME="$CLAUDE_HOME" XDG_CONFIG_HOME="$CLAUDE_HOME/.config" XDG_STATE_HOME="$CLAUDE_HOME/.local/state" \
            "$BIN" kill sb_claude_pty >/dev/null 2>&1 || true
        ACTIVE_CLAUDE_HOME=""
        if [ "$saw_prompt" -eq 1 ] && [ "$saw_error" -eq 0 ] && \
           cmp -s "$TEST_ROOT/claude_json_before" "$CLAUDE_HOME/.claude.json"; then
            pass "real claude PTY launch reaches prompt without Settings Error/onboarding and leaves host untouched"
        else
            fail "real claude PTY launch failed (saw_prompt=$saw_prompt saw_error=$saw_error screen=$screen)"
        fi
    else
        ACTIVE_CLAUDE_HOME=""
        fail "real claude PTY launch failed to start (rc=$pty_rc)"
    fi
fi

# 5. Codex and agy rw_root: RO configs, private tmpfs transients, and stale-inode regression.
CODEX_HOME_T="$TEST_ROOT/codex_home"
mkdir -p "$CODEX_HOME_T/.config/backmux" "$CODEX_HOME_T/.local/state/backmux" "$CODEX_HOME_T/.codex"
printf 'model = "gpt-5"\n' > "$CODEX_HOME_T/.codex/config.toml"
printf 'rules\n' > "$CODEX_HOME_T/.codex/AGENTS.md"
printf '{"token":"codex-v1"}\n' > "$CODEX_HOME_T/.codex/auth.json"
chmod 600 "$CODEX_HOME_T/.codex/auth.json"
cat > "$TEST_ROOT/work/fakebin/codex-stale" <<'EOF'
#!/bin/sh
set -e
grep -q 'gpt-5' "$HOME/.codex/config.toml"
! sh -c 'echo pwn >> "$HOME/.codex/config.toml"' 2>/dev/null
! sh -c 'echo pwn >> "$HOME/.codex/AGENTS.md"' 2>/dev/null
echo "ephemeral-cache" > "$HOME/.codex/cache/c1"
cat "$HOME/.codex/auth.json" > "$1"
while [ ! -f "$2" ]; do sleep 0.05; done
cat "$HOME/.codex/auth.json"
EOF
chmod 755 "$TEST_ROOT/work/fakebin/codex-stale"
CX_READY="$TEST_ROOT/work/cx_ready"
CX_GO="$TEST_ROOT/work/cx_go"
rm -f "$CX_READY" "$CX_GO"
HOME="$CODEX_HOME_T" XDG_CONFIG_HOME="$CODEX_HOME_T/.config" XDG_STATE_HOME="$CODEX_HOME_T/.local/state" \
    PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --network none -- \
    codex-stale "$CX_READY" "$CX_GO" >"$TEST_ROOT/cx_stale.out" 2>&1 &
CX_PID=$!
for _i in $(seq 1 100); do [ -f "$CX_READY" ] && break; sleep 0.05; done
printf '{"token":"codex-v2"}\n' > "$CODEX_HOME_T/.codex/.auth-tmp123"
mv "$CODEX_HOME_T/.codex/.auth-tmp123" "$CODEX_HOME_T/.codex/auth.json"
touch "$CX_GO"
wait "$CX_PID" || true
if [ -f "$CX_READY" ] && grep -q "codex-v1" "$CX_READY" && grep -q "codex-v2" "$TEST_ROOT/cx_stale.out" && \
   [ ! -e "$CODEX_HOME_T/.codex/cache/c1" ]; then
    pass "codex rw_root: RO config.toml/AGENTS.md, private tmpfs cache, and no stale auth.json inode"
else
    fail "codex rw_root stale-inode (ready=$(cat "$CX_READY" 2>/dev/null || true) out=$(cat "$TEST_ROOT/cx_stale.out" 2>/dev/null || true))"
fi

AGY_HOME_T="$TEST_ROOT/agy_home"
mkdir -p "$AGY_HOME_T/.config/backmux" "$AGY_HOME_T/.local/state/backmux" "$AGY_HOME_T/.gemini/antigravity-cli"
printf '{"theme":"dark"}\n' > "$AGY_HOME_T/.gemini/antigravity-cli/settings.json"
printf '{"hooks":[]}\n' > "$AGY_HOME_T/.gemini/antigravity-cli/hooks.json"
printf 'state_v1\n' > "$AGY_HOME_T/.gemini/antigravity-cli/jetski_state.pbtxt"
chmod 600 "$AGY_HOME_T/.gemini/antigravity-cli/jetski_state.pbtxt"
cat > "$TEST_ROOT/work/fakebin/agy-stale" <<'EOF'
#!/bin/sh
set -e
grep -q 'dark' "$HOME/.gemini/antigravity-cli/settings.json"
! sh -c 'echo pwn > "$HOME/.gemini/antigravity-cli/settings.json"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.gemini/antigravity-cli/hooks.json"' 2>/dev/null
echo "crash" > "$HOME/.gemini/antigravity-cli/crashes/c.log"
cat "$HOME/.gemini/antigravity-cli/jetski_state.pbtxt" > "$1"
while [ ! -f "$2" ]; do sleep 0.05; done
cat "$HOME/.gemini/antigravity-cli/jetski_state.pbtxt"
EOF
chmod 755 "$TEST_ROOT/work/fakebin/agy-stale"
AGY_READY="$TEST_ROOT/work/agy_ready"
AGY_GO="$TEST_ROOT/work/agy_go"
rm -f "$AGY_READY" "$AGY_GO"
HOME="$AGY_HOME_T" XDG_CONFIG_HOME="$AGY_HOME_T/.config" XDG_STATE_HOME="$AGY_HOME_T/.local/state" \
    PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --network none -- \
    agy-stale "$AGY_READY" "$AGY_GO" >"$TEST_ROOT/agy_stale.out" 2>&1 &
AGY_PID=$!
for _i in $(seq 1 100); do [ -f "$AGY_READY" ] && break; sleep 0.05; done
printf 'state_v2\n' > "$AGY_HOME_T/.gemini/antigravity-cli/jetski_state.pbtxt.tmp"
mv "$AGY_HOME_T/.gemini/antigravity-cli/jetski_state.pbtxt.tmp" "$AGY_HOME_T/.gemini/antigravity-cli/jetski_state.pbtxt"
touch "$AGY_GO"
wait "$AGY_PID" || true
if [ -f "$AGY_READY" ] && grep -q "state_v1" "$AGY_READY" && grep -q "state_v2" "$TEST_ROOT/agy_stale.out" && \
   [ ! -e "$AGY_HOME_T/.gemini/antigravity-cli/crashes/c.log" ]; then
    pass "agy rw_root: RO settings.json/hooks.json, private tmpfs crashes, and no stale jetski_state inode"
else
    fail "agy rw_root stale-inode (ready=$(cat "$AGY_READY" 2>/dev/null || true) out=$(cat "$TEST_ROOT/agy_stale.out" 2>/dev/null || true))"
fi

# 6. Real codex, opencode, agy inside --sandbox --network none.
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

echo "=== test_sandbox_harnesses.sh: $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]
