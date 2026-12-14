#!/usr/bin/env bash
# Integration tests for the access screen of `backmux interface`: before the
# default agent starts, the person picks its role (default, open-network,
# system, or a policy file) and extra folders. Checks: the screen and its `?`
# help; Enter starts the agent with `--policy <role>`; a tool call runs without
# a permission prompt under `default` (sandboxed) and `system` (no sandbox);
# `f` adds a folder as `--add-dir`; Esc starts nothing and a later prompt opens
# the screen again, then reaches the agent.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_interface_access: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
[ -x "$BM" ] || { echo "test_interface_access: $BM not found" >&2; exit 1; }
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-if-access.XXXXXX")"
WORK="$TMP/work"
EXTRA="$TMP/extra_dir"
mkdir -p "$WORK" "$EXTRA" "$TMP/bin"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
cat >"$TMP/bin/agy" <<'EOF'
#!/usr/bin/env python3
import os, sys
if len(sys.argv) < 2 or sys.argv[1] != "acp":
    sys.exit(2)
sys.argv = [sys.argv[0]] + sys.argv[2:]
EOF
cat "$FAKE" >>"$TMP/bin/agy"
chmod +x "$TMP/bin/agy"

export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
export PATH="$TMP/bin:$PATH"
unset BACKMUX_ID BACKMUX_NAME

cleanup() {
  local id
  for id in $("$BM" list 2>/dev/null | awk 'NR > 1 { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
    "$BM" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
  done
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "test_interface_access: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout "${3:-10000}" >/dev/null ||
    fail "$1 never showed '$2': $("$BM" peek "$1")"
}

serve_args() {
  "$BM" ps --no-trunc 2>/dev/null | grep -o 'acp _serve[^"]*' | head -1
}

open_ui() {
  (cd "$WORK" && "$BM" detach --name "$1" --size 90 30 -- "$BM" interface >/dev/null) || fail "detach $1 failed"
  expect "$1" 'Agent access for Google Antigravity'
}

close_ui() {
  "$BM" send "$1" '/exit' --enter >/dev/null || fail "send /exit to $1 failed"
  "$BM" wait "$1" --exit --timeout 8000 >/dev/null || fail "$1 did not exit"
}

"$BM" config set wizard done >/dev/null
"$BM" config set default-agent antigravity-acp >/dev/null

# Ctrl-Space / passes the prefix to the new interface. No access choice
# should consume the first command or apply a highlighted process action.
for size in '80 24' '120 40'; do
  read -r cols rows <<<"$size"
  pane="prefix-$cols"
  (cd "$WORK" && "$BM" detach --name "$pane" --size "$cols" "$rows" -e BACKMUX_PREFIX_KEY=Ctrl-Space -- "$BM" interface >/dev/null)
  expect "$pane" 'Type a prompt'
  "$BM" send "$pane" '/info' --enter
  expect "$pane" 'Select a process for /info'
  "$BM" send "$pane" '/peek' --enter
  expect "$pane" 'Select a process for /peek'
  "$BM" send "$pane" --paste 'first prompt' --enter
  expect "$pane" 'Agent access for Google Antigravity'
  "$BM" send "$pane" -k Tab --wait 100
  "$BM" send "$pane" ' edited' --enter
  expect "$pane" 'Agent access for Google Antigravity'
  "$BM" send "$pane" -k Enter
  expect "$pane" 'Fake reply to first prompt edited.' 20000
  close_ui "$pane"
done

# 1. The screen lists the built-in roles; ? shows what each can and cannot do.
open_ui acc-help
screen="$("$BM" peek acc-help)"
for want in 'default' 'open-network' 'system' 'd Save as default' 'f Add folder' '? Role details'; do
  grep -qF -- "$want" <<<"$screen" || fail "screen lacks '$want': $screen"
done
"$BM" send acc-help '?' >/dev/null
expect acc-help 'cannot: reach sites that are not on the allow list'
"$BM" send acc-help -k Escape >/dev/null
expect acc-help 'No agent started'
close_ui acc-help

# 2. Enter starts the default role in a sandbox; a tool call needs no answer.
open_ui acc-def
"$BM" send acc-def -k Enter >/dev/null
expect acc-def 'policy: default' 20000
case "$(serve_args)" in *'--policy default'*) ;; *) fail "default role not passed: $(serve_args)" ;; esac
"$BM" send acc-def 'tools' --enter >/dev/null
expect acc-def 'Removed.'
close_ui acc-def

# 3. The system role runs without a sandbox and still needs no answer.
open_ui acc-sys
"$BM" send acc-sys -k Down >/dev/null
"$BM" send acc-sys -k Down >/dev/null
"$BM" send acc-sys -k Enter >/dev/null
expect acc-sys 'policy: system' 20000
expect acc-sys 'not sandboxed'
case "$(serve_args)" in *'--policy system'*) ;; *) fail "system role not passed: $(serve_args)" ;; esac
"$BM" send acc-sys 'tools' --enter >/dev/null
expect acc-sys 'Removed.'
close_ui acc-sys

# 4. Esc, then a prompt: the screen opens again; f adds a folder; the queued
#    prompt reaches the agent.
open_ui acc-dir
"$BM" send acc-dir -k Escape >/dev/null
expect acc-dir 'No agent started'
"$BM" send acc-dir 'hello access' --enter >/dev/null
expect acc-dir 'Agent access for Google Antigravity'
"$BM" send acc-dir f >/dev/null
"$BM" send acc-dir "$EXTRA" >/dev/null
"$BM" send acc-dir -k Enter >/dev/null
expect acc-dir 'extra_dir'
"$BM" send acc-dir -k Enter >/dev/null
expect acc-dir 'Fake reply to hello access.' 20000
case "$(serve_args)" in *"--add-dir $(cd "$EXTRA" && pwd -P)"*) ;; *) fail "folder not passed: $(serve_args)" ;; esac
close_ui acc-dir

echo "test_interface_access: PASS"
