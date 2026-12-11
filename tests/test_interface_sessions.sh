#!/usr/bin/env bash
# Integration tests for `backmux interface` session lifecycle & launch options
# at both 80x24 and 120x40: fresh launch, -c/-r//resume//continue picker &
# restart, positional query, -n//rename, /exit broker ownership, Ctrl-C 3-state,
# Ctrl-D 2-state, /new & /reset aliases, --model, --permission-mode, --add-dir,
# and -p/--print (text & json).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_interface_sessions: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
[ -x "$BM" ] || { echo "test_interface_sessions: $BM not found" >&2; exit 1; }
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-if-sessions.XXXXXX")"
WORK="$TMP/work"
EXTRA="$TMP/extra_dir"
mkdir -p "$WORK" "$EXTRA" "$TMP/bin"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
cat >"$TMP/bin/agy" <<'EOF'
#!/usr/bin/env python3
import sys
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
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
  done
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "test_interface_sessions: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null ||
    fail "$1 never showed '$2': $("$BM" peek "$1")"
}

count_services() {
  "$BM" list 2>/dev/null | awk '$3 == "Service" && /Running/ { c++ } END { print c + 0 }'
}

"$BM" config set wizard done >/dev/null
"$BM" config set chat-name tester >/dev/null
"$BM" config set default-agent antigravity-acp >/dev/null

# 1. --add-dir validation rejects nonexistent paths and non-directories.
if "$BM" interface --add-dir "$TMP/does-not-exist" -p "hi" 2>"$TMP/adddir.err"; then
  fail "--add-dir accepted nonexistent path"
fi
grep -qi 'add-dir' "$TMP/adddir.err" || fail "missing --add-dir error: $(cat "$TMP/adddir.err")"

# 2. Non-interactive -p / --print with --output-format text and json (no TTY).
(
  cd "$WORK"
  out_txt="$("$BM" interface -p --output-format text --model sonnet --permission-mode plan --add-dir "$EXTRA" "print text check" 2>"$TMP/p_txt.err")"
  grep -q 'Fake reply to print text check.' <<<"$out_txt" ||
    fail "-p text output mismatch: $out_txt (err: $(cat "$TMP/p_txt.err"))"

  out_json="$("$BM" interface -p --output-format json -n print-json-sess "print json check" 2>"$TMP/p_json.err")"
  python3 - "$out_json" <<'PY' || fail "-p json output invalid: $out_json"
import json, sys
d = json.loads(sys.argv[1])
assert d.get("session_id"), d
assert d.get("broker_id"), d
assert "Fake reply to print json check." in d.get("result", ""), d
assert d.get("stop_reason") == "end_turn", d
PY
)
[ "$(count_services)" -eq 0 ] || fail "-p leaked a running broker: $("$BM" list)"

