#!/usr/bin/env bash
# Integration tests for `backmux interface` session lifecycle & launch options
# at both 80x24 and 120x40: fresh launch, -c/-r//resume//continue picker &
# restart, positional query, -n//rename + OSC 0 + .acp.name 0600, /exit broker
# ownership, Ctrl-C 3-state, Ctrl-D 2-state, /new & /reset, --model,
# --permission-mode, --add-dir (Linux + macOS sandbox), and -p/--print.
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
OTHER="$TMP/other_work"
EXTRA="$TMP/extra_dir"
mkdir -p "$WORK" "$OTHER" "$EXTRA" "$TMP/bin"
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

file_mode() {
  python3 -c 'import os,sys; print(oct(os.stat(sys.argv[1]).st_mode & 0o777))' "$1"
}

"$BM" config set wizard done >/dev/null
"$BM" config set chat-name tester >/dev/null
"$BM" config set default-agent antigravity-acp >/dev/null

# 1. --add-dir validation rejects nonexistent paths, /, $HOME, parent of $HOME,
#    store/config ancestors (~/.local, ~/.local/state, ~/.config, $XDG_CONFIG_HOME), and store.
mkdir -p "$XDG_STATE_HOME/backmux" "$HOME/.config" "$TMP/xdg-cfg"
for bad in "$TMP/does-not-exist" "/" "$(dirname "$HOME")" "$HOME" "$HOME/.local" "$XDG_STATE_HOME" "$XDG_STATE_HOME/backmux" "$HOME/.config"; do
  if "$BM" interface --add-dir "$bad" -p "hi" 2>"$TMP/adddir.err"; then
    fail "--add-dir accepted forbidden/missing path: $bad"
  fi
  grep -qi 'add-dir' "$TMP/adddir.err" || fail "missing --add-dir error for $bad: $(cat "$TMP/adddir.err")"
done
if XDG_CONFIG_HOME="$TMP/xdg-cfg" "$BM" interface --add-dir "$TMP/xdg-cfg" -p "hi" 2>"$TMP/adddir_xdg.err"; then
  fail "--add-dir accepted custom XDG_CONFIG_HOME"
fi
grep -qi 'add-dir' "$TMP/adddir_xdg.err" || fail "missing --add-dir error for XDG_CONFIG_HOME: $(cat "$TMP/adddir_xdg.err")"

# 2. Non-interactive -p / --print with </dev/null (no stdin spin), text & json,
#    strict --model/--permission-mode refusal, JSON control chars, and permission refusal.
(
  cd "$WORK"
  out_txt="$("$BM" interface -p --output-format text --model sonnet --permission-mode plan --add-dir "$EXTRA" "print text check" </dev/null 2>"$TMP/p_txt.err")" \
    || fail "-p text failed: $(cat "$TMP/p_txt.err")"
  grep -q 'Fake reply to print text check.' <<<"$out_txt" ||
    fail "-p text output mismatch: $out_txt (err: $(cat "$TMP/p_txt.err"))"

  out_json="$("$BM" interface -p --output-format json -n print-json-sess $'print json\tctrl' </dev/null 2>"$TMP/p_json.err")" \
    || fail "-p json failed: $(cat "$TMP/p_json.err")"
  python3 - "$out_json" <<'PY' || fail "-p json output invalid: $out_json"
import json, sys
d = json.loads(sys.argv[1])
assert d.get("session_id"), d
assert d.get("broker_id"), d
assert "Fake reply to print json" in d.get("result", ""), d
assert d.get("stop_reason") == "end_turn", d
PY

  if "$BM" interface -p --model no-such-model "should fail" </dev/null 2>"$TMP/p_badm.err"; then
    fail "-p accepted unknown --model"
  fi
  grep -qi 'unknown model' "$TMP/p_badm.err" || fail "unexpected --model error: $(cat "$TMP/p_badm.err")"

  if "$BM" interface -p --permission-mode no-such-mode "should fail" </dev/null 2>"$TMP/p_badpm.err"; then
    fail "-p accepted unknown --permission-mode"
  fi
  grep -qi 'unknown permission mode' "$TMP/p_badpm.err" || fail "unexpected --permission-mode error: $(cat "$TMP/p_badpm.err")"

  # Permission request in -p mode under an `ask` policy must refuse, print to stderr, and exit nonzero.
  mkdir -p "$HOME/.config/backmux/policies"
  chmod 700 "$HOME/.config/backmux/policies"
  printf 'sandbox on\nnetwork none\npermission execute ask\n' >"$HOME/.config/backmux/policies/default.txt"
  chmod 600 "$HOME/.config/backmux/policies/default.txt"
  if "$BM" interface -p "tools" </dev/null 2>"$TMP/p_perm.err"; then
    fail "-p exited 0 despite refused permission request"
  fi
  grep -qi 'permission request refused' "$TMP/p_perm.err" ||
    fail "-p permission refusal missing stderr notice: $(cat "$TMP/p_perm.err")"
  rm -f "$HOME/.config/backmux/policies/default.txt"
)
[ "$(count_services)" -eq 0 ] || fail "-p leaked a running broker: $("$BM" list)"

