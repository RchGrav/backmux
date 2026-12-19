#!/usr/bin/env bash
# End-to-end rendering, command menu, interrupt, /clear, and Ctrl-O tests for
# `backmux interface` at both 80x24 and 120x40.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_interface_render: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
if [ ! -x "$BM" ]; then
  echo "test_interface_render: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_render_agent.py"
CAPTURE_DIR="${BACKMUX_RENDER_CAPTURE_DIR:-}"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-render-test.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_TEST_HELP_READER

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
  echo "test_interface_render: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout "${3:-10000}" >/dev/null \
    || fail "$1 never showed '$2':"$'\n'"$("$BM" screenshot "$1")"
}

SNAP_FILE="$TMP/last_snap.txt"

snap() {
  local pane="$1" name="$2"
  "$BM" screenshot "$pane" >"$SNAP_FILE"
  if [ -n "$CAPTURE_DIR" ]; then
    mkdir -p "$CAPTURE_DIR"
    cp "$SNAP_FILE" "$CAPTURE_DIR/${name}.txt"
  fi
}

end_brokers() {
  local id
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
  done
}

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"
"$BM" config set chat-name tester >/dev/null || fail "config set chat-name failed"

run_render_checks() {
  local cols="$1" rows="$2"
  local tag="${cols}x${rows}"
  local pane="ren-${tag}"

  local project="$TMP/project-$tag"
  mkdir "$project"
  cp "$FAKE" "$project/"
  mkfifo "$project/finish-interrupt" "$project/release-actions"
  (cd "$project" && "$BM" detach --name "$pane" --size "$cols" "$rows" -- "$BM" interface >/dev/null) \
    || fail "detach $pane failed"
  expect "$pane" 'idle · no agent'
  snap "$pane" "${tag}_0_start"
  grep -q 'PgUp to scroll' "$SNAP_FILE" \
    || fail "($tag) startup tip missing 'PgUp to scroll':"$'\n'"$(cat "$SNAP_FILE")"

  # Attach fake render agent.
  "$BM" send "$pane" "/agent renderfake -- python3 fake_render_agent.py" --enter \
    || fail "send /agent ($tag) failed"
  expect "$pane" 'idle · controller'

  # --- Markdown rendering + 1-blank-line block spacing ---
  "$BM" send "$pane" 'markdown' --enter || fail "send markdown ($tag) failed"
  expect "$pane" 'Done with markdown.' 12000
  expect "$pane" 'idle · controller' 6000
  "$BM" wait "$pane" --idle 300 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_1_markdown"
  python3 - "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
tag, path = sys.argv[1], sys.argv[2]
screen = pathlib.Path(path).read_text()
assert "Done with markdown." in screen, f"{tag}: missing end of markdown:\n{screen}"
# Raw syntax must NOT appear:
assert "## Build Summary" not in screen, f"{tag}: raw ## heading shown:\n{screen}"
assert "**build**" not in screen, f"{tag}: raw **bold** shown:\n{screen}"
assert "```rust" not in screen, f"{tag}: raw code fence shown:\n{screen}"
assert "|------|" not in screen, f"{tag}: raw markdown table separator shown:\n{screen}"
# Rendered forms MUST appear:
assert "fn sample_code() -> i32 {" in screen, f"{tag}: code block content missing:\n{screen}"
assert "┌" in screen and "│" in screen and "└" in screen, f"{tag}: box-drawn table missing:\n{screen}"
assert "main.c" in screen and "+10 -2" in screen, f"{tag}: table cells missing:\n{screen}"
# No 2+ consecutive blank lines inside the markdown block:
lines = screen.splitlines()
idx_done = next((i for i, l in enumerate(lines) if "Done with markdown." in l), None)
idx_rule = next((i for i, l in enumerate(lines) if l.startswith("────")), None)
assert idx_done is not None and idx_rule is not None, f"{tag}: missing done or rule:\n{screen}"
idx_prompt = next((i for i, l in enumerate(lines) if "> markdown" in l), 0)
body_lines = lines[idx_prompt:idx_done + 1]
for i in range(len(body_lines) - 1):
    assert not (body_lines[i].strip() == "" and body_lines[i + 1].strip() == ""), \
        f"{tag}: 2+ consecutive blank lines inside markdown block:\n{screen}"
PY

  # --- Live 5-line command tail + 3-line completion collapse ---
  "$BM" send "$pane" 'cmd-stream' --enter || fail "send cmd-stream ($tag) failed"
  expect "$pane" 'cmd-out-line-07' 8000
  snap "$pane" "${tag}_2a_cmd_live"
  grep -q 'cmd-out-line-07' "$SNAP_FILE" || fail "($tag) live command tail missing:\n$(cat "$SNAP_FILE")"
  expect "$pane" 'Command finished.' 10000
  expect "$pane" 'idle · controller' 6000
  "$BM" wait "$pane" --idle 300 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_2b_cmd_done"
  python3 - "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
tag, path = sys.argv[1], sys.argv[2]
screen = pathlib.Path(path).read_text()
assert "cmd-out-line-01" in screen and "cmd-out-line-03" in screen, f"{tag}: first 3 lines missing:\n{screen}"
assert "… +7 lines (Ctrl-O)" in screen, f"{tag}: completion collapse missing '… +7 lines (Ctrl-O)':\n{screen}"
# Block spacing: exactly 1 blank line between previous answer and > cmd-stream,
# and between tool block and final answer:
lines = screen.splitlines()
idx_done = next((i for i, l in enumerate(lines) if "Done with markdown." in l), None)
idx_cmd = next((i for i, l in enumerate(lines) if "> cmd-stream" in l), None)
if idx_done is not None and idx_cmd is not None:
    assert idx_cmd - idx_done == 2 and lines[idx_done + 1].strip() == "", \
        f"{tag}: expected 1 blank line after markdown before > cmd-stream (got {idx_cmd - idx_done - 1}):\n{screen}"
idx_col = next((i for i, l in enumerate(lines) if "… +7 lines (Ctrl-O)" in l), None)
idx_ans = next((i for i, l in enumerate(lines) if "Command finished." in l), None)
assert idx_col is not None and idx_ans is not None, f"{tag}: missing collapse or answer:\n{screen}"
assert idx_ans - idx_col == 2 and lines[idx_col + 1].strip() == "", \
    f"{tag}: expected exactly 1 blank line between tool collapse and answer (got {idx_ans - idx_col - 1}):\n{screen}"
PY

  # --- Inline edit diff with line numbers + Ctrl-G overflow ---
  "$BM" send "$pane" 'big-edit' --enter || fail "send big-edit ($tag) failed"
  expect "$pane" 'Big edit done.' 10000
  expect "$pane" 'idle · controller' 6000
  "$BM" wait "$pane" --idle 300 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_3_inline_diff"
  python3 - "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
tag, path = sys.argv[1], sys.argv[2]
screen = pathlib.Path(path).read_text()
assert "old_line_01 = 1" in screen, f"{tag}: inline removed diff line missing:\n{screen}"
assert "new_line_01 = 2" in screen, f"{tag}: balanced inline added diff line missing:\n{screen}"
assert "(Ctrl-G)" in screen, f"{tag}: inline diff overflow '(Ctrl-G)' missing:\n{screen}"
PY

  # --- Consecutive tool grouping + Ctrl-O full detailed transcript ---
  "$BM" send "$pane" 'many' --enter || fail "send many ($tag) failed"
  expect "$pane" 'All 30 reads complete.' 10000
  expect "$pane" 'idle · controller' 6000
  "$BM" wait "$pane" --idle 300 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_4a_grouped"
  grep -q 'Read 30 files' "$SNAP_FILE" \
    || fail "($tag) grouped read summary 'Read 30 files' missing:\n$(cat "$SNAP_FILE")"

  # Ctrl-O opens full detailed transcript on alt screen; toggling twice writes zero duplicate lines/frames to primary screen!
  local before_ctrl_o="$TMP/before_ctrl_o_${tag}.txt"
  "$BM" screenshot "$pane" >"$before_ctrl_o"
  "$BM" send "$pane" -k C-o || fail "send C-o ($tag) failed"
  expect "$pane" 'module_30.c' 5000
  snap "$pane" "${tag}_4b_ctrl_o"
  grep -q 'contents of module_30.c' "$SNAP_FILE" \
    || fail "($tag) Ctrl-O transcript missing grouped tool output:\n$(cat "$SNAP_FILE")"
  "$BM" send "$pane" -k C-o || fail "send C-o close ($tag) failed"
  "$BM" wait "$pane" --idle 250 --timeout 3000 >/dev/null || true
  "$BM" send "$pane" -k C-o || fail "send C-o 2 ($tag) failed"
  expect "$pane" 'Detailed transcript' 5000
  "$BM" send "$pane" -k Escape || fail "send Esc close 2 ($tag) failed"
  "$BM" wait "$pane" --idle 250 --timeout 3000 >/dev/null || true
  local after_ctrl_o="$TMP/after_ctrl_o_${tag}.txt"
  "$BM" screenshot "$pane" >"$after_ctrl_o"
  diff -u "$before_ctrl_o" "$after_ctrl_o" \
    || fail "($tag) Ctrl-O open/close x2 mutated primary screen"

  # --- Clean Esc interrupt on unresponsive agent ---
  "$BM" send "$pane" 'hang' --enter || fail "send hang ($tag) failed"
  expect "$pane" 'slow-job' 6000
  "$BM" send "$pane" -k Escape || fail "send Esc hang ($tag) failed"
  expect "$pane" 'stopping' 5000
  snap "$pane" "${tag}_5_interrupt"
  if grep -Fq 'Interrupted.' "$SNAP_FILE"; then
    fail "($tag) reported cancellation before the agent replied"
  fi
  # Input is immediately usable and queues a prompt while stopping (printed once when sent).
  "$BM" send "$pane" 'after-interrupt' --enter || fail "send queued prompt ($tag) failed"
  expect "$pane" 'after-interrupt (queued' 5000
  python3 - "$project/finish-interrupt" <<'PY'
import signal, sys
signal.alarm(5)
with open(sys.argv[1], "wb", buffering=0) as gate:
    gate.write(b"1")
PY
  expect "$pane" 'Interrupted.' 5000
  expect "$pane" 'Render reply to after-interrupt.' 10000
  expect "$pane" 'idle · controller' 6000
  "$BM" wait "$pane" --idle 250 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_5a_queued_once"
  python3 - "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
tag, path = sys.argv[1], sys.argv[2]
screen = pathlib.Path(path).read_text()
assert screen.count("> after-interrupt") == 1, f"{tag}: queued prompt echoed more than once:\n{screen}"
assert "Sending the queued message." not in screen, f"{tag}: noisy queued notice still shown:\n{screen}"
PY

  # --- Incoming backmux msg header, clean ~/cwd paths, and backmux_msg JSON ---
  "$BM" send "$pane" 'r2-r3' --enter || fail "send r2-r3 ($tag) failed"
  expect "$pane" 'Path and msg formatting complete.' 10000
  expect "$pane" 'idle · controller' 6000
  local broker_id
  broker_id="$("$BM" list | awk '$3 == "Service" { print $1; exit }')"
  [ -n "$broker_id" ] || fail "($tag) could not find broker id for backmux msg"
  "$BM" msg "$broker_id" "Reply with exactly: got it" >/dev/null 2>&1 \
    || fail "($tag) backmux msg failed"
  expect "$pane" 'got it' 10000
  expect "$pane" 'idle · controller' 6000
  "$BM" wait "$pane" --idle 300 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_5b_msg_paths"
  python3 - "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
tag, path = sys.argv[1], sys.argv[2]
screen = pathlib.Path(path).read_text()
# Clean sender + body, no raw [msg from ...] header, and no double blank lines
assert "Message from " in screen, f"{tag}: missing 'Message from ':\n{screen}"
assert "Reply with exactly: got it" in screen, f"{tag}: missing message body:\n{screen}"
assert "[msg from" not in screen, f"{tag}: raw [msg from header leaked:\n{screen}"
idx_msg = next((i for i, l in enumerate(screen.splitlines()) if "Reply with exactly: got it" in l), None)
idx_got = next((i for i, l in enumerate(screen.splitlines()) if l.strip() == "got it"), None)
if idx_msg is not None and idx_got is not None:
    assert idx_got - idx_msg <= 2, f"{tag}: extra blank lines after Message from:\n{screen}"
# Clean ~/... path, no ../../../ chain, no duplicate location
assert "../../../" not in screen, f"{tag}: ../../../ path leaked:\n{screen}"
assert "~/.config/backmux/backmux_msg.json" in screen, f"{tag}: clean ~ path missing:\n{screen}"
assert screen.count("~/.config/backmux/backmux_msg.json") == 1, f"{tag}: duplicated location:\n{screen}"
# Concise Message sent., no raw JSON
assert "Message sent." in screen, f"{tag}: missing 'Message sent.':\n{screen}"
assert '{"status":"sent"}' not in screen, f"{tag}: raw JSON leaked:\n{screen}"
PY

  "$BM" send "$pane" delivery --enter
  expect "$pane" 'Finished message checks'
  snap "$pane" "${tag}_5c_delivery"
  for result in 'Message delivered to the inbox.' 'Message held until the link returns' \
                'Queue position 3.' 'Use /resume abcdef012345.'; do
    grep -Fq "$result" "$SNAP_FILE" || fail "($tag) missing $result"
  done

  # Keep broker evidence while showing only the action in the interface.
  local raw='internal-output-marker|trace[.]png|backmux help run|backmux run -d|backmux_describe|build-worker'
  "$BM" send "$pane" actions --enter
  expect "$pane" 'Starting a background process'
  snap "$pane" "${tag}_actions_live"
  grep -Eq "$raw" "$SNAP_FILE" && fail "($tag) exposed internal live activity"
  printf 'done\n' >"$project/release-actions"
  expect "$pane" 'Action checks finished.'
  expect "$pane" 'idle · controller'
  for phase in done details; do
    if [ "$phase" = details ]; then
      "$BM" send "$pane" -k C-o
      expect "$pane" 'Detailed transcript'
    fi
    snap "$pane" "${tag}_actions_$phase"
    grep -Eq "$raw" "$SNAP_FILE" && fail "($tag) exposed internal tool details in $phase"
    for text in 'Viewed the terminal' 'Started a background process' 'Review the agent'; do
      grep -Fq "$text" "$SNAP_FILE" || fail "($tag) $phase missing $text: $(cat "$SNAP_FILE")"
    done
  done
  "$BM" send "$pane" -k Escape
  expect "$pane" 'idle · controller'
  grep -q 'internal-output-marker' "$XDG_STATE_HOME/backmux/logs/$broker_id.acp."* \
    || fail "($tag) original operation missing from broker history"

  # --- Prefix-only / and . menus, collisions, dot plain text ---
  # /mo must NOT match /purge (whose description contains "Remove").
  "$BM" send "$pane" --text '/mo' || fail "send /mo ($tag) failed"
  expect "$pane" '/monitor' 4000
  snap "$pane" "${tag}_6a_prefix_only"
  grep -q '/purge' "$SNAP_FILE" && fail "($tag) /mo matched /purge via description:\n$(cat "$SNAP_FILE")"
  grep -q 'renderfake:' "$SNAP_FILE" && fail "($tag) old harness:cmd prefix still shown:\n$(cat "$SNAP_FILE")"
  "$BM" send "$pane" -k C-u || true

  # /help collision: Enter opens interface help. Down selects the harness entry.
  "$BM" send "$pane" --text '/help' || fail "send /help ($tag) failed"
  expect "$pane" 'Agent help command' 4000
  snap "$pane" "${tag}_6b_help_collision"
  grep -q '\[Backmux\]' "$SNAP_FILE" || fail "($tag) [Backmux] source label truncated:\n$(cat "$SNAP_FILE")"
  "$BM" send "$pane" --enter || fail "send Enter on /help ($tag) failed"
  expect "$pane" 'Interface help' 6000
  expect "$pane" 'idle · controller' 5000

  # Down and Enter send /help to the attached agent.
  "$BM" send "$pane" --text '/help' || fail "send /help 2 ($tag) failed"
  expect "$pane" 'Agent help command' 4000
  "$BM" send "$pane" -k Down --enter || fail "send Down+Enter on /help ($tag) failed"
  expect "$pane" 'Render reply to /help.' 5000

  # /review runs agent's /review directly (no /renderfake:review).
  "$BM" send "$pane" '/review src/a.c' --enter || fail "send /review ($tag) failed"
  expect "$pane" 'Render reply to /review src/a.c.' 6000
  expect "$pane" 'idle · controller' 5000

  # . opens Backmux-only menu; Esc closes keeping input; .help runs Backmux help; .ps runs ps.
  "$BM" send "$pane" --text '.' || fail "send . ($tag) failed"
  expect "$pane" 'Backmux commands' 4000
  snap "$pane" "${tag}_6c_dot_menu"
  grep -q 'Agent help command' "$SNAP_FILE" \
    && fail "($tag) . menu leaked agent command:\n$(cat "$SNAP_FILE")"
  "$BM" send "$pane" -k Escape || fail "send Esc on . menu ($tag) failed"
  "$BM" wait "$pane" --idle 200 --timeout 2000 >/dev/null || true
  "$BM" screenshot "$pane" | grep -q '^> \.' || fail "($tag) Esc on . menu cleared input"
  "$BM" send "$pane" -k C-u || true

  "$BM" send "$pane" '.ps' --enter || fail "send .ps ($tag) failed"
  expect "$pane" 'BACKMUX ID' 6000
  snap "$pane" "${tag}_6d_dot_ps"
  grep -Eq 'BACKMUX ID.*STATUS' "$SNAP_FILE" \
    || fail "($tag) .ps header wrapped STATUS onto a second line:\n$(cat "$SNAP_FILE")"

  # Plain text starting with '.' that is NOT a Backmux command reaches the agent unchanged.
  "$BM" send "$pane" './configure fails' --enter || fail "send ./configure ($tag) failed"
  expect "$pane" 'Render reply to ./configure fails.' 6000
  "$BM" send "$pane" '.env is missing' --enter || fail "send .env ($tag) failed"
  expect "$pane" 'Render reply to .env is missing.' 6000

  # --- ! command output preserves consecutive blank lines ---
  "$BM" send "$pane" "!printf 'blk_a\n\n\nblk_b\n'" --enter || fail "send !printf ($tag) failed"
  expect "$pane" 'blk_b' 6000
  "$BM" wait "$pane" --idle 250 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_6e_bang_blanks"
  python3 - "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
tag, path = sys.argv[1], sys.argv[2]
lines = pathlib.Path(path).read_text().splitlines()
ia = next((i for i, l in enumerate(lines) if l.strip() == "blk_a"), None)
ib = next((i for i, l in enumerate(lines) if l.strip() == "blk_b"), None)
assert ia is not None and ib is not None and ib - ia == 3, \
    f"{tag}: expected 2 blank lines preserved between blk_a and blk_b:\n" + "\n".join(lines)
PY

  # --- ps with COLUMNS=80 shrinks COMMAND/NAMES with closing quote and keeps fixed columns ---
  ps80="$(COLUMNS=80 "$BM" ps)"
  python3 - "$tag" "$ps80" <<'PY'
import sys
tag, out = sys.argv[1], sys.argv[2]
lines = out.splitlines()
assert len(lines) >= 2, f"{tag}: expected ps rows:\n{out}"
hdr = lines[0]
for col in ("BACKMUX ID", "TYPE", "COMMAND", "CREATED", "STATUS", "PORTS", "NAMES"):
    assert col in hdr, f"{tag}: short fixed column {col!r} truncated:\n{out}"
assert '..."' in out, f"{tag}: expected truncated COMMAND to preserve closing quote:\n{out}"
PY

  # --- /clear starts a fresh ACP session with the same agent ---
  "$BM" send "$pane" 'which-session' --enter || fail "send which-session 1 ($tag) failed"
  expect "$pane" 'Active session: render-session-1' 6000
  "$BM" send "$pane" '/clear' --enter || fail "send /clear ($tag) failed"
  expect "$pane" 'Started a new session' 6000
  expect "$pane" 'idle · controller' 5000
  "$BM" send "$pane" 'which-session' --enter || fail "send which-session 2 ($tag) failed"
  expect "$pane" 'Active session: render-session-2' 6000
  snap "$pane" "${tag}_7_after_clear"

  "$BM" send "$pane" '/exit' --enter || true
  "$BM" wait "$pane" --exit --timeout 4000 >/dev/null || true
  end_brokers
}

run_render_checks 80 24
run_render_checks 120 40

echo "test_interface_render: PASS"
