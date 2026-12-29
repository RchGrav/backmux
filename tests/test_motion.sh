# Compare the settled pane geometry with the size reported by the program.
test_motion_geometry() {
  local b="$BACKMUX_TEST_BIN" child
  "$b" config set slide on || return 1
  "$b" config set fx-speed slow || return 1
  cat >"$HOME/motion.py" <<'PY'
import os, signal

def draw(*args):
    cols, rows = os.get_terminal_size()
    with open(os.path.expanduser("~/splits"), "a") as log:
        print(cols, rows, file=log)
    print(f"\033[H\033[2JSize {cols}x{rows}", flush=True)

signal.signal(signal.SIGWINCH, draw)
draw()
while True:
    signal.pause()
PY
  "$b" -dt --name moving --size 100 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name left bash --norc || return 1
  "$b" wait moving --match left --timeout 5000 || return 1
  "$b" send moving -k C-Space -k Enter || return 1
  "$b" wait moving --regex '[┲┱]' --timeout 5000 || return 1
  "$b" wait moving --idle 200 --timeout 5000 || return 1
  "$b" send left 'exec python3 ~/motion.py' --enter || return 1
  "$b" wait moving --match 'Size 49x28' --timeout 5000 || return 1
  "$b" send moving --text $'\033[<0;50;6M\033[<32;71;6M\033[<0;71;6m' || return 1
  "$b" wait moving --match 'Size 70x28' --timeout 5000 || return 1
  "$b" send moving -k C-Space -k = || return 1
  "$b" wait moving --regex '^Size 49x28 +[┃│]' --timeout 4000 || return 1
  "$b" wait moving --idle 200 --timeout 5000 || return 1
  "$b" send moving -k C-Space -k = || return 1
  "$b" wait moving --match 'Size 70x28' --timeout 4000 || return 1
  "$b" wait moving --idle 200 --timeout 5000 || return 1
  [ "$(cat "$HOME/splits")" = $'49 28\n70 28\n49 28\n70 28' ] || { cat "$HOME/splits" >&2; return 1; }
  "$b" send moving --text $'\033[<0;4;1M' || return 1
  "$b" send moving --text $'\033[<0;4;1m' || return 1
  "$b" wait moving --match 'Size 100x13' --timeout 4000 || return 1
  "$b" wait moving --idle 200 --timeout 5000 || return 1
  "$b" send moving --text $'\033[<0;15;15M\033[<32;15;10M\033[<0;15;10m' || return 1
  "$b" wait moving --match 'Size 100x8' --timeout 4000 || return 1
  "$b" wait moving --idle 200 --timeout 5000 || return 1
  "$b" send moving --text $'\033[<0;4;1M\033[<0;4;1m' || return 1
  "$b" wait moving --match 'Size 70x28' --timeout 4000 || return 1
  "$b" wait moving --idle 200 --timeout 5000 || return 1
  "$b" send moving -k C-Space -k Enter || return 1
  "$b" send moving 'exec python3 ~/motion.py' --enter || return 1
  "$b" wait moving --regex '(│|┃)Size [0-9]+x1[0-9]' --timeout 4000 || { "$b" screenshot moving >&2; return 1; }
  child=$("$b" ps | awk 'NR==2{print $NF}') || return 1
  "$b" swap "$child" w9A || return 1
  "$b" send moving -k C-Space -k 1 || return 1
  "$b" wait moving --match 'Size 70x28' --timeout 5000 || return 1
  "$b" send moving -k C-Space -k 9 || return 1
  "$b" wait moving --regex '[│┃]Size 100x28' --timeout 5000 || return 1
  "$b" wait moving --match 'Size 100x28' --timeout 5000 || return 1
  "$b" send moving -k C-Space -k 1 || return 1
  "$b" wait moving --match 'Size 70x28' --timeout 5000 || return 1
  "$b" swap "$child" w2A || return 1
  "$b" send moving -k C-Space -k Z -k Right || return 1
  "$b" wait moving --regex '^Size 32x28 .*Size 33x28' --timeout 5000 || return 1
  "$b" end moving left "$child" >/dev/null 2>&1 || true
}