# 3. Verify --add-dir is writable inside the sandbox AND the store canary stays hidden.
printf 'TOP_SECRET_STORE_CANARY\n' >"$XDG_STATE_HOME/backmux/canary.txt"
mkdir -p "$TMP/bin_adddir"
cat >"$TMP/bin_adddir/agy" <<'EOF'
#!/usr/bin/env python3
import json, os, sys
if len(sys.argv) < 2 or sys.argv[1] != "acp":
    sys.exit(2)
for line in sys.stdin:
    msg = json.loads(line)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":True},"agentInfo":{"name":"adddir","version":"1"},"authMethods":[]}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"sessionId":"s1"}}), flush=True)
    elif m == "session/prompt":
        spec = msg["params"]["prompt"][-1]["text"].split("WRITE:", 1)[-1].strip()
        extra_dir, canary = spec.split("|", 1)
        with open(os.path.join(extra_dir, "ok.txt"), "w") as f:
            f.write("sandbox-add-dir-ok\n")
        try:
            open(canary).read()
            txt = "CANARY_LEAKED"
        except OSError:
            txt = "WROTE_OK_CANARY_HIDDEN"
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":txt}}}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"end_turn"}}), flush=True)
EOF
chmod +x "$TMP/bin_adddir/agy"
(
  cd "$WORK"
  out_ad="$(PATH="$TMP/bin_adddir:$PATH" "$BM" interface -p --add-dir "$EXTRA" "WRITE:$EXTRA|$XDG_STATE_HOME/backmux/canary.txt" </dev/null 2>"$TMP/ad_p.err")" \
    || fail "interface -p --add-dir failed: $(cat "$TMP/ad_p.err")"
  grep -q 'WROTE_OK_CANARY_HIDDEN' <<<"$out_ad" || fail "unexpected --add-dir/sandbox reply: $out_ad"
)
grep -q 'sandbox-add-dir-ok' "$EXTRA/ok.txt" || fail "--add-dir file was not written inside sandbox"

