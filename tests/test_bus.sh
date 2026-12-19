# The machine's bus (docs/linked-workspaces.md, section 4): the first
# terminal takes the bus lock and makes the socket; a later terminal
# connects to it; when the first exits, the later one takes the lock.
# Sourced by tests/test_backmux.sh, which calls register_bus_tests.

bus_dir() { printf '%s/.local/state/backmux/bus' "$HOME"; }
# The pid of the copy that holds the bus, as its lock file says.
bus_holder() { awk '{print $1; exit}' "$(bus_dir)/lock" 2>/dev/null; }
# The terminals' pids, from their pane lists (chat/mux.PID).
mux_pids() {
  local f
  for f in "$HOME"/.local/state/backmux/chat/mux.*; do
    [ -f "$f" ] || continue
    case "${f##*/}" in mux.*.*) ;; mux.*) printf '%s\n' "${f##*/mux.}" ;; esac
  done
}
wait_bus_holder() {
  local i
  for i in $(seq 1 50); do [ "$(bus_holder)" = "$1" ] && return 0; sleep 0.1; done
  return 1
}
# The pid of a terminal other than $1, once its pane list is there.
wait_new_mux() {
  local i p
  for i in $(seq 1 50); do
    p=$(mux_pids | grep -vx "${1:-none}" | head -1)
    [ -n "$p" ] && { printf '%s' "$p"; return 0; }
    sleep 0.1
  done
  return 1
}

