#!/usr/bin/env bash
# Sandbox harness tests: tmpfs_root projection, seed_file, ephemeral paths,
# symlink preservation, real claude PTY onboarding/auth, and codex/opencode/agy.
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

# 2. Fake claude: seed_file, ephemeral backups, top-level symlink, ro configs, rw state,
#    and other harnesses (~/.codex/auth.json, ~/.gemini/oauth_creds.json) stay ENOENT.
mkdir -p "$HOME/.claude/output-styles" "$HOME/.claude/backups" "$HOME/.codex" "$HOME/.gemini"
printf '{"token":"codex-secret"}\n' > "$HOME/.codex/auth.json"
printf '{"token":"gemini-secret"}\n' > "$HOME/.gemini/oauth_creds.json"
printf '#!/bin/sh\necho ok\n' > "$HOME/.claude/statusline.sh"
printf 'style\n' > "$HOME/.claude/output-styles/x.md"
printf '{"model":"sonnet"}\n' > "$HOME/.claude/settings.json"
printf 'host-backup\n' > "$HOME/.claude/backups/old.json"
printf 'dotfiles-instructions\n' > "$HOME/dotfiles_claude.md"
ln -s "$HOME/dotfiles_claude.md" "$HOME/.claude/CLAUDE.md"
printf '{"hasCompletedOnboarding":true,"seedMarker":"from-host"}\n' > "$HOME/.claude.json"
printf '{"staleHost":true}\n' > "$HOME/.claude/.claude.json"

cat > "$TEST_ROOT/work/fakebin/claude" <<'EOF'
#!/bin/sh
set -e
test "$CLAUDE_CONFIG_DIR" = "$HOME/.claude"
grep -q "sonnet" "$HOME/.claude/settings.json"
grep -q "dotfiles-instructions" "$HOME/.claude/CLAUDE.md"
grep -q "from-host" "$HOME/.claude/.claude.json"
# Ephemeral backups: host backup not projected; new backup writable in tmpfs
! test -e "$HOME/.claude/backups/old.json"
mkdir -p "$HOME/.claude/backups"
echo tmp-backup > "$HOME/.claude/backups/new.json"
# Atomic rename of seeded .claude.json succeeds in tmpfs
echo '{"mutated":true}' > "$HOME/.claude/.claude.json.tmp"
mv "$HOME/.claude/.claude.json.tmp" "$HOME/.claude/.claude.json"
# Persistent state writable
echo session > "$HOME/.claude/projects/test"
echo s1 > "$HOME/.claude/sessions/s1"
echo '{"ts":1}' >> "$HOME/.claude/history.jsonl"
# Ephemeral new top-level file never persists to host
echo ephemeral > "$HOME/.claude/newfile"
# Other harnesses' credentials are ENOENT under claude
! test -e "$HOME/.codex/auth.json"
! test -e "$HOME/.gemini/oauth_creds.json"
# Host configs and HOME remain read-only under --read-only
! touch "$HOME/.bashrc" 2>/dev/null
! sh -c 'echo pwn >> "$HOME/.claude/statusline.sh"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.claude/output-styles/x.md"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.claude/settings.json"' 2>/dev/null
! sh -c 'echo pwn > "$HOME/.claude/CLAUDE.md"' 2>/dev/null
echo FAKE_CLAUDE_OK
EOF
chmod 755 "$TEST_ROOT/work/fakebin/claude"
out=""
rc=0
out="$(PATH="$TEST_ROOT/work/fakebin:$PATH" "$BIN" run --sandbox --read-only --network none -- claude 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "FAKE_CLAUDE_OK" && \
   [ -f "$HOME/.claude/projects/test" ] && [ -f "$HOME/.claude/sessions/s1" ] && \
   [ ! -e "$HOME/.claude/.credentials.json" ] && [ ! -e "$HOME/.claude/newfile" ] && \
   [ "$(cat "$HOME/.claude/.claude.json")" = '{"staleHost":true}' ] && [ ! -e "$HOME/.claude/backups/new.json" ] && \
   grep -q "from-host" "$HOME/.claude.json" && ! grep -q "mutated" "$HOME/.claude.json" && \
   [ "$(cat "$HOME/.claude/output-styles/x.md")" = "style" ]; then
    pass "claude tmpfs_root: seed_file, ephemeral backups, top-level symlink, ro configs, rw state"
else
    fail "claude tmpfs_root (rc=$rc out=$out)"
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

# 4. Real claude: auth status, mcp list, AND PTY launch with seeded ~/.claude.json (no onboarding).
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

# 5. Real codex, opencode, agy inside --sandbox --network none.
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