# Run interactive matrix at both 80x24 and 120x40.
run_matrix() {
  local cols="$1" rows="$2" tag="s${1}x${2}"
  local wdir="$TMP/work_${tag}"
  mkdir -p "$wdir"

  # 4. Fresh session on launch: two opens in same folder get 2 distinct brokers;
  #    -n sets record alias, .acp.name (mode 0600), and OSC 0 title.
  (cd "$wdir" && "$BM" detach --name "${tag}-a" --size "$cols" "$rows" -- "$BM" interface -n "${tag}-alpha" >/dev/null)
  expect "${tag}-a" 'Agent access'
  "$BM" send "${tag}-a" -k Enter >/dev/null
  expect "${tag}-a" 'idle · controller'
  "$BM" list | grep -q "${tag}-alpha" || fail "($tag) -n did not set record alias"
  alpha_id="$("$BM" list | awk -v n="${tag}-alpha" '$NF == n { print $1; exit }')"
  [ -n "$alpha_id" ] || fail "($tag) could not find broker ID for ${tag}-alpha"
  [ "$(file_mode "$XDG_STATE_HOME/backmux/logs/${alpha_id}.acp.name")" = "0o600" ] ||
    fail "($tag) .acp.name mode is not 0600"
  "$BM" logs "${tag}-a" | grep -q $'\033]0;'"${tag}-alpha"$'\007' ||
    fail "($tag) OSC 0 title missing for -n"

  (cd "$wdir" && "$BM" detach --name "${tag}-b" --size "$cols" "$rows" -- "$BM" interface "initial query ${tag}" >/dev/null)
  expect "${tag}-b" 'Agent access'
  "$BM" send "${tag}-b" -k Enter >/dev/null
  expect "${tag}-b" 'idle · controller'
  expect "${tag}-b" "Fake reply to initial query ${tag}."
  [ "$(count_services)" -ge 2 ] || fail "($tag) second launch did not start a fresh broker: $("$BM" list)"

  # -p -c against a running session must refuse and exit nonzero.
  if (cd "$wdir" && "$BM" interface -p -c "must refuse" </dev/null 2>"$TMP/p_run_${tag}.err"); then
    fail "($tag) -p -c succeeded against a running session"
  fi
  grep -qi 'running session' "$TMP/p_run_${tag}.err" ||
    fail "($tag) unexpected -p -c running error: $(cat "$TMP/p_run_${tag}.err")"

  # 5. /rename sanitizes bidi/control chars; re-selecting own session stays controller.
  "$BM" send "${tag}-a" '/rename' --enter
  expect "${tag}-a" "Current session name: ${tag}-alpha"
  "$BM" send "${tag}-a" $'/rename '"${tag}"$'-ren\xe2\x80\xaeamed' --enter
  expect "${tag}-a" "Renamed session to ${tag}-renamed."
  "$BM" send "${tag}-a" "/resume ${tag}-renamed" --enter
  expect "${tag}-a" 'Already attached to this session.'
  "$BM" send "${tag}-a" "first prompt on alpha" --enter
  expect "${tag}-a" "Fake reply to first prompt on alpha."

  # 6. /new and /reset aliases for /clear.
  "$BM" send "${tag}-a" '/new' --enter
  expect "${tag}-a" 'Started a new session'
  "$BM" send "${tag}-a" '/reset' --enter
  expect "${tag}-a" 'Started a new session'
  "$BM" send "${tag}-a" "after reset prompt" --enter
  expect "${tag}-a" "Fake reply to after reset prompt."

  # 7. Ctrl-C 3-state: interrupt running turn, clear input, double-press exits & ends own broker.
  "$BM" send "${tag}-b" "slow question" --enter
  expect "${tag}-b" 'running · controller'
  "$BM" send "${tag}-b" -k C-c
  expect "${tag}-b" 'Interrupted.'
  expect "${tag}-b" 'idle · controller'
  "$BM" send "${tag}-b" --text "draft text"
  expect "${tag}-b" '> draft text'
  "$BM" send "${tag}-b" -k C-c
  "$BM" wait "${tag}-b" --idle 200 --timeout 2000 >/dev/null
  if "$BM" peek "${tag}-b" | grep -q '> draft text'; then
    fail "($tag) Ctrl-C did not clear input"
  fi
  "$BM" send "${tag}-b" -k C-c
  expect "${tag}-b" 'Press Ctrl-C again to exit'
  "$BM" send "${tag}-b" -k C-c
  "$BM" wait "${tag}-b" --exit --timeout 5000 >/dev/null || fail "($tag) second Ctrl-C did not exit"
  "$BM" info "${tag}-b" | grep -q 'exited (exit 0)' || fail "($tag) Ctrl-C exit not 0"

  # 8. Ctrl-D 2-state: forward-delete with text, double-press in one send within 800ms exits.
  (cd "$wdir" && "$BM" detach --name "${tag}-d" --size "$cols" "$rows" -- "$BM" interface -r "${tag}-renamed" >/dev/null)
  expect "${tag}-d" 'This pane is watching'
  "$BM" send "${tag}-d" --text "ab" -k Left -k C-d
  expect "${tag}-d" '> a'
  if "$BM" peek "${tag}-d" | grep -q '> ab'; then
    fail "($tag) Ctrl-D did not forward-delete 'b'"
  fi
  "$BM" send "${tag}-d" -k C-u

  # 9. /exit on owner while another client (tag-d) is attached keeps broker alive!
  "$BM" send "${tag}-a" '/exit' --enter
  "$BM" wait "${tag}-a" --exit --timeout 5000 >/dev/null || fail "($tag) /exit did not exit tag-a"
  "$BM" logs "${tag}-a" | grep -q 'kept running for another attached client' ||
    fail "($tag) /exit did not print kept-running notice: $("$BM" logs "${tag}-a")"
  [ "$(count_services)" -ge 1 ] || fail "($tag) /exit killed broker despite attached watcher"

  # Watcher exiting via double Ctrl-D (sent together) does NOT kill the broker it did not start.
  "$BM" send "${tag}-d" -k C-d
  expect "${tag}-d" 'Press Ctrl-D again to exit'
  "$BM" send "${tag}-d" -k C-d -k C-d
  "$BM" wait "${tag}-d" --exit --timeout 5000 >/dev/null || fail "($tag) double Ctrl-D did not exit"
  [ "$(count_services)" -ge 1 ] || fail "($tag) watcher exit killed broker it did not start"

  # 10. End running brokers, then test strict folder scoping, ambiguous name
  #     refusal, /continue, and picker (j/k movement, Space, Esc, filter, Enter).
  local bid
  for bid in $("$BM" list 2>/dev/null | awk '$3 == "Service" && /Running/ { print $1 }'); do
    "$BM" end "$bid" >/dev/null
  done
  [ "$(count_services)" -eq 0 ] || fail "($tag) could not stop brokers before ended-resume test"

  # Ambiguous session names in the same folder must be refused.
  (cd "$wdir" && "$BM" interface -p -n "${tag}-dup" "dup one" </dev/null >/dev/null) || fail "($tag) dup 1 failed"
  (cd "$wdir" && "$BM" interface -p -n "${tag}-dup" "dup two" </dev/null >/dev/null) || fail "($tag) dup 2 failed"
  if (cd "$wdir" && "$BM" interface -p -r "${tag}-dup" "ambig" </dev/null 2>"$TMP/ambig_${tag}.err"); then
    fail "($tag) -r silently picked one of two ambiguous sessions"
  fi
  grep -qi 'ambiguous' "$TMP/ambig_${tag}.err" ||
    fail "($tag) unexpected ambiguity error: $(cat "$TMP/ambig_${tag}.err")"

  # Other folder must NOT see wdir's sessions.
  if (cd "$OTHER" && "$BM" interface -p -r "${tag}-renamed" "no leak" </dev/null 2>"$TMP/other_${tag}.err"); then
    fail "($tag) -r resumed a session from another folder"
  fi
  grep -qi 'no session found' "$TMP/other_${tag}.err" ||
    fail "($tag) unexpected other-folder error: $(cat "$TMP/other_${tag}.err")"

  (cd "$wdir" && "$BM" detach --name "${tag}-r" --size "$cols" "$rows" -- "$BM" interface -r >/dev/null)
  expect "${tag}-r" 'Resume session'
  expect "${tag}-r" "▸ ${tag}-dup"
  expect "${tag}-r" "${tag}-renamed"
  "$BM" send "${tag}-r" --text 'jj'
  expect "${tag}-r" "▸ ${tag}-renamed"
  "$BM" send "${tag}-r" --text 'kk'
  expect "${tag}-r" "▸ ${tag}-dup"
  "$BM" send "${tag}-r" --text ' '
  expect "${tag}-r" 'Preview'
  "$BM" send "${tag}-r" -k Escape
  expect "${tag}-r" 'idle · no agent'
  # Re-open via /continue, filter, and resume.
  "$BM" send "${tag}-r" '/continue' --enter
  expect "${tag}-r" 'Resume session'
  "$BM" send "${tag}-r" --text 'renamed'
  expect "${tag}-r" 'filter: renamed'
  "$BM" send "${tag}-r" -k Enter
  expect "${tag}-r" 'idle · controller'
  expect "${tag}-r" 'after reset prompt'

  "$BM" send "${tag}-r" '/quit' --enter
  "$BM" wait "${tag}-r" --exit --timeout 5000 >/dev/null || fail "($tag) /quit did not exit"
  [ "$(count_services)" -eq 0 ] || fail "($tag) /quit did not end restarted broker"

  # 11. `-c` continues the most recent ended session + `--model` / `--permission-mode`.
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
