# Shared setup for the sandbox tests, sourced after BIN is set: a scratch
# HOME holding a store, config and vault with sentinel files, cleanup on
# exit, and the pass, fail, expect_fail_grep and count_records helpers.

TEST_ROOT="$(mktemp -d)"
HOST_TMP_SENTINEL=""
HOST_SHM_SENTINEL=""
DOCKER_SOCK_PID=""
WSL_SOCK_PID=""
cleanup() {
    [ -n "$DOCKER_SOCK_PID" ] && kill "$DOCKER_SOCK_PID" 2>/dev/null || true
    [ -n "$WSL_SOCK_PID" ] && kill "$WSL_SOCK_PID" 2>/dev/null || true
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
