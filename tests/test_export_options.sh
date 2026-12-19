#!/usr/bin/env bash
# Exercise HTML export enhancements: playback settings (speed, font size up to
# 128, autoplay, loop), zero-space omitted player controls, bidirectional
# exponential jog control, neutral terminal behavior metadata (agent harness
# and mouse reporting), config settings + control-char rejection, Save Export +
# Folder Browser + New Folder + preference persistence, compact layout focus
# skipping, and reusable Folder Browser in the process record editor.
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

# 0. Verify web/jog.js via node if available.
if command -v node >/dev/null 2>&1; then
  node "$ROOT/crates/libth/web/check_jog.js" >/dev/null || fail "check_jog.js failed"
fi

# The outer mux requests free motion during both capture modes. An ordinary
# shell stays in drag mode outside capture. Exercise the actual TUI exporter.
"$BM" config set wizard skipped >/dev/null
"$BM" -dt --name capture --size 110 30 -- "$(realpath "$BM")" shell /bin/sh </dev/null >/dev/null
capture_screen() {
  "$BM" wait capture --match "$1" --timeout 8000 >/dev/null || { "$BM" screenshot capture >&2; fail "$1"; }
}
capture_screen 'Records'
"$BM" send capture -k C-Space R
capture_screen 'Compositor capture: GUI'
"$BM" screenshot capture --json | grep -q '"mouse": "move"' || fail "missing free motion in clean capture"
"$BM" send capture --mouse move,8,6 --mouse move,10,7 --mouse move,16,8 --mouse press,16,8 --mouse move,17,9 --mouse release,17,9
"$BM" send capture -k C-Space R
capture_screen 'Compositor capture: full'
"$BM" screenshot capture --json | grep -q '"mouse": "move"' || fail "missing free motion with effects"
"$BM" send capture --mouse move,18,8 --mouse move,24,10 --mouse scroll-up,24,10
socket=
if command -v node >/dev/null 2>&1 && [ -z "${BACKMUX_TEST_SOCKETS_DENIED:-}" ]; then
  # Once the mouse stops, no more input or redraw should be needed for
  # the click and the following motion to reach a passive subscriber.
  socket=$(sed -n '2p' "$XDG_STATE_HOME/backmux/compositor-latest.path")
  node - "$ROOT/crates/libth/web" "$socket" "$BM" <<'JS'
const [web, socket, bin] = process.argv.slice(2);
const client = require(web+'/stream.js').createClient(require(web+'/fzstd.js').decompress);
const stream = require('node:net').connect(socket);
const limit = setTimeout(()=>{throw Error('Missing mouse update '+JSON.stringify(client.mouseState()))},5000);
stream.on('data',bytes=>{
    for(const event of client.feed(bytes)){
        if(event.type==='bootstrap'){
            require('node:child_process').execFileSync(bin,['send','capture',
                '--mouse','press,21,7','--mouse','release,21,7',
                '--mouse','move,30,10','--mouse','move,37,12']);
        }
    }
    const m=client.mouseState();
    if(m.valid && m.x===37 && m.y===12 && m.held===0){
        clearTimeout(limit);
        stream.destroy();
    }
});
JS
fi
"$BM" send capture -k C-Space R
capture_screen 'Compositor capture: off'
"$BM" screenshot capture --json | grep -q '"mouse": "drag"' || fail "mouse mode not restored"
"$BM" send capture -k C-Space r
capture_screen 'Record Manager'
"$BM" send capture x
capture_screen 'Clip Selection'
"$BM" send capture c
capture_screen 'HTML Chapters'
"$BM" send capture -k Enter
capture_screen 'Save Export'
"$BM" send capture --text "$TEST_ROOT/movement" -k Enter
capture_screen 'Export complete'
"$BM" end capture >/dev/null
if command -v node >/dev/null 2>&1; then
  node - "$ROOT/crates/libth/web" "$TEST_ROOT/movement.html" "$socket" <<'JS'
