#!/usr/bin/env bash
# Wave 2B integration checks for BM-39 (non-destructive zoom + Add to bar),
# BM-38 (Window Panel right-click create/attach + double-click zoom),
# BM-41 (mux-first default bar, ' ☰ ' Menu, Button Manager + persistence),
# and BM-35 (Pin toggle, auto-dodge/shelve into Shelf (N), manual shelve/unshelve).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_wave2b_ergonomics: SKIP (requires Unix sockets)"
    exit 0
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$root/backmux-test}"
BM="$(cd "$(dirname "$BM")" && pwd)/$(basename "$BM")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm-wave2b.XXXXXXXX")"
export HOME="$tmp" XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_AGENT_REGISTRY_FILE="$tmp/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_TOKEN BACKMUX_RUN_ID BACKMUX_PARENT BACKMUX_STORE

cleanup() {
    local id
    for id in $("$BM" ps -q 2>/dev/null || true); do
        "$BM" kill "$id" >/dev/null 2>&1 || true
        "$BM" wait "$id" --exit --timeout 4000 >/dev/null 2>&1 || true
    done
    cd "$root"
    python3 -c 'import shutil, sys; shutil.rmtree(sys.argv[1], ignore_errors=True)' "$tmp"
}
trap cleanup EXIT

fail() { echo "test_wave2b_ergonomics: FAIL: $*" >&2; exit 1; }
bm() { env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_TOKEN -u BACKMUX_RUN_ID "$BM" "$@"; }

mkdir -p "$tmp/project"
cd "$tmp/project"
git init -q
printf '{"version":"test","agents":[]}\n' > "$BACKMUX_AGENT_REGISTRY_FILE"
bm config set wizard skipped >/dev/null
bm config set chat-name tester >/dev/null

# Start isolated compositor at 120x40 with 1 shell pane.
bm detach --name host --size 120 40 -- "$BM" shell --name p1 /bin/sh >/dev/null
bm wait host --match '  ≡  ' --timeout 6000 >/dev/null || { bm screenshot host >&2; fail "bar missing"; }

# ---- BM-41: minimal default bar (Menu + hideable Braille maps only) --------
bar="$(bm screenshot host | tail -1)"
[[ "$bar" == "  ≡  ⠁⠀ ⠁⠀"* ]] || fail "expected ' ≡  ⠁⠀ ⠁⠀' minimal bar, got: $bar"
! [[ "$bar" == *" Info "* || "$bar" == *" Records "* || "$bar" == *" Todo "* || "$bar" == *" Agents "* || "$bar" == *" Effects "* || "$bar" == *"agents and setup"* ]] || fail "default bar has unwanted clutter: $bar"

# Open ' ≡ ' Menu by clicking it, then open Button Manager via 'b'.
bm send host --mouse click,2,39 >/dev/null
bm wait host --match 'Buttons...' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Menu did not open"; }
bm send host --text 'b' >/dev/null
bm wait host --match 'Button Manager' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Button Manager did not open"; }
# Move to Todo (index 11) and Info (index 2) and toggle visible, then hide/restore Windows panel (index 16).
bm send host -k Down -k Down -k Space >/dev/null
for _ in $(seq 1 9); do bm send host -k Down >/dev/null; done
bm send host -k Space >/dev/null
for _ in $(seq 1 5); do bm send host -k Down >/dev/null; done
bm send host -k Space >/dev/null # hide Windows panel (Braille)
sleep 0.15
bm send host -k Escape >/dev/null
bm wait host --match ' Todo ' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Todo button did not appear after enabling"; }
cfg="$(bm config get bar-layout 2>/dev/null || true)"
[[ "$cfg" == *"todo"* && "$cfg" != *"windows"* && "$cfg" == *"zones"* ]] || fail "bar-layout did not persist todo/hidden windows: '$cfg'"
# Restore Windows panel and confirm Braille pair stays rightmost in Left group (after Info and Todo).
bm send host --mouse click,2,39 >/dev/null
bm wait host --match 'Buttons...' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Menu did not reopen"; }
bm send host --text 'b' >/dev/null
bm wait host --match 'Button Manager' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Button Manager did not reopen"; }
for _ in $(seq 1 16); do bm send host -k Down >/dev/null; done
bm send host -k Space -k Escape >/dev/null
bm wait host --match '⠁⠀ ⠁⠀' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Windows panel Braille button did not return"; }
bar="$(bm screenshot host | tail -1)"
python3 - "$bar" <<'PY' || fail "Braille pair must remain rightmost in Left group"
import sys
bar = sys.argv[1]
todo_i = bar.find("Todo")
info_i = bar.find("Info")
braille = [i for i, ch in enumerate(bar) if 0x2800 <= ord(ch) <= 0x28ff]
assert todo_i >= 0 and info_i >= 0 and braille, f"missing tokens in {bar!r}"
assert braille[0] > max(todo_i, info_i), f"braille {braille} not right of Todo({todo_i})/Info({info_i}) in {bar!r}"
PY

