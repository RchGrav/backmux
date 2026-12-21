#!/usr/bin/env bash
# Search the same project recording through the broker and the local client.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/bm-history.XXXXXXXX")" && pwd -P)"
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp" TEST_ROOT="$tmp" BACKMUX_ACTOR_HOME="$tmp"
export XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_ACP_REGISTRY_FILE="$tmp/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT BACKMUX_STORE CODEX_HOME CLAUDE_CONFIG_DIR GEMINI_CLI_HOME XDG_DATA_HOME
printf '{"version":"test","agents":[{"id":"codex-acp"}]}\n' > "$BACKMUX_ACP_REGISTRY_FILE"
python3 "$root/tests/project_history.py" "${BACKMUX_TEST_BIN:-$root/backmux-test}"
python3 "$root/tests/project_worktrees.py" "${BACKMUX_TEST_BIN:-$root/backmux-test}"
python3 "$root/tests/project_tasks.py" "${BACKMUX_TEST_BIN:-$root/backmux-test}"
python3 "$root/tests/project_requests.py" "${BACKMUX_TEST_BIN:-$root/backmux-test}"
python3 "$root/tests/project_handoffs.py" "${BACKMUX_TEST_BIN:-$root/backmux-test}"
python3 "$root/tests/project_peers.py" "${BACKMUX_TEST_BIN:-$root/backmux-test}"
python3 "$root/tests/project_catalog.py" "${BACKMUX_TEST_BIN:-$root/backmux-test}"
python3 "$root/tests/todo_branch.py"
python3 "$root/tests/todo_intake.py"
python3 "$root/tests/todo.py"
python3 "$root/tests/todo_reconnect.py"