const [web, file, live] = process.argv.slice(2), html = require('fs').readFileSync(file,'utf8');
const assert=require('node:assert/strict');
const mouse = require(web+'/mouse.js'), steps=[], decode=mouse.decodeBeat;
mouse.decodeBeat = (...args) => {
    const events=decode(...args);
    const batch=events.map(({ctrl,x,y})=>[ctrl,x,y]);
    if(batch.length>1) assert.deepEqual(batch,[[0,21,7],[4,21,7]]);
    steps.push(...batch);
    return events;
};
const Recording = require(web+'/reader.js')(require(web+'/fzstd.js').decompress);
const chunks = new Map([...html.matchAll(/data-th-chunk="(\d+)"[^>]*>([^<]+)/g)]
    .map(([,t,b])=>[+t,new Uint8Array(Buffer.from(b,'base64'))]));
const rec = new Recording([...chunks.keys()],t=>chunks.get(t));
rec.show(1e3,false);
// A report can straddle a beat boundary. Each discrete action must
// still land on the original cell and the last motion must survive.
const actions=[[0,16,8],[4,17,9],[16,24,10]];
if(live){
    actions.push([0,21,7],[4,21,7]);
    assert.deepEqual(steps.at(-1),[11,37,12]);
}
assert.deepEqual(steps.filter(([ctrl])=>ctrl<8 || ctrl>=16),actions);
JS
fi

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

# 4. CLI default HTML export uses Fit and neutral metadata.
"$BM" manager export plainrec html "$TEST_ROOT/cli-default.html" || fail "cli default html export"
grep -q '"font":"fit"' "$TEST_ROOT/cli-default.html" || fail "expected Fit for CLI export"
grep -q 'data-agent-harness="no"' "$TEST_ROOT/cli-default.html" || fail "plainrec should have data-agent-harness=no"
grep -q 'data-mouse-reporting="off"' "$TEST_ROOT/cli-default.html" || fail "plainrec should have data-mouse-reporting=off"

"$BM" manager export plainrec html "$TEST_ROOT/screen.html" --screen "$ROOT/player-demo/nyan.th6" 'Mux </script>' --views lcd --no-pointer --stream || fail "mux screen export"
grep -q 'data-views="16"' "$TEST_ROOT/screen.html" || fail "LCD view missing"
if grep -q 'Mux </script>' "$TEST_ROOT/screen.html"; then fail "unsafe chapter name"; fi

# Each extra monitor adds one compressed drawing. Terminal-only excludes the CRT renderer.
for views in terminal terminal,classic terminal,classic,studio all; do
  "$BM" manager export plainrec html "$TEST_ROOT/$views.html" --views "$views" || fail "export $views"
  bytes=$(wc -c < "$TEST_ROOT/$views.html")
  [ "$bytes" -gt "${previous:-0}" ] || fail "size did not increase for $views"
  previous=$bytes
done
"$BM" manager export plainrec html "$TEST_ROOT/wide.html" --aspect 16:9 || fail "wide export"
grep -q 'data-views="9"' "$TEST_ROOT/wide.html" || fail "automatic wide selection"
for args in '--views invalid' '--views terminal,' '--views classic --aspect 16:9'; do
  if "$BM" manager export plainrec html "$TEST_ROOT/bad-view.html" $args; then fail "accepted $args"; fi
  [ ! -e "$TEST_ROOT/bad-view.html" ] || fail "invalid selection created output"
done

# 5. Export with autoplay at 10x, font size 128, CRT on, loop on, zero controls.
"$BM" manager export plainrec html "$TEST_ROOT/embed.html" \
  --crt --speed 10 --font-size 128 --autoplay --loop --controls none || fail "embed html export"