# Run interactive matrix at both 80x24 and 120x40.
run_matrix() {
  local cols="$1" rows="$2" tag="s${1}x${2}"
  local wdir="$TMP/work_${tag}"
  mkdir -p "$wdir"

  # 3. Fresh session on launch: two opens in same folder get 2 distinct brokers.
  (cd "$wdir" && "$BM" detach --name "${tag}-a" --size "$cols" "$rows" -- "$BM" interface -n "${tag}-alpha" >/dev/null)
  expect "${tag}-a" 'idle · controller'
  (cd "$wdir" && "$BM" detach --name "${tag}-b" --size "$cols" "$rows" -- "$BM" interface "initial query ${tag}" >/dev/null)
  expect "${tag}-b" 'idle · controller'
  expect "${tag}-b" "Fake reply to initial query ${tag}."
  [ "$(count_services)" -ge 2 ] || fail "($tag) second launch did not start a fresh broker: $("$BM" list)"

  # 4. /rename updates session name; no-arg /rename shows current name.
  "$BM" send "${tag}-a" '/rename' --enter
  expect "${tag}-a" "Current session name: ${tag}-alpha"
  "$BM" send "${tag}-a" "/rename ${tag}-renamed" --enter
  expect "${tag}-a" "Renamed session to ${tag}-renamed."
  "$BM" send "${tag}-a" "first prompt on alpha" --enter
  expect "${tag}-a" "Fake reply to first prompt on alpha."

  # 5. /new and /reset aliases for /clear.
  "$BM" send "${tag}-a" '/new' --enter
  expect "${tag}-a" 'Started a new session'
  "$BM" send "${tag}-a" '/reset' --enter
  expect "${tag}-a" 'Started a new session'
  "$BM" send "${tag}-a" "after reset prompt" --enter
  expect "${tag}-a" "Fake reply to after reset prompt."

  # 6. Ctrl-C 3-state: interrupt running turn, clear input, double-press exits & ends own broker.
  "$BM" send "${tag}-b" "slow question" --enter
  expect "${tag}-b" 'running · controller'
  "$BM" send "${tag}-b" -k C-c
  expect "${tag}-b" 'Interrupted.'
  expect "${tag}-b" 'idle · controller'
  "$BM" send "${tag}-b" --text "draft text"
  expect "${tag}-b" '> draft text'
  "$BM" send "${tag}-b" -k C-c
  "$BM" wait "${tag}-b" --idle 200 --timeout 2000 >/dev/null || true
  if "$BM" peek "${tag}-b" | grep -q '> draft text'; then
    fail "($tag) Ctrl-C did not clear input"
  fi
  "$BM" send "${tag}-b" -k C-c
  expect "${tag}-b" 'Press Ctrl-C again to exit'
  "$BM" send "${tag}-b" -k C-c
  "$BM" wait "${tag}-b" --exit --timeout 5000 >/dev/null || fail "($tag) second Ctrl-C did not exit"
  "$BM" info "${tag}-b" | grep -q 'exited (exit 0)' || fail "($tag) Ctrl-C exit not 0"

  # 7. Ctrl-D 2-state: forward-delete with text, double-press within 800ms exits.
  (cd "$wdir" && "$BM" detach --name "${tag}-d" --size "$cols" "$rows" -- "$BM" interface -r "${tag}-renamed" >/dev/null)
  expect "${tag}-d" 'This pane is watching'
  "$BM" send "${tag}-d" --text "ab" -k Left -k C-d
  expect "${tag}-d" '> a'
  if "$BM" peek "${tag}-d" | grep -q '> ab'; then
    fail "($tag) Ctrl-D did not forward-delete 'b'"
  fi
  "$BM" send "${tag}-d" -k C-u

  # 8. /exit on owner while another client (tag-d) is attached keeps broker alive!
  "$BM" send "${tag}-a" '/exit' --enter
  "$BM" wait "${tag}-a" --exit --timeout 5000 >/dev/null || fail "($tag) /exit did not exit tag-a"
  "$BM" logs "${tag}-a" | grep -q 'kept running for another attached client' ||
    fail "($tag) /exit did not print kept-running notice: $("$BM" logs "${tag}-a")"
  [ "$(count_services)" -ge 1 ] || fail "($tag) /exit killed broker despite attached watcher"

  # Watcher exiting via double Ctrl-D does NOT kill the broker it did not start.
  "$BM" send "${tag}-d" -k C-d
  expect "${tag}-d" 'Press Ctrl-D again to exit'
  "$BM" send "${tag}-d" -k C-d
  "$BM" wait "${tag}-d" --exit --timeout 5000 >/dev/null || fail "($tag) double Ctrl-D did not exit"
  [ "$(count_services)" -ge 1 ] || fail "($tag) watcher exit killed broker it did not start"

  # 9. End remaining running brokers so we have ended sessions with event logs,
  #    then test `-r` picker (filter, Space preview, Esc, Enter restart) and `-c`.
  local bid
  for bid in $("$BM" list 2>/dev/null | awk '$3 == "Service" && /Running/ { print $1 }'); do
    "$BM" end "$bid" >/dev/null
  done
  [ "$(count_services)" -eq 0 ] || fail "($tag) could not stop brokers before ended-resume test"

  (cd "$wdir" && "$BM" detach --name "${tag}-r" --size "$cols" "$rows" -- "$BM" interface -r >/dev/null)
  expect "${tag}-r" 'Resume session'
  expect "${tag}-r" "${tag}-renamed"
  "$BM" send "${tag}-r" --text ' '
  expect "${tag}-r" 'Preview'
  "$BM" send "${tag}-r" --text 'renamed'
  expect "${tag}-r" "filter: renamed"
  "$BM" send "${tag}-r" -k Enter
  expect "${tag}-r" 'idle · controller'
  expect "${tag}-r" 'after reset prompt'

  # /quit ends the broker that tag-r restarted (no other client attached).
  "$BM" send "${tag}-r" '/quit' --enter
  "$BM" wait "${tag}-r" --exit --timeout 5000 >/dev/null || fail "($tag) /quit did not exit"
  [ "$(count_services)" -eq 0 ] || fail "($tag) /quit did not end restarted broker"

  # 10. `-c` continues the most recent ended session + `--model` / `--permission-mode`.
  (cd "$wdir" && "$BM" detach --name "${tag}-c" --size "$cols" "$rows" -- "$BM" interface -c --model sonnet --permission-mode plan >/dev/null)
  expect "${tag}-c" 'idle · controller'
  expect "${tag}-c" 'Model: sonnet'
  expect "${tag}-c" 'Mode: Plan'
  "$BM" send "${tag}-c" '/exit' --enter
  "$BM" wait "${tag}-c" --exit --timeout 5000 >/dev/null || fail "($tag) /exit on -c failed"
  [ "$(count_services)" -eq 0 ] || fail "($tag) /exit on -c leaked broker"
}

run_matrix 80 24
run_matrix 120 40

echo "test_interface_sessions: PASS"
