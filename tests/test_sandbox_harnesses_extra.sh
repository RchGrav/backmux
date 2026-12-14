#!/usr/bin/env bash
# Sandbox harness hardening tests: default-deny RO for existing unlisted entries,
# RO placeholders for absent auto-loaded configs, private daemon/control tmpfs,
# and zero-warning startup of real claude, codex, and agy on fresh scratch HOME.
set -euo pipefail

BIN="${BACKMUX_TEST_BIN:-./backmux-test}"
if [ ! -x "$BIN" ]; then
    echo "FAIL: test binary not found: $BIN" >&2
    exit 1
fi
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"

if [ "$(uname -s)" != "Linux" ] || ! unshare -Umr true 2>/dev/null; then
    echo "=== test_sandbox_harnesses_extra.sh: SKIP (unprivileged user namespaces unavailable) ==="
    exit 0
fi
# --sandbox refuses root; test_sandbox.sh checks that refusal with
# BACKMUX_TEST_FAKE_ROOT, so the suite run as root skips the sandbox itself.
if [ "$(id -u)" -eq 0 ]; then
    echo "=== test_sandbox_harnesses_extra.sh: SKIP (--sandbox refuses to run as root) ==="
    exit 0
fi

TEST_ROOT="$(mktemp -d)"
cleanup() {
    chmod -R u+w "$TEST_ROOT" 2>/dev/null || true
    rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

export REAL_HOME="${HOME:-}"
unset CLAUDE_CONFIG_DIR CODEX_HOME
mkdir -p "$TEST_ROOT/work/fakebin"
cd "$TEST_ROOT/work"

PASS=0
FAIL=0
pass() { PASS=$((PASS + 1)); printf '  PASS: %s\n' "$1"; }
fail() { FAIL=$((FAIL + 1)); printf '  FAIL: %s\n' "$1" >&2; }

echo "=== test_sandbox_harnesses_extra.sh ==="

# Helper: python3 snippet asserting open(..., "w") raises EROFS.
cat > "$TEST_ROOT/work/assert_erofs.py" <<'PY'
import errno, sys
for p in sys.argv[1:]:
    try:
        open(p, "w").close()
    except OSError as e:
        if e.errno != errno.EROFS:
            sys.stderr.write(f"expected EROFS for {p}, got errno={e.errno} ({e.strerror})\n")
            sys.exit(1)
    else:
        sys.stderr.write(f"unexpectedly writable: {p}\n")
        sys.exit(1)
PY

# 1. Claude: existing unlisted entry is RO (EROFS), absent config placeholders
#    (settings.json, CLAUDE.md, hooks/x.sh, agents/x.md, ...) fail EROFS,
#    and daemon/ stays private tmpfs.
CH="$TEST_ROOT/claude_hard"
mkdir -p "$CH/.config/backmux" "$CH/.local/state/backmux" "$CH/.claude/unlisted_dir"
printf 'host-unlisted\n' > "$CH/.claude/unlisted_script.sh"
printf 'host-sub\n' > "$CH/.claude/unlisted_dir/f"
cat > "$TEST_ROOT/work/fakebin/claude" <<'EOF'
#!/bin/sh
set -e
while [ "${1#-}" != "$1" ]; do shift; done
python3 "$1" \
    "$HOME/.claude/unlisted_script.sh" \
    "$HOME/.claude/unlisted_dir/f" \
    "$HOME/.claude/unlisted_dir/new" \
    "$HOME/.claude/settings.json" \
    "$HOME/.claude/settings.local.json" \
    "$HOME/.claude/keybindings.json" \
    "$HOME/.claude/daemon.json" \
    "$HOME/.claude/CLAUDE.md" \
    "$HOME/.claude/hooks/x.sh" \
    "$HOME/.claude/agents/x.md" \
    "$HOME/.claude/commands/x.md" \
    "$HOME/.claude/skills/x.md" \
    "$HOME/.claude/plugins/x.json"
echo "sb-daemon" > "$HOME/.claude/daemon/ctl.sock"
echo CLAUDE_HARD_OK
EOF
chmod 755 "$TEST_ROOT/work/fakebin/claude"
out=""
rc=0
out="$(HOME="$CH" XDG_CONFIG_HOME="$CH/.config" XDG_STATE_HOME="$CH/.local/state" \
    PATH="$TEST_ROOT/work/fakebin:$PATH" \
    "$BIN" run --sandbox --network none -- claude "$TEST_ROOT/work/assert_erofs.py" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "CLAUDE_HARD_OK" && \
   [ "$(cat "$CH/.claude/unlisted_script.sh")" = "host-unlisted" ] && \
   [ "$(cat "$CH/.claude/settings.json")" = "{}" ] && \
   [ ! -e "$CH/.claude/hooks/x.sh" ] && [ ! -e "$CH/.claude/agents/x.md" ] && \
   [ ! -e "$CH/.claude/daemon/ctl.sock" ]; then
    pass "claude default-deny RO protects unlisted entries, absent placeholders (EROFS), and private daemon/"
else
    fail "claude hardening (rc=$rc out=$out)"
fi

# 2. Codex: existing unlisted entry + existing plugins/ are RO (EROFS), absent
#    AGENTS.md/config.toml/hooks.json/rules/ fail EROFS, and app-server-control/
#    + app-server-daemon/ stay private (host socket untouched).
CX="$TEST_ROOT/codex_hard"
mkdir -p "$CX/.config/backmux" "$CX/.local/state/backmux" \
         "$CX/.codex/plugins" "$CX/.codex/app-server-control"
printf 'host-unlisted\n' > "$CX/.codex/unlisted.txt"
printf 'host-plugin\n' > "$CX/.codex/plugins/p.json"
printf 'host-sock\n' > "$CX/.codex/app-server-control/app-server-control.sock"
cat > "$TEST_ROOT/work/fakebin/codex" <<'EOF'
#!/bin/sh
set -e
while [ "${1#-}" != "$1" ]; do shift; done
python3 "$1" \
    "$HOME/.codex/unlisted.txt" \
    "$HOME/.codex/plugins/p.json" \
    "$HOME/.codex/plugins/new.json" \
    "$HOME/.codex/AGENTS.md" \
    "$HOME/.codex/AGENTS.override.md" \
    "$HOME/.codex/config.toml" \
    "$HOME/.codex/hooks.json" \
    "$HOME/.codex/rules/r.md" \
    "$HOME/.codex/agents/a.md" \
    "$HOME/.codex/skills/s.md" \
    "$HOME/.codex/packages/p"
! test -e "$HOME/.codex/app-server-control/app-server-control.sock"
echo "hijacked" > "$HOME/.codex/app-server-control/app-server-control.sock"
echo "sb-daemon" > "$HOME/.codex/app-server-daemon/ctl.sock"
echo CODEX_HARD_OK
EOF
chmod 755 "$TEST_ROOT/work/fakebin/codex"
out=""
rc=0
out="$(HOME="$CX" XDG_CONFIG_HOME="$CX/.config" XDG_STATE_HOME="$CX/.local/state" \
    PATH="$TEST_ROOT/work/fakebin:$PATH" \
    "$BIN" run --sandbox --network none -- codex "$TEST_ROOT/work/assert_erofs.py" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "CODEX_HARD_OK" && \
   [ "$(cat "$CX/.codex/unlisted.txt")" = "host-unlisted" ] && \
   [ "$(cat "$CX/.codex/plugins/p.json")" = "host-plugin" ] && \
   [ "$(cat "$CX/.codex/app-server-control/app-server-control.sock")" = "host-sock" ] && \
   [ ! -e "$CX/.codex/app-server-daemon/ctl.sock" ]; then
    pass "codex default-deny RO protects unlisted/plugins/absent AGENTS.md (EROFS) and isolates app-server-control/daemon"
else
    fail "codex hardening (rc=$rc out=$out)"
fi

# 3. Agy: existing unlisted entry + existing bin/agentapi are RO (EROFS), absent
#    settings.json/hooks.json/secplugins/ fail EROFS, and daemon/ + persistent_terminals/ stay private.
AG="$TEST_ROOT/agy_hard"
mkdir -p "$AG/.config/backmux" "$AG/.local/state/backmux" \
         "$AG/.gemini/antigravity-cli/bin"
printf 'host-unlisted\n' > "$AG/.gemini/antigravity-cli/unlisted.txt"
printf '#!/bin/sh\necho real-agentapi\n' > "$AG/.gemini/antigravity-cli/bin/agentapi"
chmod 755 "$AG/.gemini/antigravity-cli/bin/agentapi"
cat > "$TEST_ROOT/work/fakebin/agy" <<'EOF'
#!/bin/sh
set -e
while [ "${1#-}" != "$1" ]; do shift; done
python3 "$1" \
    "$HOME/.gemini/antigravity-cli/unlisted.txt" \
    "$HOME/.gemini/antigravity-cli/bin/agentapi" \
    "$HOME/.gemini/antigravity-cli/bin/other" \
    "$HOME/.gemini/antigravity-cli/settings.json" \
    "$HOME/.gemini/antigravity-cli/hooks.json" \
    "$HOME/.gemini/antigravity-cli/secplugins/p.json" \
    "$HOME/.gemini/antigravity-cli/skills/s.md" \
    "$HOME/.gemini/antigravity-cli/rules/r.md" \
    "$HOME/.gemini/antigravity-cli/plugins/p.json"
# Replacing bin/agentapi via rename also fails
! sh -c 'echo pwn > "$HOME/.gemini/antigravity-cli/bin/agentapi.tmp" && mv "$HOME/.gemini/antigravity-cli/bin/agentapi.tmp" "$HOME/.gemini/antigravity-cli/bin/agentapi"' 2>/dev/null
echo "sb-daemon" > "$HOME/.gemini/antigravity-cli/daemon/ctl.sock"
echo "sb-pt" > "$HOME/.gemini/antigravity-cli/persistent_terminals/t1"
echo AGY_HARD_OK
EOF
chmod 755 "$TEST_ROOT/work/fakebin/agy"
out=""
rc=0
out="$(HOME="$AG" XDG_CONFIG_HOME="$AG/.config" XDG_STATE_HOME="$AG/.local/state" \
    PATH="$TEST_ROOT/work/fakebin:$PATH" \
    "$BIN" run --sandbox --network none -- agy "$TEST_ROOT/work/assert_erofs.py" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "AGY_HARD_OK" && \
   [ "$(cat "$AG/.gemini/antigravity-cli/unlisted.txt")" = "host-unlisted" ] && \
   grep -q "real-agentapi" "$AG/.gemini/antigravity-cli/bin/agentapi" && \
   [ ! -e "$AG/.gemini/antigravity-cli/daemon/ctl.sock" ] && \
   [ ! -e "$AG/.gemini/antigravity-cli/persistent_terminals/t1" ]; then
    pass "agy default-deny RO protects unlisted/bin/agentapi/placeholders (EROFS) and isolates daemon/persistent_terminals"
else
    fail "agy hardening (rc=$rc out=$out)"
fi

# 4. Real codex and agy start with zero placeholder warnings on fresh scratch HOME.
REAL_CODEX="${REAL_HOME:+$REAL_HOME/.local/bin/codex}"
if [ -n "$REAL_CODEX" ] && [ -x "$REAL_CODEX" ]; then
    RCX="$TEST_ROOT/real_codex_ph"
    mkdir -p "$RCX/.config/backmux" "$RCX/.local/state/backmux"
    out=""
    rc=0
    out="$(HOME="$RCX" XDG_CONFIG_HOME="$RCX/.config" XDG_STATE_HOME="$RCX/.local/state" \
        "$BIN" run --sandbox --network none -- "$REAL_CODEX" login status 2>&1)" || rc=$?
    if ! printf '%s\n' "$out" | grep -qiE "invalid|parse error|failed to read|hooks\.json|config\.toml|AGENTS\.md"; then
        pass "real codex starts on auto-created RO placeholders with zero config warnings"
    else
        fail "real codex placeholder warnings (rc=$rc out=$out)"
    fi
fi

REAL_AGY="${REAL_HOME:+$REAL_HOME/.local/bin/agy}"
if [ -n "$REAL_AGY" ] && [ -x "$REAL_AGY" ]; then
    RAG="$TEST_ROOT/real_agy_ph"
    mkdir -p "$RAG/.config/backmux" "$RAG/.local/state/backmux"
    out=""
    rc=0
    out="$(HOME="$RAG" XDG_CONFIG_HOME="$RAG/.config" XDG_STATE_HOME="$RAG/.local/state" \
        "$BIN" run --sandbox --network none -- "$REAL_AGY" mcp list 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ] && ! printf '%s\n' "$out" | grep -qiE "warning|invalid|error|settings\.json|hooks\.json"; then
        pass "real agy starts on auto-created RO placeholders with zero config warnings"
    else
        fail "real agy placeholder warnings (rc=$rc out=$out)"
    fi
fi

# 5. Cargo registry projection + credential hiding, and _bmux_relay harness unwrapping.
CRH="$TEST_ROOT/cargo_relay_home"
mkdir -p "$CRH/.config/backmux" "$CRH/.local/state/backmux" \
         "$CRH/.cargo/registry/cache" "$CRH/.claude/hooks" \
         "$CRH/.npm-global/bin" "$CRH/.npm-global/lib/node_modules/fake-claude/bin"
printf 'crate-index-ok\n' > "$CRH/.cargo/registry/cache/sample.crate"
printf '[net]\noffline = true\n' > "$CRH/.cargo/config.toml"
printf '[registry]\ntoken = "secret-cargo-token"\n' > "$CRH/.cargo/credentials.toml"
printf 'relay-hook-ok\n' > "$CRH/.claude/hooks/h.sh"
printf 'NODE_MOD_OK\n' > "$CRH/.npm-global/lib/node_modules/fake-claude/helper.txt"
cat > "$CRH/.npm-global/lib/node_modules/fake-claude/bin/claude.js" <<'EOF'
#!/bin/sh
set -e
grep -q "crate-index-ok" "$HOME/.cargo/registry/cache/sample.crate"
grep -q "offline = true" "$HOME/.cargo/config.toml"
! test -e "$HOME/.cargo/credentials.toml"
grep -q "relay-hook-ok" "$HOME/.claude/hooks/h.sh"
echo CARGO_AND_RELAY_OK
EOF
chmod 755 "$CRH/.npm-global/lib/node_modules/fake-claude/bin/claude.js"
ln -s "../lib/node_modules/fake-claude/bin/claude.js" "$CRH/.npm-global/bin/claude"
out=""
rc=0
out="$(HOME="$CRH" XDG_CONFIG_HOME="$CRH/.config" XDG_STATE_HOME="$CRH/.local/state" \
    "$BIN" run --sandbox --network none -- "$CRH/.npm-global/bin/claude" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "CARGO_AND_RELAY_OK"; then
    pass "cargo registry/config projected RO while credentials.toml stays hidden"
else
    fail "cargo registry projection / credential hiding (rc=$rc out=$out)"
fi

echo "=== test_sandbox_harnesses_extra.sh: $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]