grep -q '"speed":10' "$TEST_ROOT/embed.html" || fail "missing speed 10"
grep -q '"font":128' "$TEST_ROOT/embed.html" || fail "missing font 128"
grep -q '"autoplay":true' "$TEST_ROOT/embed.html" || fail "missing autoplay"
grep -q '"loop":true' "$TEST_ROOT/embed.html" || fail "missing loop"
grep -q '<option value="128">128</option>' "$TEST_ROOT/embed.html" || fail "missing font size option 128"
grep -q '<nav aria-label="Recording controls" hidden>' "$TEST_ROOT/embed.html" || fail "nav not hidden when controls=none"

# 6. Export with selective controls: playback + jog only.
"$BM" manager export plainrec html "$TEST_ROOT/jog.html" \
  --no-crt --speed -2.5 --font-size fit --controls playback,jog || fail "jog html export"
grep -q '"speed":-2.5' "$TEST_ROOT/jog.html" || fail "missing negative speed -2.5"
grep -q '"font":"fit"' "$TEST_ROOT/jog.html" || fail "missing font fit"
grep -q '<button type="button" data-playback disabled>' "$TEST_ROOT/jog.html" || fail "playback should be visible"
grep -q '<div data-th-jog>' "$TEST_ROOT/jog.html" || fail "jog should be visible"
grep -q '<label data-speed hidden>' "$TEST_ROOT/jog.html" || fail "speed should be hidden"
grep -q '<label data-size hidden>' "$TEST_ROOT/jog.html" || fail "font size should be hidden"
grep -q '<input type="range" data-scrub hidden ' "$TEST_ROOT/jog.html" || fail "scrub should be hidden"
grep -q '<output data-time hidden>' "$TEST_ROOT/jog.html" || fail "time should be hidden"
grep -q '<label data-crt hidden ' "$TEST_ROOT/jog.html" || fail "crt should be hidden"
grep -q "const packed='" "$TEST_ROOT/jog.html" || fail "missing compressed player"
grep -q '−100×' "$TEST_ROOT/jog.html" || fail "missing -100x jog bound"
grep -q '+1.00×' "$TEST_ROOT/jog.html" || fail "missing jog speed readout"

for speed in 0.0001 -0.0001 100 -100; do
  file="$TEST_ROOT/rate-$speed.html"
  "$BM" manager export plainrec html "$file" --speed "$speed" || fail "export at $speed"
  grep -Fq "\"speed\":$speed," "$file" || fail "speed $speed changed"
done
"$BM" config set export-speed -0.0001 >/dev/null || fail "config slow speed"
[ "$("$BM" config get export-speed)" = "-0.0001" ] || fail "rounded slow speed"
for rate in 0.00009 -100.1; do
  if "$BM" config set export-speed "$rate" 2>/dev/null; then fail "accepted $rate"; fi
done

# 7. Terminal behavior metadata: mouse reporting & agent harness.
"$BM" manager export mouserec html "$TEST_ROOT/mouse.html" || fail "mouse html export"
grep -q 'data-mouse-reporting="on"' "$TEST_ROOT/mouse.html" || fail "mouserec missing data-mouse-reporting=on"
grep -q 'data-agent-harness="no"' "$TEST_ROOT/mouse.html" || fail "mouserec should have data-agent-harness=no"

"$BM" manager export agentrec html "$TEST_ROOT/agent.html" || fail "agent html export"
grep -q 'data-agent-harness="yes"' "$TEST_ROOT/agent.html" || fail "agentrec missing data-agent-harness=yes"

# 8. Flag validation (asserting exact missing-value / invalid messages) and config validation.
for bad in \
  "archive $TEST_ROOT/bad.runs --autoplay" \
  "html $TEST_ROOT/bad1.html --font-size 7" \
  "html $TEST_ROOT/bad2.html --font-size 200" \
  "html $TEST_ROOT/bad3.html --speed 2000" \
  "html $TEST_ROOT/bad4.html --speed 0.00009" \
  "html $TEST_ROOT/bad5.html --controls 999" \
  "html $TEST_ROOT/bad6.html --controls playback," \
  "html $TEST_ROOT/bad6b.html --controls bogus"; do
  # shellcheck disable=SC2086
  if "$BM" manager export plainrec $bad >/dev/null 2>&1; then
    fail "export unexpectedly accepted: $bad"
  fi
