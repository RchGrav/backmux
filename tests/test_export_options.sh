#!/usr/bin/env bash
# Exercise HTML export enhancements: playback settings (speed, font size up to
# 128, autoplay, loop), zero-space omitted player controls, bidirectional
# exponential jog control, terminal behavior metadata (agent harness and mouse
# reporting), and Record Manager Save Export + Folder Browser + New Folder.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_export_options: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-export-opts.XXXXXX")"
mkdir -p "$TEST_ROOT/home" "$TEST_ROOT/run" "$TEST_ROOT/sys" "$TEST_ROOT/out"
export HOME="$TEST_ROOT/home"
export XDG_STATE_HOME="$TEST_ROOT/home/.local/state"
export XDG_CONFIG_HOME="$TEST_ROOT/home/.config"
export XDG_RUNTIME_DIR="$TEST_ROOT/run"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/sys"

cleanup() {
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  echo "test_export_options: FAIL: $*" >&2
  exit 1
}

# 1. Plain shell recording (non-agent, mouse reporting off).
"$BM" detach --name plainrec --size 80 24 -- sh -c 'printf "plain output\n"; sleep 0.3' >/dev/null || fail "start plainrec"
"$BM" wait plainrec --exit --timeout 10000 >/dev/null || fail "wait plainrec"

# 2. Recording that enables terminal mouse reporting (?1000h ?1006h).
"$BM" detach --name mouserec --size 80 24 -- sh -c 'printf "\033[?1000h\033[?1006hmouse app\n"; sleep 0.3' >/dev/null || fail "start mouserec"
"$BM" wait mouserec --exit --timeout 10000 >/dev/null || fail "wait mouserec"

# 3. Recording recognized as an agent harness via config agents.
"$BM" config set agents fakeagent >/dev/null || fail "config set agents"
mkdir -p "$TEST_ROOT/bin"
cat > "$TEST_ROOT/bin/fakeagent" <<'EOF'
#!/bin/sh
printf "agent prompt\n"
sleep 0.3
EOF
chmod +x "$TEST_ROOT/bin/fakeagent"
"$BM" detach --name agentrec --size 80 24 -- "$TEST_ROOT/bin/fakeagent" >/dev/null || fail "start agentrec"
"$BM" wait agentrec --exit --timeout 10000 >/dev/null || fail "wait agentrec"

# 4. Export with autoplay at 10x, font size 128, CRT on, loop on, zero controls.
"$BM" manager export plainrec html "$TEST_ROOT/embed.html" \
  --crt --speed 10 --font-size 128 --autoplay --loop --controls none || fail "embed html export"
grep -q '"speed":10' "$TEST_ROOT/embed.html" || fail "missing speed 10"
grep -q '"font":128' "$TEST_ROOT/embed.html" || fail "missing font 128"
grep -q '"autoplay":true' "$TEST_ROOT/embed.html" || fail "missing autoplay"
grep -q '"loop":true' "$TEST_ROOT/embed.html" || fail "missing loop"
grep -q '<option value="128">128</option>' "$TEST_ROOT/embed.html" || fail "missing font size option 128"
grep -q '<nav aria-label="Recording controls" hidden>' "$TEST_ROOT/embed.html" || fail "nav not hidden when controls=none"
grep -q 'data-bmx-agent-harness="no"' "$TEST_ROOT/embed.html" || fail "plainrec should have agent-harness=no"
grep -q 'data-bmx-mouse-reporting="off"' "$TEST_ROOT/embed.html" || fail "plainrec should have mouse-reporting=off"

# 5. Export with selective controls: playback + jog only.
"$BM" manager export plainrec html "$TEST_ROOT/jog.html" \
  --no-crt --speed -2.5 --font-size fit --controls playback,jog || fail "jog html export"
grep -q '"speed":-2.5' "$TEST_ROOT/jog.html" || fail "missing negative speed -2.5"
grep -q '"font":"fit"' "$TEST_ROOT/jog.html" || fail "missing font fit"
grep -q '<button type="button" data-playback disabled>' "$TEST_ROOT/jog.html" || fail "playback should be visible"
grep -q '<div data-bmx-jog>' "$TEST_ROOT/jog.html" || fail "jog should be visible"
grep -q '<label data-speed hidden>' "$TEST_ROOT/jog.html" || fail "speed should be hidden"
grep -q '<label data-size hidden>' "$TEST_ROOT/jog.html" || fail "font size should be hidden"
grep -q '<input type="range" data-scrub hidden ' "$TEST_ROOT/jog.html" || fail "scrub should be hidden"
grep -q '<output data-time hidden>' "$TEST_ROOT/jog.html" || fail "time should be hidden"
grep -q '<label data-crt hidden ' "$TEST_ROOT/jog.html" || fail "crt should be hidden"
grep -q 'function thJog(' "$TEST_ROOT/jog.html" || fail "missing thJog implementation"
grep -q 'Speed: +1.000×' "$TEST_ROOT/jog.html" || fail "missing jog speed readout"