test_bus_primary_and_succession() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 p2
  "$BACKMUX_TEST_BIN" detach --name bp1 -- sh -c 'echo BP1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name bp2 -- sh -c 'echo BP2-UP; exec cat' >/dev/null || return 1
  start_term term1 bp1 100 24 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || { echo "the first terminal wrote no pane list" >&2; return 1; }
  wait_bus_holder "$p1" || { echo "the first terminal does not hold the bus: $(bus_holder), not $p1" >&2; return 1; }
  [ -S "$(bus_dir)/sock" ] || { echo "the primary made no bus socket" >&2; return 1; }
  start_term term2 bp2 100 24 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || { echo "the second terminal wrote no pane list" >&2; return 1; }
  sleep 0.3
  [ "$(bus_holder)" = "$p1" ] || { echo "the second terminal took the bus from the first: $(bus_holder)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill term1 >/dev/null || return 1
  wait_bus_holder "$p2" || { echo "the second terminal did not take the bus when the first exited: $(bus_holder), not $p2" >&2; return 1; }
  [ -S "$(bus_dir)/sock" ] || { echo "the new primary made no bus socket" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# A terminal's map as its pane list gives it: PLACE:NAME, in place order.
mux_map_of() { grep -v '^view\|^viewport\|^shown' "$HOME/.local/state/backmux/chat/mux.$1" 2>/dev/null | awk '{print $1":"$3}' | sort | tr '\n' ' '; }
wait_map_of() {
  local i
  for i in $(seq 1 50); do [ "$(mux_map_of "$1")" = "$2" ] && return 0; sleep 0.1; done
  echo "the map of terminal $1 is not \"$2\": \"$(mux_map_of "$1")\"" >&2
  return 1
}

# Two terminals have one map. The second one's panes go to a zone of its
# own; it cannot show the zone the first one shows. When the first exits,
# the second takes the bus, keeps the whole map, and can show that zone,
# connecting to its panes.
test_bus_one_map() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 p2 map
  "$BACKMUX_TEST_BIN" detach --name om1 -- sh -c 'echo OM1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name om2 -- sh -c 'echo OM2-UP; exec cat' >/dev/null || return 1
  start_term term1 om1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || { echo "the first terminal wrote no pane list" >&2; return 1; }
  wait_bus_holder "$p1" || return 1
  start_term term2 om2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || { echo "the second terminal wrote no pane list" >&2; return 1; }
  for _ in $(seq 1 50); do map=$(mux_map_of "$p1"); [ "$(wc -w <<<"$map")" = 4 ] && break; sleep 0.1; done
  [[ "$map" == "11A:om1 11D:"*" 21A:om2 21D:"* ]] || { echo "the second terminal's panes are not in zone 2 of one map: $map" >&2; return 1; }
  wait_map_of "$p2" "$map" || return 1
  out_has '┤ om1 ├' "$BACKMUX_TEST_BIN" screenshot term1 || { echo "the first terminal does not show om1" >&2; return 1; }
  out_has '┤ om2 ├' "$BACKMUX_TEST_BIN" screenshot term2 || { echo "the second terminal does not show om2" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k t || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term2 1 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'currently in use' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send term2 y || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'OM1-UP' --timeout 5000 >/dev/null || { echo "the second terminal did not take zone 1" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'OM2-UP' --timeout 5000 >/dev/null || { echo "the first terminal did not get zone 2" >&2; "$BACKMUX_TEST_BIN" screenshot term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term2 -k Escape || return 1
  wait_gone term2 'Window Panel' || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k t || return 1
  wait_gone term2 'Terminal zones' || return 1
  "$BACKMUX_TEST_BIN" kill term1 >/dev/null || return 1
  wait_bus_holder "$p2" || { echo "the second terminal did not take the bus" >&2; return 1; }
  wait_map_of "$p2" "$map" || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k t || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term2 2 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'OM2-UP' --timeout 5000 >/dev/null || { echo "the second terminal did not connect to om2 in zone 2" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# backmux swap from outside both terminals asks the primary; the swap
# changes the one map, and each process moves to the terminal that shows
# its new zone.
test_bus_swap_across_workspaces() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 p2
  "$BACKMUX_TEST_BIN" detach --name sw1 -- sh -c 'echo SW1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name sw2 -- sh -c 'echo SW2-UP; exec cat' >/dev/null || return 1
  start_term term1 sw1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  start_term term2 sw2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || return 1
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == "11A:sw1 "*" 21A:sw2 "* ]] && break; sleep 0.1; done
  env -u BACKMUX_ID "$BACKMUX_TEST_BIN" swap sw1 sw2 >/dev/null || { echo "backmux swap from outside did not reach the primary" >&2; return 1; }
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == "11A:sw2 "*" 21A:sw1 "* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p1")" == "11A:sw2 "*" 21A:sw1 "* ]] || { echo "the swap is not on the first terminal's map: $(mux_map_of "$p1")" >&2; return 1; }
  [[ "$(mux_map_of "$p2")" == "11A:sw2 "*" 21A:sw1 "* ]] || { echo "the swap is not on the second terminal's map: $(mux_map_of "$p2")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'SW2-UP' --timeout 5000 >/dev/null || { echo "the first terminal does not show sw2 after the swap" >&2; "$BACKMUX_TEST_BIN" screenshot term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term2 --match 'SW1-UP' --timeout 5000 >/dev/null || { echo "the second terminal does not show sw1 after the swap" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# With a pane in every zone, a new terminal finds no zone of its own: it
# keeps a map of its own, says so, and the first terminal's map is
# unchanged. (The bus closed inside its own callback once, and the new
# terminal crashed.)
test_bus_every_zone_in_use() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 p2 layouts full z
  "$BACKMUX_TEST_BIN" detach --name fz1 -- sh -c 'echo FZ1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name fz2 -- sh -c 'echo FZ2-UP; exec cat' >/dev/null || return 1
  start_term term1 fz1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  for _ in $(seq 1 50); do [ "$(mux_map_of "$p1" | wc -w)" = 2 ] && break; sleep 0.1; done
  # a layout of ten panes in zone 1, then one pane moved to each other zone
  layouts="$HOME/.config/backmux/layouts"
  mkdir -p "$layouts" || return 1
  { echo "# Backmux layout 7"; echo "view 0 0"; echo "pane 1A fz1"
    for z in 1 2 3 4 5 6 7 8 9; do echo "pane ${z}B fill$z"; done; } >"$layouts/nine" || return 1
  "$BACKMUX_TEST_BIN" layout load nine >/dev/null || return 1
  for z in 2 3 4 5 6 7 8 9; do "$BACKMUX_TEST_BIN" swap "fill$z" "w1Bz$z" 2>/dev/null || return 1; done
  full="11A:fz1 11B:fill1 21B:fill2 31B:fill3 41B:fill4 51B:fill5 61B:fill6 71B:fill7 81B:fill8 91B:fill9 "
  wait_map_of "$p1" "$full" || return 1
  start_term term2 fz2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || { echo "the second terminal wrote no pane list" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term2 --match "every zone is in use: this terminal's map is its own" --timeout 5000 >/dev/null || { echo "the second terminal did not say, whole, that every zone is in use" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == "11A:fz2 11D:"* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p2")" == "11A:fz2 11D:"* ]] || { echo "the second terminal's map is not its own: $(mux_map_of "$p2")" >&2; return 1; }
  [ "$(mux_map_of "$p1")" = "$full" ] || { echo "the first terminal's map changed: $(mux_map_of "$p1")" >&2; return 1; }
  out_has 'FZ2-UP' "$BACKMUX_TEST_BIN" screenshot term2 || { echo "the second terminal does not show fz2" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# The primary checks each change against the map as it is now (spec
# section 6, rule 3). A client of its own connects to the bus and sends a
# change made on the map from before a swap: the primary refuses it and the
# map stays. A change made on the current map is applied and sent to every
# terminal; the same request sent again is acknowledged, not applied.
test_bus_refuses_stale_changes() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 out
  "$BACKMUX_TEST_BIN" detach --name rs1 -- sh -c 'echo RS1-UP; exec cat' >/dev/null || return 1
  start_term term1 rs1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p1")" == "11A:rs1 11D:"* ]] && break; sleep 0.1; done
  out=$(as_user python3 - "$(bus_dir)/sock" "$BACKMUX_TEST_REAL_BIN" <<'PY'
import os, socket, subprocess, sys, time
sock, binary = sys.argv[1:]
s = socket.socket(socket.AF_UNIX)
s.connect(sock)
s.settimeout(5)
buf = b''
def line():
    global buf
    while b'\n' not in buf:
        buf += s.recv(65536)
    one, buf = buf.split(b'\n', 1)
    return one.decode()
def until(test):
    while True:
        l = line()
        if test(l):
            return l
def slot_of(l, name):
    return next(w.split('=')[0] for w in l.split() if w.endswith('/' + name))
def key(l, k):
    return next(w.split('=')[1] for w in l.split() if w.startswith(k + '='))
old = socket.socket(socket.AF_UNIX)
old.connect(sock)
old.settimeout(5)
old.sendall(f'hello pid={os.getpid()} start={int(time.time() * 1000)}\n'.encode())
print('no version:', old.recv(4096).decode().strip())
s.sendall(f'hello pid={os.getpid()} start={int(time.time() * 1000)} v=5\n'.encode())
snap = until(lambda l: l.startswith('set seq='))
until(lambda l: l == 'end')
before, old = int(key(snap, 'seq')), slot_of(snap, 'rs1')
ident = next(w.split('=')[1].split('/')[0] for w in snap.split() if w.endswith('/rs1'))
env = {k: v for k, v in os.environ.items() if k != 'BACKMUX_ID'}
subprocess.run([binary, 'swap', 'rs1', 'w2A'], env=env, check=True, stdout=subprocess.DEVNULL)
moved = until(lambda l: l.startswith('set seq=') and '/rs1' in l)
now, at = int(key(moved, 'seq')), slot_of(moved, 'rs1')
s.sendall(f'set req=1 base={before} {old}=-\n'.encode())
print('stale:', until(lambda l: l.startswith(('refused', 'set seq=')) and ('req=1' in l)).split()[0])
s.sendall(f'set req=2 base={now} 323={ident}/rs1 {at}=-\n'.encode())
print('current:', 'applied' if f'by={os.getpid()} req=2' in until(lambda l: 'req=2' in l) else 'other')
s.sendall(f'set req=2 base={now} 323={ident}/rs1 {at}=-\n'.encode())
print('again:', until(lambda l: 'req=2' in l))
PY
) || { echo "the bus client failed: $out" >&2; return 1; }
  grep -qx 'no version: version 5' <<<"$out" || { echo "a client without the bus version was not refused alone: $out" >&2; return 1; }
  grep -qx 'stale: refused' <<<"$out" || { echo "a change from before the swap was not refused: $out" >&2; return 1; }
  grep -qx 'current: applied' <<<"$out" || { echo "a change on the current map was not applied: $out" >&2; return 1; }
  grep -qx 'again: ack req=2' <<<"$out" || { echo "a request sent again was not acknowledged: $out" >&2; return 1; }
  for _ in $(seq 1 30); do [[ "$(mux_map_of "$p1")" == *" 9"??":rs1"* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p1")" == *" 9"??":rs1"* ]] || { echo "the applied change is not on the map: $(mux_map_of "$p1")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# Three terminals; the primary exits. The second becomes the primary, the
# third joins its map and keeps its zone, and a swap from outside reaches
# both.
test_bus_handover_with_three() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 p2 p3 i
  for i in 1 2 3; do "$BACKMUX_TEST_BIN" detach --name th$i -- sh -c "echo TH$i-UP; exec cat" >/dev/null || { echo "th$i did not start" >&2; return 1; }; done
  start_term term1 th1 120 30 || { echo "term1 did not attach" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || { echo "the first terminal wrote no pane list" >&2; return 1; }
  wait_bus_holder "$p1" || { echo "the first terminal did not hold the bus: $(bus_holder)" >&2; return 1; }
  start_term term2 th2 120 30 || { echo "term2 did not attach" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || { echo "the second terminal wrote no pane list" >&2; return 1; }
  start_term term3 th3 120 30 || { echo "term3 did not attach" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term3 -k C-Space -k Enter || return 1
  for _ in $(seq 1 50); do p3=$(mux_pids | grep -vx -e "$p1" -e "$p2" | head -1 || true); [ -n "$p3" ] && break; sleep 0.1; done
  [ -n "$p3" ] || { echo "the third terminal wrote no pane list" >&2; return 1; }
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p3")" == "11A:th1 "*" 21A:th2 "*" 31A:th3 "* ]] && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" kill term1 >/dev/null || { echo "kill term1 failed" >&2; return 1; }
  wait_bus_holder "$p2" || { echo "the second terminal did not take the bus" >&2; return 1; }
  sleep 0.5
  grep -qx 'viewport 12 0' "$HOME/.local/state/backmux/chat/mux.$p3" || { echo "the third terminal left zone 3 at the handover: $(grep viewport "$HOME/.local/state/backmux/chat/mux.$p3")" >&2; return 1; }
  env -u BACKMUX_ID "$BACKMUX_TEST_BIN" swap th2 th3 >/dev/null || { echo "the swap after the handover failed" >&2; return 1; }
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p3")" == *" 21A:th3 "*" 31A:th2 "* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p2")" == *" 21A:th3 "*" 31A:th2 "* ]] || { echo "the swap is not on the new primary's map: $(mux_map_of "$p2")" >&2; return 1; }
  [[ "$(mux_map_of "$p3")" == *" 21A:th3 "*" 31A:th2 "* ]] || { echo "the swap is not on the third terminal's map: $(mux_map_of "$p3")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term2 --match 'TH3-UP' --timeout 5000 >/dev/null || { echo "the second terminal does not show th3" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term3 --match 'TH2-UP' --timeout 5000 >/dev/null || { echo "the third terminal does not show th2" >&2; "$BACKMUX_TEST_BIN" screenshot term3 >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# A change from another terminal never moves this terminal's view to
# another zone (spec section 6, rule 4): the second terminal's active pane
# is sent to zone 3, and the second terminal stays in zone 2.
test_bus_view_stays_in_its_zone() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 p2
  "$BACKMUX_TEST_BIN" detach --name vs1 -- sh -c 'echo VS1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name vs2 -- sh -c 'echo VS2-UP; exec cat' >/dev/null || return 1
  start_term term1 vs1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  start_term term2 vs2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || return 1
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == *" 21A:vs2 21D:"* ]] && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" send term2 -k M-Left || return 1 # vs2 becomes the active pane
  sleep 0.3
  env -u BACKMUX_ID "$BACKMUX_TEST_BIN" swap vs2 w1Az3 >/dev/null || return 1
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == *" 31A:vs2"* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p2")" == *" 31A:vs2"* ]] || { echo "vs2 did not go to zone 3: $(mux_map_of "$p2")" >&2; return 1; }
  sleep 0.3
  grep -qx 'viewport 6 0' "$HOME/.local/state/backmux/chat/mux.$p2" || { echo "the second terminal left zone 2: $(grep viewport "$HOME/.local/state/backmux/chat/mux.$p2")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# Panes that no terminal holds (spec section 5, rule 7): the second
# terminal exits and its panes stay on the map. When one's process ends,
# the primary removes its pane; when a plain attach takes another, the
# primary removes that one too.
test_bus_unheld_panes() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 shell2
  "$BACKMUX_TEST_BIN" detach --name uh1 -- sh -c 'echo UH1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name uh2 -- sh -c 'echo UH2-UP; exec cat' >/dev/null || return 1
  start_term term1 uh1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  start_term term2 uh2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p1")" == *" 21A:uh2 21D:"* ]] && break; sleep 0.1; done
  shell2=$(awk '$1 == "21D" {print $3}' "$HOME/.local/state/backmux/chat/mux.$p1")
  [ -n "$shell2" ] || { echo "the second terminal's shell is not on the map: $(mux_map_of "$p1")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill term2 >/dev/null || return 1
  sleep 0.5
  [[ "$(mux_map_of "$p1")" == *" 21A:uh2 21D:$shell2 "* ]] || { echo "the second terminal's panes left the map when it exited: $(mux_map_of "$p1")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill uh2 >/dev/null || return 1
  for _ in $(seq 1 40); do [[ "$(mux_map_of "$p1")" != *":uh2 "* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p1")" != *":uh2 "* ]] || { echo "the pane of an ended process stayed on the map: $(mux_map_of "$p1")" >&2; return 1; }
  start_term term3 "$shell2" 100 24 || return 1
  for _ in $(seq 1 40); do [[ "$(mux_map_of "$p1")" != *":$shell2 "* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p1")" != *":$shell2 "* ]] || { echo "a pane attached plainly elsewhere stayed on the map: $(mux_map_of "$p1")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# With its zone full, a new pane goes to the next zone that no other
# terminal shows, and the view goes there (spec section 7, rule 1): zone
# 1 full and zone 2 shown by the second terminal, it opens at zone 3's 1A.
test_bus_new_terminal_rolls_over() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 keys=() i names
  "$BACKMUX_TEST_BIN" detach --name ro1 -- sh -c 'echo RO1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name ro2 -- sh -c 'echo RO2-UP; exec cat' >/dev/null || return 1
  start_term term1 ro1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  start_term term2 ro2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p1")" == *" 21A:ro2 21D:"* ]] && break; sleep 0.1; done
  for i in $(seq 1 34); do keys+=(-k C-Space -k Enter); done
  "$BACKMUX_TEST_BIN" send term1 "${keys[@]}" || return 1
  for _ in $(seq 1 300); do [ "$(mux_map_of "$p1" | tr ' ' '\n' | grep -c '^1')" -ge 36 ] && break; sleep 0.1; done
  [ "$(mux_map_of "$p1" | tr ' ' '\n' | grep -c '^1')" -eq 36 ] || { echo "zone 1 did not fill: $(mux_map_of "$p1")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p1")" == *" 31A:"* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p1")" == *" 31A:"* ]] || { echo "the new pane did not go to zone 3: $(mux_map_of "$p1")" >&2; return 1; }
  for _ in $(seq 1 30); do grep -qx 'viewport 12 0' "$HOME/.local/state/backmux/chat/mux.$p1" && break; sleep 0.1; done
  grep -qx 'viewport 12 0' "$HOME/.local/state/backmux/chat/mux.$p1" || { echo "the view did not go to zone 3: $(grep viewport "$HOME/.local/state/backmux/chat/mux.$p1")" >&2; return 1; }
  # kill, not end: a shell ignores SIGTERM, and end waits on each
  names=$("$BACKMUX_TEST_BIN" ps -q | tr '\n' ' ')
  # shellcheck disable=SC2086
  "$BACKMUX_TEST_BIN" kill $names >/dev/null 2>&1 || true
}