done
for flag in --speed --font-size --controls; do
  err="$("$BM" manager export plainrec html "$TEST_ROOT/miss.html" "$flag" 2>&1 || true)"
  echo "$err" | grep -q "error: $flag requires" || fail "missing-value error for $flag did not name flag: $err"
done

"$BM" config set export-speed 2.5 >/dev/null || fail "config set export-speed"
[ "$("$BM" config get export-speed)" = "2.500" ] || fail "config get export-speed mismatch"
"$BM" config set export-font-size 64 >/dev/null || fail "config set export-font-size"
"$BM" config set export-autoplay on >/dev/null || fail "config set export-autoplay"
"$BM" config set export-loop on >/dev/null || fail "config set export-loop"
"$BM" config set export-controls 63 >/dev/null || fail "config set export-controls"
if "$BM" config set export-controls 999 >/dev/null 2>&1; then
  fail "config set export-controls accepted 999"
fi
NL=$'\n'
if "$BM" config set export-dest "/tmp/evil${NL}export-crt off" >/dev/null 2>&1; then
  fail "config set export-dest accepted newline injection"
fi
if grep -q 'evil' "$HOME/.config/backmux/config" 2>/dev/null; then
  fail "newline-injected export-dest reached config file"
fi
"$BM" config unset export-speed >/dev/null || true
"$BM" config unset export-font-size >/dev/null || true
"$BM" config unset export-autoplay >/dev/null || true
"$BM" config unset export-loop >/dev/null || true
"$BM" config unset export-controls >/dev/null || true

# 9. Record Manager TUI: Save Export + Browse... -> Select Folder -> New Folder -> Save + persist CRT & dest.
"$BM" detach --name mgr --size 100 28 -- "$BM" manager >/dev/null || fail "start mgr"
"$BM" wait mgr --match 'Record Manager' --timeout 5000 >/dev/null || fail "mgr did not open"
if ! "$BM" screenshot mgr | grep -q 'plainrec'; then
  "$BM" send mgr -k Tab || fail "Tab to Ended"
fi
"$BM" wait mgr --match 'plainrec' --timeout 5000 >/dev/null || fail "plainrec not listed"
"$BM" send mgr '/' --text plainrec -k Enter || fail "filter plainrec"
"$BM" wait mgr --match 'filter plainrec' --timeout 5000 >/dev/null || fail "filter did not apply"

# 9a. Reusable Folder Browser in Edit form (e -> Working folder -> Ctrl-O -> Select Folder -> Esc).
"$BM" send mgr e && "$BM" wait mgr --match 'Working folder' --timeout 5000 >/dev/null || fail "edit form did not open"
"$BM" send mgr -k Down -k Down -k Down -k Down -k C-o || fail "open form browser failed"
"$BM" wait mgr --match 'Select Folder' --timeout 5000 >/dev/null || { "$BM" screenshot mgr >&2; fail "edit form Select Folder did not open"; }
"$BM" resize mgr 40 7 >/dev/null
"$BM" wait mgr --match 'Resize to 32x15' --timeout 5000 >/dev/null || fail "folder browser has no resize instruction"
"$BM" send mgr -k Escape && "$BM" wait mgr --match 'Working folder' --timeout 5000 >/dev/null || fail "the selected field left the editor"
"$BM" resize mgr 100 28 >/dev/null
"$BM" send mgr -k Escape && "$BM" wait mgr --match 'Record Manager' --timeout 5000 >/dev/null || fail "close edit form failed"

# 9b. Save Export: Cancel in Select Folder leaves Destination unchanged; New Folder + Select updates it.
"$BM" send mgr x && "$BM" wait mgr --match 'Clip Selection' --timeout 5000 >/dev/null || fail "clip did not open"
"$BM" send mgr -k Enter && "$BM" wait mgr --match 'Choose a file type' --timeout 5000 >/dev/null || fail "format did not open"
"$BM" send mgr -k Enter && "$BM" wait mgr --match 'Visible Player Controls' --timeout 5000 >/dev/null || { "$BM" screenshot mgr >&2; fail "HTML Save Export did not show Visible Player Controls"; }