# ---- Menu -> Settings live switching, Actions popup & persistence ---------
bm send host --mouse click,2,39 >/dev/null
bm wait host --match 'Settings' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Menu missing Settings"; }
bm send host --text 'p' >/dev/null
bm wait host --match 'Show Actions popup' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Settings window did not open"; }
bm screenshot host | grep -q 'Confirm ending panes' || { bm screenshot host >&2; fail "Settings missing Confirm ending panes"; }
# Toggle Actions popup on and verify wide Actions popup with 'Esc to abort'.
bm send host -k Space >/dev/null
bm send host -k Escape >/dev/null
bm send host -k C-Space >/dev/null
bm wait host --match 'Esc to abort' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Actions popup did not open"; }
bm screenshot host | grep -q ' Actions ' || { bm screenshot host >&2; fail "Actions popup missing title"; }
bm send host -k Escape >/dev/null
# Turn Actions popup back off, then switch prefix key to Ctrl-A.
bm send host --mouse click,2,39 >/dev/null
bm wait host --match 'Settings' --timeout 5000 >/dev/null || fail "Menu did not reopen for Settings"
bm send host --text 'p' >/dev/null
bm wait host --match 'Show Actions popup' --timeout 5000 >/dev/null || fail "Settings did not reopen"
bm send host -k Space -k Down -k Down -k Down -k Enter >/dev/null
bm wait host --match 'Prefix key set to Ctrl-A' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Prefix Key switch notice missing"; }
[ "$(bm config get prefix-key)" = "ctrl-a" ] || fail "prefix-key did not persist ctrl-a"
bm send host -k Escape >/dev/null
bm send host -k C-a --text '?' >/dev/null
bm wait host --match 'Press a key   Esc to dismiss' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Ctrl-A ? did not open Help"; }
bm send host -k Escape >/dev/null
# Switch back to default Ctrl-Space via Settings -> r.
bm send host --mouse click,2,39 >/dev/null
bm wait host --match 'Settings' --timeout 5000 >/dev/null || fail "Menu did not open for reset"
bm send host --text 'p' >/dev/null
bm wait host --match 'Show Actions popup' --timeout 5000 >/dev/null || fail "Settings did not reopen"
bm send host --text 'r' >/dev/null
bm wait host --match 'Prefix key set to Ctrl-Space' --timeout 5000 >/dev/null || fail "Prefix reset notice missing"
bm send host -k Escape >/dev/null
if bm config get prefix-key >/dev/null 2>&1; then fail "prefix-key should be unset after reset"; fi

# ---- BM-38 + BM-39: Window Panel right-click create, double-click zoom, Add to bar ----
bm send host -k C-Space -k w >/dev/null
bm wait host --match 'Window Panel' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Window Panel did not open"; }