# Use the panel controls so even narrow panes can be rotated.
test_motion_orientations() {
  local b="$BACKMUX_TEST_BIN" dir="$HOME/.config/backmux/layouts" state x c col widths
  mkdir -p "$dir" || return 1
  printf '# Backmux layout 7\nview 0 0 4 2\npane 1A ma\npane 1D mb\npane 2A mc\npane 2D md\n' >"$dir/start4" || return 1
  actor_chown "$HOME/.config" || return 1
  "$b" -dt --name motion --size 100 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name first /bin/sh || return 1
  "$b" wait motion --match first --timeout 5000 || return 1
  "$b" layout load start4 || return 1
  "$b" send motion -k C-Space -k w || return 1
  "$b" wait motion --match 'Window Panel' --timeout 5000 || return 1
  "$b" wait motion --regex '\[\|\].*\[\|\]' --timeout 5000 || return 1
  # The Window Panel follows the configured map on the bar. Locate each
  # control in the displayed panel instead of assuming a fixed bar offset.
  local first second
  read -r first second < <("$b" screenshot motion | python3 -c 'import re,sys
row=sys.stdin.readlines()[10]
print(*(m.start()+2 for m in re.finditer(r"\[\|\]",row)))') || return 1
  [ -n "$first" ] && [ -n "$second" ] || return 1
  for state in "0 58" "$first 42" "$second 62" "$first 38"; do
    read -r x c <<<"$state"
    if [ "$x" -ne 0 ]; then
      "$b" send motion --text "$(printf '\033[<0;%d;11M\033[<0;%d;11m' "$x" "$x")" || return 1
      "$b" wait motion --idle 160 --timeout 4000 || return 1
    fi
    col=$("$b" screenshot motion | sed -n '2p' | python3 -c 'import sys
print(1 + min((i for i,x in enumerate(sys.stdin.readline()) if x in "│┃"), key=lambda i: abs(i-49)))') || return 1
    "$b" send motion --text "$(printf '\033[<0;%d;6M\033[<32;%d;6M\033[<0;%d;6m' "$col" "$c")" || return 1
    "$b" wait motion --idle 160 --timeout 4000 || return 1
  done
  "$b" layout save keep4 || return 1
  [ "$(grep -c '^split ' "$dir/keep4")" = 4 ] || { cat "$dir/keep4" >&2; return 1; }
  "$b" layout load start4 && "$b" layout load keep4 || return 1
  for state in "0 18/18/62/62" "$second 28/28/20/21" "$first 41/41/28/29" "$second 61/61/38/38" "$first 18/18/62/62"; do
    read -r x widths <<<"$state"
    if [ "$x" -ne 0 ]; then
      "$b" send motion --text "$(printf '\033[<0;%d;11M\033[<0;%d;11m' "$x" "$x")" || return 1
    fi
    "$b" wait motion --idle 160 --timeout 4000 || return 1
    [ "$(pane_cols ma)/$(pane_cols mb)/$(pane_cols mc)/$(pane_cols md)" = "$widths" ] ||
      { echo "Expected widths $widths" >&2; "$b" screenshot motion >&2; return 1; }
  done
  "$b" end motion ma mb mc md first >/dev/null 2>&1 || true
}

test_motion_swap() {
  local b="$BACKMUX_TEST_BIN" right
  "$b" config set slide on || return 1
  "$b" -dt --name switch --size 101 30 -- env BACKMUX_TEST_SLIDE_MS=900 "$BACKMUX_TEST_REAL_BIN" shell --name front bash --norc || return 1
  "$b" wait switch --match front --timeout 5000 || return 1
  "$b" send switch -k C-Space -k Enter || return 1
  "$b" wait switch --regex '[┲┱]' --timeout 5000 || return 1
  right=$("$b" ps | awk 'NR==2{print $NF}') || return 1
  "$b" swap "$right" w1B || return 1
  "$b" send front 'clear; echo FOREGROUND; exec cat' --enter || return 1
  "$b" send "$right" 'clear; echo BACKGROUND; exec cat' --enter || return 1
  "$b" wait switch --regex '^FOREGROUND +(│|┃)BACKGROUND' --timeout 4000 || { "$b" screenshot switch >&2; return 1; }
  "$b" send switch --text $'\033[<0;5;4M\033[<0;5;4m\033[1;7C' || return 1
  "$b" wait switch --regex '┏.*┓' --timeout 4000 || { "$b" screenshot switch --ruler >&2; return 1; }
  "$b" wait switch --regex '┃FOREGROUND {40}┃' --timeout 4000 || { "$b" screenshot switch >&2; return 1; }
  "$b" wait switch --regex '^BACKGROUND {40}(│|┃)FOREGROUND *$' --timeout 4000 || return 1
  "$b" end switch front "$right" >/dev/null 2>&1 || true
}

test_motion_controls() {
  local b="$BACKMUX_TEST_BIN" dir="$HOME/.config/backmux/layouts"
  mkdir -p "$dir" || return 1
  printf '# Backmux layout 7\nview 0 0 3 3\npane 1A ga\npane 1D gb\npane 5A gc\n' >"$dir/diag" || return 1
  actor_chown "$HOME/.config" || return 1
  "$b" -dt --name motion --size 120 36 -- "$BACKMUX_TEST_REAL_BIN" shell --name first /bin/sh || return 1
  "$b" wait motion --match first --timeout 5000 || return 1
  "$b" layout load diag || return 1
  "$b" wait motion --regex '\[\|\] (─|━) 5A' --timeout 5000 || return 1
  "$b" wait motion --regex '\[\|\] (─|━) 1A' --timeout 5000 || return 1
  "$b" send motion --text $'\033[<0;84;1M\033[<0;84;1m' || return 1
  "$b" wait motion --regex '\[-\] (─|━) 5A' --timeout 5000 || return 1
  "$b" wait motion --regex '\[\|\] (─|━) 1A' --timeout 5000 || return 1
  [ "$(pane_cols gc)" = 120 ] || return 1
  printf '# Backmux layout 7\nview 0 0 2 2\npane 1A ga\npane 1B gb\npane 1C gc\npane 1D first\n' >"$dir/quad4" || return 1
  "$b" config set slide off || return 1
  "$b" layout load quad4 || return 1
  "$b" wait motion --idle 160 --timeout 4000 || return 1
  "$b" send motion --mouse press,59,17 --mouse drag,39,11 --mouse release,39,11 || return 1
  "$b" wait motion --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)/$(pane_rows ga)" = 39/10 ] || { echo "4-way drag got $(pane_cols ga)/$(pane_rows ga)" >&2; return 1; }
  "$b" send motion --mouse click,80,5 || return 1
  "$b" wait motion --match '━ 1B ━' --timeout 4000 || return 1
  "$b" send motion --mouse click,39,5 --mouse click,39,5 || return 1
  "$b" wait motion --idle 160 --timeout 4000 || return 1
  [ "$(pane_cols ga)" = 59 ] && out_has '━ 1B ━' "$b" screenshot motion || { "$b" screenshot motion >&2; return 1; }
  "$b" end motion ga gb gc first >/dev/null 2>&1 || true
}

check_motion_rows() {
  local got
  "$BACKMUX_TEST_BIN" wait motion --idle 160 --timeout 4000 || return 1
  got="$(pane_rows ga)/$(pane_rows gb)/$(pane_rows gc)"
  [ "$got" = "$1" ] || { echo "Expected $1 rows, got $got" >&2; return 1; }
}

test_motion_ratios() {
  local b="$BACKMUX_TEST_BIN" dir="$HOME/.config/backmux/layouts"
  mkdir -p "$dir" || return 1
  printf '# Backmux layout 7\nview 0 0 2 4\nwide 1\npane 1A ga\npane 1D gb\npane 4D gc\n' >"$dir/stack" || return 1
  actor_chown "$HOME/.config" || return 1
  "$b" -dt --name motion --size 252 70 -- "$BACKMUX_TEST_REAL_BIN" shell --name first /bin/sh || return 1
  "$b" wait motion --match first --timeout 5000 || return 1
  "$b" layout load stack || return 1
  check_motion_rows 16/16/34 || return 1
  "$b" send motion -k C-Space -k = || return 1
  check_motion_rows 16/16/34 || return 1
  "$b" send motion --text $'\033[<0;20;35M\033[<32;20;39M\033[<32;20;43M\033[<32;20;47M\033[<0;20;47m' || return 1
  check_motion_rows 22/22/22 || return 1
  "$b" layout save thirds || return 1
  "$b" resize motion 252 71 || return 1
  check_motion_rows 22/22/23 || return 1
  "$b" resize motion 252 72 || return 1
  check_motion_rows 22/23/23 || return 1
  "$b" resize motion 252 73 || return 1
  check_motion_rows 23/23/23 || return 1
  "$b" resize motion 252 70 || return 1
  check_motion_rows 22/22/22 || return 1
  "$b" resize motion 150 94 || return 1
  check_motion_rows 30/30/30 || return 1
  "$b" send motion --text $'\033[<0;20;32M\033[<32;20;22M\033[<0;20;22m' || return 1
  check_motion_rows 20/40/30 || return 1
  "$b" send motion --text $'\033[<0;20;63M\033[<32;20;55M\033[<32;20;48M\033[<0;20;48m' || return 1
  check_motion_rows 15/30/45 || return 1
  "$b" resize motion 252 70 || return 1
  check_motion_rows 11/22/33 || return 1
  "$b" layout load thirds || return 1
  check_motion_rows 22/22/22 || return 1
  "$b" end motion ga gb gc first >/dev/null 2>&1 || true
}

# Both jobs report the size the kernel gives them. The incoming pane must
# report its final size while its left edge is still moving.
test_motion_overlap() {
  local b="$BACKMUX_TEST_BIN" dir="$HOME/.config/backmux/layouts" name
  export BACKMUX_TEST_SLIDE_MS=1000
  mkdir -p "$dir" || return 1
  printf '# Backmux layout 7\nview 0 0 2 2\npane 1A west\npane 2A east\n' >"$dir/border" || return 1
  cat >"$HOME/size.py" <<'PY'
import os, signal, sys
def draw(*args):
    print("\033[H\033[2J" + sys.argv[1], os.get_terminal_size().columns, flush=True)
signal.signal(signal.SIGWINCH, draw)
draw()
while True:
    signal.pause()
PY
  actor_chown "$HOME/.config" || return 1
  "$b" config set slide on || return 1
  "$b" -dt --name moving --size 101 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name first bash --norc || return 1
  "$b" wait moving --match first --timeout 5000 || return 1
  "$b" layout load border || return 1
  for name in west east; do
    "$b" send "$name" "exec python3 ~/size.py $name" --enter || return 1
    "$b" wait "$name" --regex "^$name [0-9]+" --timeout 5000 || return 1
  done
  "$b" wait moving --match 'west 101' --timeout 5000 || return 1
  "$b" send moving -k M-Right || return 1
  "$b" wait moving --regex '^west 50 {43}┃east 50' --timeout 5000 || { "$b" screenshot moving >&2; return 1; }
  "$b" send moving -k M-Right || return 1
  "$b" wait moving --regex '^ +┃east 101' --timeout 5000 || { "$b" screenshot moving >&2; return 1; }
  "$b" wait moving --regex '^east 101' --timeout 5000 || return 1
  "$b" wait west --regex '^west 50' --timeout 5000 || return 1
  "$b" end moving west east first >/dev/null 2>&1 || true
}

test_motion_zoom() {
  local b="$BACKMUX_TEST_BIN"
  "$b" config set slide on || return 1
  "$b" -dt --name moving --size 101 30 -- env BACKMUX_TEST_SLIDE_MS=600 "$BACKMUX_TEST_REAL_BIN" shell --name left /bin/sh || return 1
  "$b" wait moving --match left --timeout 5000 || return 1
  "$b" send moving -k C-Space -k Enter || return 1
  "$b" wait moving --regex '[┲┱]' --timeout 5000 || return 1
  cat >"$HOME/zoom.py" <<'PY'
import os, signal

def draw(*args):
    cols, rows = os.get_terminal_size()
    with open(os.path.expanduser("~/sizes"), "a") as log:
        print(cols, rows, file=log)
    os.write(1, f"\033[H\033[2JZoomSize {cols}x{rows}".encode())

os.write(1, b"\033[?1049h")
signal.signal(signal.SIGWINCH, draw)
draw()
while True:
    signal.pause()
PY
  "$b" send moving 'exec python3 ~/zoom.py' --enter || return 1
  "$b" wait moving --match 'ZoomSize 50x28' --timeout 5000 || return 1

  # FluiTTY RC2 §5 & V06: Mid-flight zoom sends 0 intermediate PTY resizes, and
  # reversing halfway before settle emits 0 SIGWINCH proposals!
  "$b" send moving -k C-Space -k z || return 1
  "$b" wait moving --regex '^.{4,45}[┃│]ZoomSize 50x28' --timeout 4000 || return 1
  "$b" send moving -k C-Space -k z || return 1
  "$b" wait moving --idle 250 --timeout 5000 || return 1
  [ "$(cat "$HOME/sizes")" = '50 28' ] || { cat "$HOME/sizes" >&2; return 1; }

  # Settled FitApplication zoom commits 1 final resize per settled transition.
  "$b" send moving -k C-Space -k z || return 1
  "$b" wait moving --regex '^.{4,45}[┃│]ZoomSize 50x28' --timeout 4000 || return 1
  "$b" wait moving --match 'ZoomSize 101x28' --timeout 5000 || return 1
  "$b" wait moving --idle 250 --timeout 5000 || return 1

  "$b" send moving -k C-Space -k z || return 1
  "$b" wait moving --regex '^.{4,45}[┃│].*ZoomSize 101x28' --timeout 4000 || return 1
  "$b" wait moving --match 'ZoomSize 50x28' --timeout 5000 || return 1
  "$b" wait moving --idle 250 --timeout 5000 || return 1
  [ "$(cat "$HOME/sizes")" = $'50 28\n101 28\n50 28' ] || { cat "$HOME/sizes" >&2; return 1; }

  # V06 KeepResolution: full settled maximize + restore issues 0 PTY resizes!
  BACKMUX_ID=moving "$b" send --mux --viewport zoom,keep || return 1
  "$b" send moving -k C-Space -k z || return 1
  "$b" wait moving --match 'ZOOM' --timeout 4000 || return 1
  "$b" wait moving --idle 250 --timeout 5000 || return 1
  "$b" send moving -k C-Space -k z || return 1
  "$b" wait moving --idle 250 --timeout 5000 || return 1
  [ "$(cat "$HOME/sizes")" = $'50 28\n101 28\n50 28' ] || { cat "$HOME/sizes" >&2; return 1; }
}

test_zoomed_terminal_resize() {
  local b="$BACKMUX_TEST_BIN" dir="$HOME/.config/backmux/layouts" pair width height
  mkdir -p "$dir" || return 1
  printf '# Backmux layout 7\nview 0 0 6 6\npane 1A one\npane 9A nine\npane 9D target\n' >"$dir/full" || return 1
  cat >"$HOME/size.py" <<'PY'
import os, signal, sys

def resized(*args):
    cols, rows = os.get_terminal_size()
    print(f"\033[2J\033[H9D size {cols}x{rows}", flush=True)

signal.signal(signal.SIGWINCH, resized)
resized()
for line in sys.stdin:
    print("Received", line.strip(), flush=True)
PY
  actor_chown "$HOME/.config" || return 1
  "$b" config set slide off || return 1
  "$b" -dt --name host --size 156 48 -- "$BACKMUX_TEST_REAL_BIN" shell --name first /bin/sh || return 1
  "$b" wait host --match first --timeout 5000 || return 1
  "$b" layout load full || return 1
  "$b" wait host --match target --timeout 4000 || return 1
  "$b" send host --mouse 'press,148,43' --mouse 'release,148,43' -k C-Space -k z || return 1
  "$b" wait host --regex '9D .*ZOOM.*target' --timeout 4000 || return 1
  "$b" send target 'exec python3 ~/size.py' --enter || return 1
  "$b" wait host --match '9D size 156x46' --timeout 4000 || return 1
  for pair in 84x27 156x48 35x10 155x50; do
    width=${pair%x*}
    height=${pair#*x}
    "$b" resize host "$width" "$height" || return 1
    "$b" wait host --match "9D size ${width}x$((height - 2))" --timeout 4000 || return 1
    "$b" screenshot host | grep -q '9D .*target' || { "$b" screenshot host >&2; return 1; }
    "$b" send host "$pair" --enter || return 1
    "$b" wait host --match "Received $pair" --timeout 3000 || return 1
  done
  "$b" send host -k C-Space -k z || return 1
  "$b" wait host --regex '1A .*one.*9A .*nine.*9D .*target' --timeout 4000 || return 1
}

test_motion_zone() {
  local b="$BACKMUX_TEST_BIN"
  "$b" config set slide on || return 1
  # A slide would take longer than either deadline.
  "$b" -dt --name host --size 150 50 -- env BACKMUX_TEST_SLIDE_MS=10000 \
    "$BACKMUX_TEST_REAL_BIN" shell --name first /bin/sh || return 1
  "$b" wait host --match first --timeout 5000 || return 1
  "$b" send first "echo ZONE'_READY'" --enter || return 1
  "$b" wait host --match ZONE_READY --timeout 5000 || return 1
  "$b" send host -k C-Space -k t || return 1
  "$b" wait host --match 'Terminal zones' --timeout 5000 || return 1
  "$b" send host -k Right || return 1
  "$b" wait host --match 'No processes here' --timeout 2000 || { "$b" screenshot host >&2; return 1; }
  "$b" send host -k Left || return 1
  "$b" wait host --match ZONE_READY --timeout 2000 || { "$b" screenshot host >&2; return 1; }
}

test_motion_alt_resize() {
  local b="$BACKMUX_TEST_BIN" dir="$HOME/.config/backmux/layouts" width
  "$b" config set slide off || return 1
  mkdir -p "$dir" || return 1
  printf '# Backmux layout 7\nview 0 0 2 2\npane 1A grid\n' >"$dir/gridlayout" || return 1
  actor_chown "$HOME/.config" || return 1
  # Enter the alternate screen before attaching. Leave the grid unchanged
  # on SIGWINCH so a delayed redraw cannot hide a wrapped row.
  "$b" -dt --name grid --size 100 18 -- python3 -c '
import os, signal
digits = "".join(str(j % 10) for j in range(4, 100))
grid = "".join(f"\033[{i};1HR{i:02d}:{digits}" for i in range(1, 14))
os.write(1, ("\033[?1049h" + grid + "\033[14;1HREADY").encode())
signal.pause()' || return 1
  "$b" wait grid --match READY --timeout 4000 || return 1
  "$b" -dt --name host --size 100 20 -- "$BACKMUX_TEST_REAL_BIN" shell --name first /bin/sh || return 1
  "$b" wait host --match first --timeout 4000 || return 1
  "$b" layout load gridlayout || return 1
  "$b" wait host --match READY --timeout 4000 || return 1
  for width in 99 97 96; do
    "$b" resize host "$width" 20 || return 1
    "$b" wait host --regex "^R01:[0-9]{$((width - 4))}$" --timeout 4000 || return 1
    "$b" screenshot host --json | python3 -c '
import json, sys
digits = "".join(str(j % 10) for j in range(4, int(sys.argv[1])))
rows = json.load(sys.stdin)["lines"][1:14]
assert rows == [f"R{i:02d}:{digits}" for i in range(1, 14)], rows
' "$width" || return 1
  done
}