"$BM" send mgr --text short -k Down -k C-u --text "$TEST_ROOT/out" -k Down -k Enter || fail "open Browse failed"
"$BM" wait mgr --match 'Select Folder' --timeout 5000 >/dev/null || { "$BM" screenshot mgr >&2; fail "Select Folder did not open"; }
# Cancel via Esc keeps Destination unchanged ($TEST_ROOT/out).
"$BM" send mgr -k Escape && "$BM" wait mgr --match 'Save Export' --timeout 5000 >/dev/null || fail "Cancel Select Folder failed"
"$BM" screenshot mgr | grep -q '/out' || fail "Cancel changed Destination"

# Reopen Browse -> New Folder -> create "exports" -> Select.
"$BM" send mgr -k Enter && "$BM" wait mgr --match 'Select Folder' --timeout 5000 >/dev/null || fail "reopen Select Folder failed"
"$BM" send mgr -k Tab -k Tab -k Enter || fail "open New Folder failed"
"$BM" wait mgr --match 'Create a folder in' --timeout 5000 >/dev/null || { "$BM" screenshot mgr >&2; fail "New Folder did not open"; }
"$BM" send mgr --text 'exports' -k Enter || fail "create folder failed"
"$BM" wait mgr --match 'out/exports' --timeout 5000 >/dev/null || { "$BM" screenshot mgr >&2; fail "browser did not enter new folder"; }
"$BM" send mgr -k Tab -k Tab -k Tab -k Enter || fail "select folder failed"
"$BM" wait mgr --match 'Save Export' --timeout 5000 >/dev/null || { "$BM" screenshot mgr >&2; fail "did not return to Save Export"; }
"$BM" screenshot mgr | grep -q 'out/exports' || { "$BM" screenshot mgr >&2; fail "Destination did not update to out/exports"; }

# Change Speed (0.0001), Font (64), untick CRT, tick Autoplay, then Save.
"$BM" send mgr -k Tab -k Tab -k C-u --text '0.0001' -k Tab -k C-u --text '64' -k Tab ' ' -k Tab ' ' || fail "edit HTML playback prefs failed"
"$BM" wait mgr --match '[x] Autoplay' --timeout 5000 >/dev/null || fail "Autoplay did not tick"
# Keep the terminal as the initial view. Add wide and omit the search worker.
"$BM" send mgr -k Tab -k Tab -k Tab -k Tab ' ' -k Tab -k Tab ' ' || fail "select wide and disable search"
"$BM" wait mgr --match '[x] Wide 16:9' --timeout 5000 >/dev/null || fail "wide checkbox"
"$BM" send mgr -k Enter || fail "save export failed"
"$BM" wait mgr --match 'Export complete' --timeout 10000 >/dev/null || { "$BM" screenshot mgr >&2; fail "TUI export did not complete"; }
[ -s "$TEST_ROOT/out/exports/short.html" ] || fail "exported HTML missing in new folder"
grep -Fq '"speed":0.0001,' "$TEST_ROOT/out/exports/short.html" || fail "rounded TUI speed"
grep -q 'data-views="11"' "$TEST_ROOT/out/exports/short.html" || fail "TUI did not include classic and wide"
grep -q '"filter":false' "$TEST_ROOT/out/exports/short.html" || fail "TUI did not omit search"
grep -q 'export-dest .*out/exports' "$HOME/.config/backmux/config" || fail "export-dest not persisted in config"
[ "$("$BM" config get export-crt)" = "off" ] || fail "export-crt off was not persisted after successful save"
[ "$("$BM" config get export-speed)" = "0.0001" ] || fail "export-speed 0.0001 was not persisted"
[ "$("$BM" config get export-font-size)" = "64" ] || fail "export-font-size 64 was not persisted"
[ "$("$BM" config get export-autoplay)" = "on" ] || fail "export-autoplay on was not persisted"