# A terminal whose primary speaks another version of the bus lines (a
# copy of another build) says so and keeps a map of its own. A fake
# primary holds the lock and answers the hello with "version 1".
test_bus_other_version() {
  socket_console_only || return $? # the bus is a Unix socket
  local fake
  "$BACKMUX_TEST_BIN" detach --name ov1 -- sh -c 'echo OV1-UP; exec cat' >/dev/null || return 1
  as_user mkdir -p "$(bus_dir)" || return 1
  as_user python3 - "$(bus_dir)" >"$TEST_ROOT/fake-primary.txt" 2>&1 <<'PY' &
import fcntl, os, socket, sys, time
bus = sys.argv[1]
lock = open(bus + '/lock', 'w')
fcntl.flock(lock, fcntl.LOCK_EX)
try:
    os.unlink(bus + '/sock')
except FileNotFoundError:
    pass
srv = socket.socket(socket.AF_UNIX)
srv.bind(bus + '/sock')
srv.listen(4)
print('ready', flush=True)
kept = []
while True:  # backmux attach sends one line and closes; a hello stays
    c, _ = srv.accept()
    got = c.recv(4096).decode().strip()
    if got.startswith('hello '):
        print('hello:', got, flush=True)
        c.sendall(b'version 1\n')
        kept.append(c)
PY
  fake=$!
  for _ in $(seq 1 50); do grep -q ready "$TEST_ROOT/fake-primary.txt" && break; sleep 0.1; done
  start_term term1 ov1 200 30 || { kill "$fake"; return 1; } # room for the whole notice
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || { kill "$fake"; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'backmux versions differ' --timeout 5000 >/dev/null || { echo "the terminal did not say another version holds the map" >&2; "$BACKMUX_TEST_BIN" screenshot term1 >&2; kill "$fake"; return 1; }
  grep -q '^hello: hello pid=[0-9]* start=[0-9]* v=5$' "$TEST_ROOT/fake-primary.txt" || { echo "the hello did not give the bus version" >&2; cat "$TEST_ROOT/fake-primary.txt" >&2; kill "$fake"; return 1; }
  for _ in $(seq 1 50); do [ "$(mux_slots | wc -w)" = 2 ] && break; sleep 0.1; done
  [[ "$(mux_slots)" == "11A:ov1 11D:"* ]] || { echo "the terminal has no map of its own: $(mux_slots)" >&2; kill "$fake"; return 1; }
  pkill -P "$fake" 2>/dev/null || true
  kill "$fake" 2>/dev/null || true
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# CPU time (clock ticks) a process has used, user and system.
cpu_ticks() { awk '{print $14 + $15}' "/proc/$1/stat" 2>/dev/null || echo 0; }

# Two terminals made from plain attaches, as when two terminals once
# passed one pane's connection back and forth without end: idle, they use
# little CPU, and so do their processes' brokers. Ctrl-Space x then leaves
# one, naming only the panes it showed.
test_bus_two_workspaces_stay_idle() {
  socket_console_only || return $? # the bus is a Unix socket
  local pids p before after hz used
  "$BACKMUX_TEST_BIN" detach --name om1 -- sh -c 'echo OM1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name om2 -- sh -c 'echo OM2-UP; exec cat' >/dev/null || return 1
  start_term term1 om1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  wait_bus_holder "$(wait_new_mux)" || return 1
  start_term term2 om2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  for _ in $(seq 1 50); do [ "$(mux_pids | wc -l)" = 2 ] && break; sleep 0.1; done
  [ "$(mux_pids | wc -l)" = 2 ] || { echo "two terminals did not start" >&2; return 1; }
  sleep 1
  # the terminals, and every process's broker (broker_pid in its record)
  pids="$(mux_pids | tr '\n' ' ')$(grep -rhoE '"broker_pid": [0-9]+' "$HOME/.local/state/backmux" 2>/dev/null | awk '{printf "%s ", $2}')"
  before=0; for p in $pids; do before=$((before + $(cpu_ticks "$p"))); done
  sleep 2
  after=0; for p in $pids; do after=$((after + $(cpu_ticks "$p"))); done
  hz=$(getconf CLK_TCK); used=$(( (after - before) * 100 / (2 * hz) ))
  [ "$used" -lt 20 ] || { echo "idle terminals and brokers used ${used}% of a CPU: $pids" >&2; return 1; }
  # Ctrl-Space x leaves the second terminal quietly; its panes stay running and term1 stays attached
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k x || return 1
  for _ in $(seq 1 50); do [ "$(mux_pids | wc -l)" = 1 ] && break; sleep 0.1; done
  [ "$(mux_pids | wc -l)" = 1 ] || { echo "Ctrl-Space x did not leave the second terminal" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot term2 | grep -q '^backmux: detached'; then echo "leaving the TUI printed a CLI detach notice" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; fi
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.State.Status}}' om2)" = running ] || { echo "om2 did not keep running" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.State.Status}}' om1)" = running ] || { echo "om1 did not keep running" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# The lines of the loop that once kept two terminals at 55% CPU each: a
# terminal said it showed the primary's zone and wanted its panes, was
# given them, and the primary wanted them back, without end. A fake
# terminal sends those lines: the primary gives it nothing, keeps its own
# pane's connection, and stays idle.
test_bus_want_of_another_zone() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 out before after hz used
  "$BACKMUX_TEST_BIN" detach --name wz1 -- sh -c 'echo WZ1-UP; exec cat' >/dev/null || return 1
  start_term term1 wz1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p1")" == "11A:wz1 11D:"* ]] && break; sleep 0.1; done
  before=$(cpu_ticks "$p1")
  out=$(as_user python3 - "$(bus_dir)/sock" <<'PY'
import os, socket, sys, time
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.settimeout(0.2)
s.sendall(f'hello pid={os.getpid()} start={int(time.time() * 1000)} v=5\n'.encode())
buf, lines, until = b'', [], time.time() + 3
while time.time() < until and not any(l == 'end' for l in lines):
    try:
        buf += s.recv(65536)
    except socket.timeout:
        pass
    *done, buf = buf.split(b'\n')
    lines += [l.decode() for l in done]
ident = next(w.split('=')[1].split('/')[0] for l in lines if l.startswith('set seq=') for w in l.split() if w.endswith('/wz1'))
for _ in range(50):  # as the loop did: claim the zone, want the pane, drop it
    s.sendall(f'shows z=0 pid={os.getpid()}\nwant id={ident}\ndrop id={ident}\n'.encode())
until = time.time() + 2
while time.time() < until:
    try:
        buf += s.recv(65536)
    except socket.timeout:
        pass
    *done, buf = buf.split(b'\n')
    lines += [l.decode() for l in done]
print('take:', sum(1 for l in lines if l == f'take id={ident}'))
print('shown to me:', sum(1 for l in lines if l == f'shown z=0 pid={os.getpid()}'))
PY
) || { echo "the fake terminal failed: $out" >&2; return 1; }
  after=$(cpu_ticks "$p1")
  grep -qx 'take: 0' <<<"$out" || { echo "the primary gave its pane to a terminal that does not show its zone: $out" >&2; return 1; }
  grep -qx 'shown to me: 0' <<<"$out" || { echo "the primary gave its zone to another terminal: $out" >&2; return 1; }
  hz=$(getconf CLK_TCK); used=$(( (after - before) * 100 / (2 * hz) ))
  [ "$used" -lt 20 ] || { echo "the primary used ${used}% of a CPU" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send wz1 'still here' -k Enter >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'still here' --timeout 5000 >/dev/null || { echo "the primary lost its pane's connection" >&2; "$BACKMUX_TEST_BIN" screenshot term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

register_bus_tests() {
  run_test "the bus: the first terminal holds it, a later one connects, and takes it when the first exits" test_bus_primary_and_succession
  run_test "one map: a second terminal's panes go to a zone of its own; showing the first one's zone takes it, and the two swap; after a handover it connects" test_bus_one_map
  run_test "one map: backmux swap from outside asks the primary; each process moves to the terminal that shows its new zone" test_bus_swap_across_workspaces
  run_test "one map: with a pane in every zone, a new terminal keeps a map of its own" test_bus_every_zone_in_use
  run_test "one map: after the primary exits, the third of three terminals joins the new primary, and a swap reaches both" test_bus_handover_with_three
  run_test "one map: a change from another terminal never moves this terminal's view to another zone" test_bus_view_stays_in_its_zone
  run_test "one map: the primary removes the pane of an ended process and of one attached plainly elsewhere, in a zone no terminal holds" test_bus_unheld_panes
  run_test "one map: with its zone full, a new pane goes to the next zone no other terminal shows, and the view follows" test_bus_new_terminal_rolls_over
  run_test "one map: the primary refuses a change made on an outdated map, applies a current one, and acknowledges a request sent again" test_bus_refuses_stale_changes
  run_test "the bus: a terminal whose primary speaks another version says so and keeps its own map" test_bus_other_version
  run_test "the bus: two terminals made from plain attaches stay idle, and Ctrl-Space x leaves one quietly" test_bus_two_workspaces_stay_idle
  run_test "the bus: a terminal that claims another's zone gets none of its panes, and the primary stays idle" test_bus_want_of_another_zone
}