# Right-click empty Window 2 cell (top-middle window inside panel).
read -r cx cy < <(bm screenshot host | python3 -c '
import sys
rows = sys.stdin.read().splitlines()
for y, r in enumerate(rows):
    if "Window Panel" in r:
        x0 = r.index("Window Panel")
        # Window 2 top-left subquad inside panel body (3x2 grid of 8-col quads, offset 1)
        print(x0 + 1 + 16 + 3, y + 2)
        break')
bm send host --mouse "press,$cx,$cy,right" --mouse "release,$cx,$cy,right" >/dev/null || \
  bm send host --mouse "click,$cx,$cy" >/dev/null
# Also verify via right-click button=2 SGR directly in case --mouse parser syntax differs:
if ! bm screenshot host | grep -q 'New terminal'; then
  bm send host --text $'\033[<2;'"$((cx + 1));$((cy + 1))M" >/dev/null
  bm send host --text $'\033[<2;'"$((cx + 1));$((cy + 1))m" >/dev/null
fi
bm wait host --match 'New terminal' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "empty window right-click menu missing New terminal"; }
bm screenshot host | grep -q 'Attach...' || { bm screenshot host >&2; fail "empty window right-click menu missing Attach..."; }
bm send host -k Enter >/dev/null
sleep 0.4
# Confirm a second pane spawned!
pcount="$(bm ps -q | wc -l | tr -d ' ')"
[ "$pcount" -ge 2 ] || fail "expected >=2 panes after New terminal in empty window, got $pcount"

# Right-click p1 inside Window Panel (Window 1 top-left subquad) to Add to bar.
read -r p1x p1y < <(bm screenshot host | python3 -c '
import sys
rows = sys.stdin.read().splitlines()
for y, r in enumerate(rows):
    if "Window Panel" in r:
        print(r.index("Window Panel") + 4, y + 2)
        break')
bm send host --text $'\033[<2;'"$((p1x + 1));$((p1y + 1))M" >/dev/null
bm send host --text $'\033[<2;'"$((p1x + 1));$((p1y + 1))m" >/dev/null
bm wait host --match 'Add to bar' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "pane right-click menu missing Add to bar"; }
bm send host --text 'b' >/dev/null || true
bm send host -k Down -k Enter >/dev/null
sleep 0.2
bar="$(bm screenshot host | tail -1)"
[[ "$bar" =~ " p1"($|" ") ]] || fail "pinned p1 missing from bar center after Add to bar: $bar"

# ---- BM-35: Pin toggle, manual Shelve (−) -> left-side 1-click pill ------
# Shelve the open Window Panel using its '−' title-bar control.
read -r sx sy < <(bm screenshot host | python3 -c '
import sys
rows = sys.stdin.read().splitlines()
for y, r in enumerate(rows):
    if "Window Panel" in r and "−" in r:
        print(r.index("−"), y)
        break')
[ -n "${sx:-}" ] || { bm screenshot host >&2; fail "Window Panel missing − shelve control"; }
bm send host --mouse "press,$sx,$sy" --mouse "release,$sx,$sy" >/dev/null
bm wait host --match ' Window Panel ' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "left-side Window Panel pill did not appear after shelving"; }

# Verify pill is on the left side and 1 click restores Window Panel directly.
read -r shx shy < <(bm screenshot host | python3 -c '
import sys
rows = sys.stdin.read().splitlines()
bar = rows[-1]
i = bar.index("Window Panel")
assert i < 50, f"Window Panel pill not on left side: {bar!r}"
print(i + 2, len(rows) - 1)')
bm send host --mouse "click,$shx,$shy" >/dev/null
bm wait host --match 'Window Panel · zone' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Window Panel did not unshelve in 1 click"; }

# Pin Window Panel via ◇ title-bar control and verify ◈ appears.
read -r px py < <(bm screenshot host | python3 -c '
import sys
rows = sys.stdin.read().splitlines()
for y, r in enumerate(rows):
    if "Window Panel" in r and "◇" in r:
        print(r.index("◇"), y)
        break')
[ -n "${px:-}" ] || { bm screenshot host >&2; fail "Window Panel missing ◇ pin control"; }
bm send host --mouse "press,$px,$py" --mouse "release,$px,$py" >/dev/null
bm wait host --match '◈' --timeout 5000 >/dev/null || { bm screenshot host >&2; fail "Pin control did not switch ◇ -> ◈"; }

echo "test_wave2b_ergonomics: PASS"