# A named clip and another run share a single script and timeline.
"$BM" send mgr -k Enter && "$BM" wait mgr --match 'Record Manager' --timeout 5000 >/dev/null || fail "dismiss export"
"$BM" send mgr x && "$BM" wait mgr --match 'Clip Selection' --timeout 5000 >/dev/null || fail "clip for chapters"
"$BM" send mgr a && "$BM" wait mgr --match 'HTML Chapters' --timeout 5000 >/dev/null || fail "chapters"
"$BM" send mgr r --text 'First frame' -k Enter a || fail "name chapter"
"$BM" wait mgr --match 'Select a recording' --timeout 5000 >/dev/null || fail "return to recordings"
"$BM" send mgr x && "$BM" wait mgr --match 'Clip Selection' --timeout 5000 >/dev/null || fail "second clip"
"$BM" send mgr a && "$BM" wait mgr --match 'First frame' --timeout 5000 >/dev/null || fail "retain chapter"
"$BM" send mgr r --text 'Repeat' -k Enter -k Enter || fail "finish chapters"
"$BM" wait mgr --match 'Save Export' --timeout 5000 >/dev/null || fail "save chapters"
# With CRT initially off, add just the LCD and leave the recorded pointer enabled.
"$BM" send mgr --text 'chapters' -k Tab -k Tab -k Tab -k Tab -k Tab -k Tab -k Tab -k Tab -k Tab -k Tab -k Tab ' '
"$BM" wait mgr --match '[x] LCD' --timeout 5000 >/dev/null || fail "LCD checkbox"
"$BM" screenshot mgr | grep -Fq '[x] Pointer' || fail "pointer checkbox"
"$BM" send mgr -k Enter
"$BM" wait mgr --match 'Export complete' --timeout 10000 >/dev/null || { "$BM" screenshot mgr >&2; fail "chapter export"; }
file="$TEST_ROOT/out/exports/chapters.html"
grep -q 'data-views="17"' "$file" || fail "TUI did not include terminal and LCD"
grep -q '"name":"First frame"' "$file" && grep -q '"name":"Repeat"' "$file" || fail "chapter names"
[ "$(grep -c "const packed=" "$file")" = 1 ] || fail "duplicated player"

# Reopen Save Export and verify non-CRT settings (0.0001, 64, [x] Autoplay) loaded back into dialog.
"$BM" send mgr -k Enter && "$BM" wait mgr --match 'Record Manager' --timeout 5000 >/dev/null || fail "dismiss export complete"
"$BM" send mgr x && "$BM" wait mgr --match 'Clip Selection' --timeout 5000 >/dev/null || fail "reopen clip"
"$BM" send mgr -k Enter && "$BM" wait mgr --match 'Choose a file type' --timeout 5000 >/dev/null || fail "reopen format"
"$BM" send mgr -k Enter && "$BM" wait mgr --match '[x] Autoplay' --timeout 5000 >/dev/null || { "$BM" screenshot mgr >&2; fail "saved Autoplay not loaded back"; }
"$BM" screenshot mgr | grep -q '0.0001' || { "$BM" screenshot mgr >&2; fail "saved speed 0.0001 not loaded back"; }
"$BM" screenshot mgr | grep -q '64' || { "$BM" screenshot mgr >&2; fail "saved font 64 not loaded back"; }
"$BM" end mgr >/dev/null 2>&1 || true

# 10. Compact layout (40x16): Tab skips hidden HTML controls (Filename -> Dest -> Browse -> CRT -> Save -> Cancel -> Filename).
"$BM" detach --name mgr40 --size 40 16 -- "$BM" manager >/dev/null || fail "start mgr40"
"$BM" wait mgr40 --match 'Record Manager' --timeout 5000 >/dev/null || fail "mgr40 did not open"
if ! "$BM" screenshot mgr40 | grep -q 'plainrec'; then
  "$BM" send mgr40 -k Tab || fail "mgr40 Tab to Ended"
