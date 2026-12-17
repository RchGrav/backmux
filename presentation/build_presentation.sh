#!/usr/bin/env bash
# Build the 6-chapter offline Backmux HTML presentation from real recordings
# captured with the installed Backmux binary in an isolated temporary HOME.
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
OUT_DIR="$ROOT/presentation"
BM="${BACKMUX_BIN:-$(command -v backmux)}"

if [ ! -x "$BM" ]; then
  echo "build_presentation: backmux binary not found: $BM" >&2
  exit 1
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-pres.XXXXXX")"
mkdir -p "$TMP/home" "$TMP/run" "$TMP/work" "$TMP/clips" "$TMP/exports"
export HOME="$TMP/home"
export XDG_STATE_HOME="$TMP/home/.local/state"
export XDG_CONFIG_HOME="$TMP/home/.config"
export XDG_RUNTIME_DIR="$TMP/run"
export BACKMUX_BIN="$BM"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT BACKMUX_ROLE

cleanup() {
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

"$BM" config set wizard skipped >/dev/null

# Helper: extract the primary .th5 file for a named process record.
copy_proc_th5() {
  local name="$1" dest="$2" id src
  id=$("$BM" info "$name" | awk '/^id:/ {print $2; exit}')
  src="$XDG_STATE_HOME/backmux/$id.th5"
  if [ ! -s "$src" ]; then
    echo "build_presentation: missing .th5 for $name ($src)" >&2
    exit 1
  fi
  cp "$src" "$dest"
}

# Helper: wait for a process to exit and verify exit status 0.
wait_exit_ok() {
  local name="$1" timeout="$2" rc
  rc=$("$BM" wait "$name" --exit --timeout "$timeout")
  if [ "$rc" != "0" ]; then
    echo "build_presentation: $name exited with $rc (expected 0)" >&2
    exit 1
  fi
}

echo "[1/6] Recording Scene 1: Opening ANSI Backmux + verified bullets (80x26)..."
"$BM" detach --size 80 26 --name s1_opening -- \
  python3 "$OUT_DIR/scenes_opening_editor.py" opening >/dev/null
wait_exit_ok s1_opening 20000
copy_proc_th5 s1_opening "$TMP/clips/scene1_opening.th5"

echo "[2/6] Recording Scene 2: Split pane nano + live output + CRT-on FX + Record Manager editor (116x32)..."
"$BM" config set fx on >/dev/null
"$BM" detach --size 116 32 --name app_demo -- \
  sh -c 'echo "APP-DEMO-LIVE: ready for editor inspection"; exec cat' >/dev/null
"$BM" wait app_demo --match "APP-DEMO-LIVE" --timeout 5000 >/dev/null

rm -f "$XDG_STATE_HOME"/backmux/compositor-*.th5
"$BM" detach --size 116 32 --name s2_mux -- "$BM" shell /bin/sh >/dev/null
"$BM" wait s2_mux --match "Records" --timeout 8000 >/dev/null
# Cycle GUI -> full (with FX) so native crt-on pane attach is captured.
"$BM" send s2_mux -k C-Space R
"$BM" wait s2_mux --match "Compositor capture: GUI" --timeout 5000 >/dev/null
"$BM" send s2_mux -k C-Space R
"$BM" wait s2_mux --match "Compositor capture: full" --timeout 5000 >/dev/null
sleep 0.25

# Pane 1A (left): write and save hello.py in GNU nano, keeping the code visible on screen.
"$BM" send s2_mux "cd '$TMP/work' && nano hello.py" -k Enter
"$BM" wait s2_mux --match "GNU nano" --timeout 6000 >/dev/null
sleep 0.3
"$BM" send s2_mux --text 'nums = [n * n for n in range(1, 7)]' -k Enter
"$BM" send s2_mux --text 'print("BACKMUX_RUN_OK squares=", nums, "sum=", sum(nums))' -k Enter
sleep 0.25
"$BM" send s2_mux -k C-o
sleep 0.2
"$BM" send s2_mux -k Enter
sleep 0.35

# Split into Pane 1B (right, triggers native crt-on FX) while nano stays visible on the left!
"$BM" send s2_mux -k C-Space -k Enter
sleep 1.85
"$BM" send s2_mux "cd '$TMP/work' && python3 hello.py" -k Enter
# Wait for computed runtime output ("sum= 91"), which never appears in hello.py source text.
"$BM" wait s2_mux --match "sum= 91" --timeout 6000 >/dev/null
sleep 0.45
"$BM" send s2_mux "'$BM' list" -k Enter
"$BM" wait s2_mux --match "app_demo" --timeout 6000 >/dev/null
sleep 0.55

# Open Record Manager separately and inspect the live-validated process record editor page.
"$BM" send s2_mux -k C-Space r
"$BM" wait s2_mux --match "Record Manager" --timeout 6000 >/dev/null
sleep 0.35
"$BM" send s2_mux / app_demo -k Enter e
"$BM" wait s2_mux --match "Edit process record: app_demo" --timeout 6000 >/dev/null
sleep 0.4
# Trigger live validation on Working folder with a nonexistent path.
"$BM" send s2_mux -k Down -k Down -k Down -k Down --text "/no/such/folder"
"$BM" wait s2_mux --match "! not a folder:" --timeout 5000 >/dev/null
sleep 0.7
"$BM" send s2_mux -k C-u -k Escape
"$BM" wait s2_mux --match "Record Manager" --timeout 5000 >/dev/null
"$BM" send s2_mux -k Escape
sleep 0.25
# From full mode, one Ctrl-Space R switches cleanly to off.
"$BM" send s2_mux -k C-Space R
"$BM" wait s2_mux --match "Compositor capture: off" --timeout 5000 >/dev/null
sleep 0.25
"$BM" end s2_mux app_demo >/dev/null 2>&1 || true
"$BM" wait s2_mux --exit --timeout 5000 >/dev/null 2>&1 || true
"$BM" config set fx off >/dev/null

S2_TH5="$(ls -t "$XDG_STATE_HOME"/backmux/compositor-*.th5 | head -n1)"
cp "$S2_TH5" "$TMP/clips/scene2_write_run.th5"
rm -f "$XDG_STATE_HOME"/backmux/compositor-*.th5

echo "[3/6] Recording Scene 3: Agentic workflows, ACP & MCP orchestration (116x32)..."
"$BM" detach --size 116 32 --name s3_agents -- \
  python3 "$OUT_DIR/scenes_agent_script.py" scene3 >/dev/null
wait_exit_ok s3_agents 40000
copy_proc_th5 s3_agents "$TMP/clips/scene3_agents.th5"

echo "[4/6] Recording Scene 4: Scripting & programmatic MCP automation (116x32)..."
"$BM" detach --size 116 32 --name s4_scripting -- \
  python3 "$OUT_DIR/scenes_agent_script.py" scene4 >/dev/null
wait_exit_ok s4_scripting 40000
copy_proc_th5 s4_scripting "$TMP/clips/scene4_scripting.th5"

echo "[5/6] Recording Scene 5: Remote systems via local loopback peer (80x26)..."
"$BM" detach --size 80 26 --name s5_remote -- \
  python3 "$OUT_DIR/scenes_agent_script.py" scene5 >/dev/null
wait_exit_ok s5_remote 40000
copy_proc_th5 s5_remote "$TMP/clips/scene5_remote.th5"

echo "[6/6] Recording Scene 6: Record Manager Clip Selection, HTML Chapters & Save Export (132x30, ultrawide 21:9)..."
# Create a compact finished recording for Record Manager to export interactively.
"$BM" detach --size 80 24 --name clip_sample -- \
  sh -c 'for i in 1 2 3 4; do printf "[EVENT %02d] format6_frame ready status=verified\n" "$i"; sleep 0.1; done' >/dev/null
wait_exit_ok clip_sample 10000

rm -f "$XDG_STATE_HOME"/backmux/compositor-*.th5
"$BM" detach --size 132 30 --name s6_mux -- "$BM" shell /bin/sh >/dev/null
"$BM" wait s6_mux --match "Records" --timeout 8000 >/dev/null
"$BM" send s6_mux -k C-Space R
"$BM" wait s6_mux --match "Compositor capture: GUI" --timeout 5000 >/dev/null
sleep 0.25

# Emit searchable lines and demonstrate free mouse motion + real Record Manager export editor.
"$BM" send s6_mux "printf '== FORMAT 6 RECORDING & TUI CHAPTER EXPORT ==\n[EVENT 04] ready for Record Manager export\n'" -k Enter
"$BM" wait s6_mux --match "EVENT 04" --timeout 6000 >/dev/null
sleep 0.35
"$BM" send s6_mux --mouse move,10,6 --mouse move,28,8 --mouse move,48,10
sleep 0.2

# Open Record Manager -> Ended tab (Tab) -> select clip_sample -> Clip Selection -> HTML Chapters -> Save Export -> Export complete.
"$BM" send s6_mux -k C-Space r
"$BM" wait s6_mux --match "Record Manager" --timeout 6000 >/dev/null
sleep 0.35
"$BM" send s6_mux -k Tab
sleep 0.35
"$BM" send s6_mux / clip_sample -k Enter
sleep 0.35
"$BM" send s6_mux x
"$BM" wait s6_mux --match "Clip Selection" --timeout 6000 >/dev/null
sleep 0.55
"$BM" send s6_mux a
"$BM" wait s6_mux --match "HTML Chapters" --timeout 6000 >/dev/null
sleep 0.55
"$BM" send s6_mux -k Enter
"$BM" wait s6_mux --match "Save Export" --timeout 6000 >/dev/null
sleep 0.6
"$BM" send s6_mux --text "$TMP/exports/demo-chapter" -k Enter
"$BM" wait s6_mux --match "Export complete" --timeout 15000 >/dev/null
sleep 0.75
"$BM" send s6_mux -k Enter
sleep 0.25
# First Escape clears the /clip_sample filter; second Escape closes Record Manager.
"$BM" send s6_mux -k Escape
sleep 0.25
"$BM" send s6_mux -k Escape
sleep 0.3
"$BM" send s6_mux "test -s '$TMP/exports/demo-chapter.html' && ls -lh '$TMP/exports/demo-chapter.html' && printf '[EXPORT-%s] Offline HTML verified\n' READY" -k Enter
"$BM" wait s6_mux --match "[EXPORT-READY]" --timeout 6000 >/dev/null
sleep 0.65

# From GUI mode, cycle GUI -> full -> off (2 toggles) so chunks flush cleanly.
"$BM" send s6_mux -k C-Space R
"$BM" wait s6_mux --match "Compositor capture: full" --timeout 5000 >/dev/null
"$BM" send s6_mux -k C-Space R
"$BM" wait s6_mux --match "Compositor capture: off" --timeout 5000 >/dev/null
sleep 0.25
"$BM" end s6_mux >/dev/null 2>&1 || true
"$BM" wait s6_mux --exit --timeout 5000 >/dev/null 2>&1 || true

S6_TH5="$(ls -t "$XDG_STATE_HOME"/backmux/compositor-*.th5 | head -n1)"
cp "$S6_TH5" "$TMP/clips/scene6_recording.th5"

echo "[Export] Probing segmented chapter headers and generating aligned presentation.json..."
cat > "$TMP/pres_init.json" <<'JSON'
{
  "autoplay": false,
  "controlVisibility": "on-complete",
  "actions": [
    {"at": 0, "action": "scene", "view": "classic", "angle": -14, "tilt": 4, "zoom": 0, "duration": 0},
    {"at": 0, "action": "crt-power-on", "profile": "classic", "duration": 2.0},
    {"at": 2.0, "action": "play"}
  ]
}
JSON

rm -f "$TMP/probe.html"
"$BM" manager export s1_opening html "$TMP/probe.html" \
  --views all --no-crt --no-autoplay --controls all \
  --presentation "$TMP/pres_init.json" \
  --screen "$TMP/clips/scene1_opening.th5" "1. Backmux Platform" \
  --screen "$TMP/clips/scene2_write_run.th5" "2. Write, Run & Editor Pages" \
  --screen "$TMP/clips/scene3_agents.th5" "3. Agents, ACP & MCP" \
  --screen "$TMP/clips/scene4_scripting.th5" "4. Scripting & Automation" \
  --screen "$TMP/clips/scene5_remote.th5" "5. Remote Systems" \
  --screen "$TMP/clips/scene6_recording.th5" "6. Recording & Offline Export" >/dev/null

# Parse segmented <script type="application/json" data-th-head data-th-seg="i"> headers
# matching crates/libth/web/timeline.js:3-10, and offset all cues by the 2.0s CRT warm-up.
python3 - "$TMP/probe.html" "$OUT_DIR/presentation.json" <<'PY'
import json, re, sys
from pathlib import Path

html = Path(sys.argv[1]).read_text(encoding="utf-8")
heads = [
    json.loads(m.group(1))
    for m in re.finditer(r'<script[^>]*\bdata-th-head\b[^>]*>([^<]*)</script>', html)
]
assert len(heads) == 6, f"expected 6 segmented data-th-head blocks, got {len(heads)}"

durs = [max(0.0, float(h["to"]) - float(h["from"])) for h in heads]
starts = []
acc = 0.0
for d in durs:
    starts.append(round(acc, 3))
    acc += d

print("Measured chapter durations (s):", [round(d, 2) for d in durs], "total:", round(acc, 2))
assert all(d > 0.2 for d in durs), f"unexpectedly short chapter: {durs}"

# Playback starts at presentation t = DELAY (2.0s) after crt-power-on completes.
DELAY = 2.0
t = [round(s + DELAY, 3) for s in starts]
total_end = round(acc + DELAY, 3)

# Display pairing matched to each recording's dimensions:
#   Ch 0 (80x26,  ~4:3)  -> classic 4:3 CRT with 2.0s crt-power-on warm-up
#   Ch 1 (116x32, ~16:9) -> wide 16:9 workstation CRT (split nano + live output + Record Manager editor)
#   Ch 2 (116x32, ~16:9) -> lcd ark 16:9 curved monitor (Agents, ACP & MCP)
#   Ch 3 (116x32, ~16:9) -> terminal plain crisp view (External Python MCP scripting)
#   Ch 4 (80x26,  ~4:3)  -> studio 4:3 CRT (Remote loopback peer)
#   Ch 5 (132x30, ~21:9) -> lcd wide34 21:9 ultrawide curved monitor (Record Manager TUI export) + handoff
d5 = durs[5]
search_at = round(t[5] + min(max(1.2, d5 * 0.45), max(1.3, d5 - 1.8)), 2)
handoff_at = round(max(t[5] + 0.5, total_end - 0.25), 2)

pres = {
    "autoplay": False,
    "controlVisibility": "on-complete",
    "actions": [
        {"at": 0, "action": "scene", "view": "classic", "angle": -16, "tilt": 4, "zoom": 0, "duration": 0},
        {"at": 0, "action": "crt-power-on", "profile": "classic", "duration": DELAY},
        {"at": DELAY, "action": "play"},
        {"at": round(DELAY + 0.2, 2), "action": "scene", "view": "classic", "angle": 0, "tilt": 0, "zoom": 0.12, "duration": 0.9},

        {"at": t[1], "action": "scene", "view": "wide", "angle": 10, "tilt": 3, "zoom": 0.05, "duration": 0.7},
        {"at": round(t[1] + 0.9, 2), "action": "scene", "view": "wide", "angle": 0, "tilt": 0, "zoom": 0.14, "duration": 0.8},

        {"at": t[2], "action": "scene", "view": "lcd", "preset": "ark", "mode": "manual", "angle": -10, "tilt": 3, "zoom": 0.1, "duration": 0.7},
        {"at": round(t[2] + 0.9, 2), "action": "scene", "view": "lcd", "preset": "ark", "mode": "manual", "angle": 0, "tilt": 0, "zoom": 0.12, "duration": 0.8},

        {"at": t[3], "action": "scene", "view": "terminal", "duration": 0.4},

        {"at": t[4], "action": "scene", "view": "studio", "angle": -12, "tilt": 2, "zoom": 0.06, "duration": 0.7},
        {"at": round(t[4] + 0.9, 2), "action": "scene", "view": "studio", "angle": 0, "tilt": 0, "zoom": 0.12, "duration": 0.8},

        {"at": t[5], "action": "scene", "view": "lcd", "preset": "wide34", "mode": "manual", "angle": 8, "tilt": 2, "zoom": 0.08, "duration": 0.7},
        {"at": round(t[5] + 0.9, 2), "action": "scene", "view": "lcd", "preset": "wide34", "mode": "manual", "angle": 0, "tilt": 0, "zoom": 0.12, "duration": 0.8},
        {"at": search_at, "action": "search-open"},
        {"at": round(search_at + 0.35, 2), "action": "search-type", "text": "EVENT"},
        {"at": round(search_at + 1.15, 2), "action": "search-close"},
        {"at": handoff_at, "action": "handoff"},
    ],
}
Path(sys.argv[2]).write_text(json.dumps(pres, indent=2) + "\n", encoding="utf-8")
PY

rm -f "$OUT_DIR/backmux-presentation.html"
"$BM" manager export s1_opening html "$OUT_DIR/backmux-presentation.html" \
  --views all --no-crt --no-autoplay --controls all \
  --presentation "$OUT_DIR/presentation.json" \
  --screen "$TMP/clips/scene1_opening.th5" "1. Backmux Platform" \
  --screen "$TMP/clips/scene2_write_run.th5" "2. Write, Run & Editor Pages" \
  --screen "$TMP/clips/scene3_agents.th5" "3. Agents, ACP & MCP" \
  --screen "$TMP/clips/scene4_scripting.th5" "4. Scripting & Automation" \
  --screen "$TMP/clips/scene5_remote.th5" "5. Remote Systems" \
  --screen "$TMP/clips/scene6_recording.th5" "6. Recording & Offline Export"

ls -lh "$OUT_DIR/backmux-presentation.html" "$OUT_DIR/presentation.json"
echo "build_presentation: OK"