# 6. Terminal behavior metadata: mouse reporting & agent harness.
"$BM" manager export mouserec html "$TEST_ROOT/mouse.html" || fail "mouse html export"
grep -q 'data-bmx-mouse-reporting="on"' "$TEST_ROOT/mouse.html" || fail "mouserec missing mouse-reporting=on"
grep -q 'data-bmx-agent-harness="no"' "$TEST_ROOT/mouse.html" || fail "mouserec should have agent-harness=no"

"$BM" manager export agentrec html "$TEST_ROOT/agent.html" || fail "agent html export"
grep -q 'data-bmx-agent-harness="yes"' "$TEST_ROOT/agent.html" || fail "agentrec missing agent-harness=yes"

# 7. Reject HTML-only options on video/archive/log and invalid ranges.
if "$BM" manager export plainrec archive "$TEST_ROOT/bad.thst" --autoplay >/dev/null 2>&1; then
  fail "archive export accepted --autoplay"
fi
if "$BM" manager export plainrec html "$TEST_ROOT/badfont.html" --font-size 200 >/dev/null 2>&1; then
  fail "html export accepted --font-size 200"
fi
if "$BM" manager export plainrec html "$TEST_ROOT/badspeed.html" --speed 2000 >/dev/null 2>&1; then
  fail "html export accepted --speed 2000"
fi

# 8. Record Manager TUI: Save Export + Browse... -> Select Folder -> New Folder -> Save + remember prefs.
"$BM" detach --name mgr --size 100 28 -- "$BM" manager >/dev/null || fail "start mgr"
"$BM" wait mgr --match 'Record Manager' --timeout 5000 >/dev/null || fail "mgr did not open"
if ! "$BM" peek mgr | grep -q 'plainrec'; then
  "$BM" send mgr -k Tab || fail "Tab to Ended"
fi
"$BM" wait mgr --match 'plainrec' --timeout 5000 >/dev/null || fail "plainrec not listed"
"$BM" send mgr '/' --text plainrec -k Enter || fail "filter plainrec"
"$BM" wait mgr --match 'filter plainrec' --timeout 5000 >/dev/null || fail "filter did not apply"
"$BM" send mgr x && "$BM" wait mgr --match 'Clip Selection' --timeout 5000 >/dev/null || fail "clip did not open"
"$BM" send mgr -k Enter && "$BM" wait mgr --match 'Choose a file type' --timeout 5000 >/dev/null || fail "format did not open"
"$BM" send mgr -k Enter && "$BM" wait mgr --match 'Visible Player Controls' --timeout 5000 >/dev/null || { "$BM" peek mgr >&2; fail "HTML Save export did not show Visible Player Controls"; }

# Set Destination to TEST_ROOT/out, then open [ Browse… ] -> New Folder -> create "exports" -> Select.
"$BM" send mgr -k Down -k C-u --text "$TEST_ROOT/out" -k Down -k Enter || fail "open Browse failed"
"$BM" wait mgr --match 'Select Folder' --timeout 5000 >/dev/null || { "$BM" peek mgr >&2; fail "Select Folder did not open"; }
"$BM" send mgr -k Tab -k Tab -k Enter || fail "open New Folder failed"
"$BM" wait mgr --match 'Create a folder in' --timeout 5000 >/dev/null || { "$BM" peek mgr >&2; fail "New Folder did not open"; }
"$BM" send mgr --text 'exports' -k Enter || fail "create folder failed"
"$BM" wait mgr --match 'out/exports' --timeout 5000 >/dev/null || { "$BM" peek mgr >&2; fail "browser did not enter new folder"; }
# Focus is on list; Tab -> Hidden, Tab -> New Folder, Tab -> Select, Enter.
"$BM" send mgr -k Tab -k Tab -k Tab -k Enter || fail "select folder failed"
"$BM" wait mgr --match 'Save export' --timeout 5000 >/dev/null || { "$BM" peek mgr >&2; fail "did not return to Save export"; }
"$BM" peek mgr | grep -q 'out/exports' || { "$BM" peek mgr >&2; fail "Destination did not update to out/exports"; }

# Save using Enter -> creates $TEST_ROOT/out/exports/recording.html and remembers destination.
"$BM" send mgr -k Enter || fail "save export failed"
"$BM" wait mgr --match 'Export complete' --timeout 10000 >/dev/null || { "$BM" peek mgr >&2; fail "TUI export did not complete"; }
[ -s "$TEST_ROOT/out/exports/recording.html" ] || fail "exported HTML missing in new folder"
grep -q "export-dest .*out/exports" "$HOME/.config/backmux/config" || fail "export-dest not persisted in config"
"$BM" end mgr >/dev/null 2>&1 || true

echo "test_export_options: PASS"