fi
"$BM" send mgr40 '/' --text plainrec -k Enter || fail "mgr40 filter"
"$BM" wait mgr40 --match 'filter plainrec' --timeout 5000 >/dev/null || fail "mgr40 filter wait"
"$BM" send mgr40 x && "$BM" wait mgr40 --match 'Clip' --timeout 5000 >/dev/null || fail "mgr40 clip"
"$BM" send mgr40 -k Enter && "$BM" wait mgr40 --match 'Choose a file type' --timeout 5000 >/dev/null || fail "mgr40 format"
"$BM" send mgr40 -k Enter && "$BM" wait mgr40 --match 'CRT view' --timeout 5000 >/dev/null || fail "mgr40 save"
# 3 Tabs from Filename -> Destination -> Browse -> CRT view (Space toggles [ ] CRT view -> [x] CRT view)
"$BM" send mgr40 -k Tab -k Tab -k Tab ' ' || fail "mgr40 Tab to CRT failed"
"$BM" wait mgr40 --match '[x] CRT view' --timeout 5000 >/dev/null || { "$BM" screenshot mgr40 >&2; fail "mgr40 compact Tab did not land on CRT view"; }
# Enter cannot submit an invisible Save Export dialog. Restoring the
# terminal keeps the draft and the selected field.
"$BM" send mgr40 -k Tab -k Tab -k Tab -k C-u --text "draft.html"
"$BM" wait mgr40 --match 'draft.html' --timeout 5000 >/dev/null || fail "draft did not render"
"$BM" resize mgr40 24 7 >/dev/null
"$BM" wait mgr40 --match 'Resize to 24x9' --timeout 5000 >/dev/null || fail "missing export resize instruction"
"$BM" resize mgr40 40 16 >/dev/null
"$BM" wait mgr40 --match 'draft.html' --timeout 5000 >/dev/null || fail "lost the draft after resizing"

# Esc must return to the format page. Sending it with Enter orders both
# keys before the next resize, even if the terminal reads them together.
"$BM" resize mgr40 24 7 >/dev/null
"$BM" wait mgr40 --match 'Resize to 24x9' --timeout 5000 >/dev/null || fail "save dialog did not display the resize instruction"
"$BM" send mgr40 -k Enter -k Escape
"$BM" wait mgr40 --match 'Resize to 24x8' --timeout 5000 >/dev/null || fail "hidden dialog accepted Enter"
"$BM" resize mgr40 40 16 >/dev/null
"$BM" wait mgr40 --match 'Choose a file type' --timeout 5000 >/dev/null || fail "format page did not return"
[ ! -e "$TEST_ROOT/out/exports/draft.html" ] || fail "hidden dialog saved a file"
"$BM" send mgr40 -k Enter
"$BM" wait mgr40 --match 'Save Export' --timeout 5000 >/dev/null || fail "save dialog did not reopen"

# Force separate terminal reads by waiting for output from the first
# write before sending the rest of the check mark.
printf 'split-\342' | "$BM" send mgr40 -k C-u --stdin
"$BM" wait mgr40 --match 'split-' --timeout 5000 >/dev/null || fail "first text fragment did not render"
printf '\234\223-end' | "$BM" send mgr40 --stdin
"$BM" wait mgr40 --match 'split-✓-end' --timeout 5000 >/dev/null || fail "split UTF-8 input changed"
"$BM" send mgr40 -k Down -k Down -k Enter
"$BM" wait mgr40 --match 'Select Folder' --timeout 5000 >/dev/null || fail "browser did not open"
"$BM" send mgr40 -k Escape -k Escape
"$BM" wait mgr40 --match 'Choose a file type' --timeout 5000 >/dev/null || fail "two Esc keys did not close both dialogs"
"$BM" end mgr40 >/dev/null 2>&1 || true

echo "test_export_options: PASS"
