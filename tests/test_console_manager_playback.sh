#!/usr/bin/env bash
# A recorded image has no live PTY surface. Verify the cells and cursor
# through the retained terminal presenter on all three playback paths.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT BACKMUX_ROLE BACKMUX_BEHAVIOR_SIDECAR
mkdir -p "$root"/{run,state,config,sys}
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT
send() { "$bm" send "$host" "$@"; }
see() {
    "$bm" wait "$host" --match "$1" --timeout 5000 || {
        "$bm" screenshot "$host" --ruler
        "$bm" screenshot "$host" --json
        exit 1
    }
}
"$bm" config set wizard skipped
"$bm" config set fx-location off
"$bm" config set slide off

# Keep the producer out of the console under test. Split the marker in
# printf so a record's command line cannot satisfy a playback assertion.
now_ms() { python3 -c 'import time; print(time.monotonic_ns() // 1000000)'; }
started=$(now_ms)
"$bm" detach --size 100 28 --name sentinel -- sh -c '
    printf "\033[?1049h\033[2J\033[4;7HREC_%s\033[7;16H" START
    read -r next
    printf "\033[2J\033[9;18HREC_%s\033[12;22H" FINISH
    read -r last'
"$bm" wait sentinel --match REC_START --timeout 5000
# Hold the first picture across the quarter-point seek, allowing for a
# slow process launch before the first byte and several recording beats.
quiet=$((3 * ($(now_ms) - started) + 900))
"$bm" wait sentinel --idle "$quiet" --timeout "$((quiet + 5000))"
"$bm" send sentinel -k Enter
"$bm" wait sentinel --match REC_FINISH --timeout 5000
"$bm" wait sentinel --idle 150 --timeout 5000

check_frame() {
    see "$1"
    "$bm" screenshot "$host" --json >"$root/frame.json"
    python3 - "$root/frame.json" "$1" "$host" <<'PY'
import json, sys
frame = json.load(open(sys.argv[1]))
marker, host = sys.argv[2:]
lines = frame["lines"]
# In-pane playback uses the final pane row for the transport. The two
# manager views have a separate transport row below the recorded grid.
body = 27 if host == "pane" else 28
expected = [""] * body
first = marker == "REC_START"
expected[3 if first else 8] = " " * (6 if first else 17) + marker
assert lines[:body] == expected, (host, lines)
row, col = (6, 15) if first else (11, 21)
assert frame["cursor"] == {"row": row, "col": col, "visible": True}, (host, frame["cursor"])
assert "PAUSED" in lines[body], (host, lines)
PY
}

for host in embedded standalone pane; do
    case "$host" in
        embedded)
            "$bm" detach --size 100 30 --name "$host" -- "$bm" shell --name source /bin/sh
            see '≡'
            send -k C-Space r
            see 'Record Manager'
            send --text /sentinel -k Enter
            see 'filter sentinel'
            see 'p Play'
            send -k p
            see PAUSED
            ;;
        standalone)
            "$bm" detach --size 100 29 --name "$host" -- "$bm" manager play sentinel
            see PAUSED
            ;;
        pane)
            "$bm" detach --size 100 28 --name "$host" -- "$bm" attach sentinel
            see REC_FINISH
            send -k C-Space ','
            see 'Esc Live'
            ;;
    esac
    send -k End
    see PAUSED
    check_frame REC_FINISH
    # Read the actual filled seek track, whose width differs across players.
    point=$(python3 - "$root/frame.json" <<'PY'
import json, sys
lines = json.load(open(sys.argv[1]))["lines"]
row, line = next((y, line) for y, line in enumerate(lines) if "PAUSED" in line)
print(line.index("█") + line.count("█") // 4, row, sep=",")
PY
)
    send --mouse "click,$point"
    check_frame REC_START
    send -k End
    check_frame REC_FINISH
    send -k q
    echo "$host playback restored both recorded frames and cursors"
done
