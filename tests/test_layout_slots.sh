# Numbered layouts change the view while the underlying homes stay put.
test_layout_slots() {
  local b="$BACKMUX_TEST_BIN" homes x y
  "$b" config set fx off || return 1
  "$b" -dt --name term --size 160 45 -- "$BACKMUX_TEST_REAL_BIN" shell --name first /bin/sh || return 1
  "$b" wait term --match '≡' --timeout 5000 || return 1
  "$b" send term -k C-Space -k Enter || return 1
  "$b" wait term --match ' 1D ' --timeout 5000 || return 1
  homes=$(mux_slots)
  [[ "$homes" == *11A:first* && "$homes" == *11D:* ]] || return 1
  "$b" send term -k C-Space 1 || return 1
  "$b" wait term --match 'Layout Panel 1' --timeout 5000 || return 1
  "$b" screenshot term --json | python3 -c '
import json,sys
lines=json.load(sys.stdin)["lines"]
y=next(i for i,line in enumerate(lines) if "Layout Panel 1" in line)
x=lines[y].index("Layout Panel 1")
panel=[line[x:x+47] for line in lines[y+1:y+20]]
assert all("first" not in line for line in panel)
for letter in "AD":
    i=next(i for i,line in enumerate(panel) if letter in line)
    assert panel[i-1][panel[i].index(letter)]=="1", panel
' || return 1
  "$b" send term --text '1d]1c[' -k Escape || return 1
  "$b" wait term --idle 200 --timeout 5000 || return 1
  "$b" screenshot term --json | python3 -c '
import json,sys
lines=json.load(sys.stdin)["lines"]
assert " 1A " in lines[0] and " 1D " in lines[22]
assert " 1 " in lines[-1]
' || return 1
  "$b" send term -k C-Space 2 || return 1
  "$b" wait term --match 'Layout Panel 2' --timeout 5000 || return 1
  "$b" send term -k Escape || return 1
  "$b" wait term --match ' 1 2 ' --timeout 5000 || return 1
  "$b" send term -k C-Space '?' --text '120' || return 1
  "$b" wait term --match 'Press a key   Esc to dismiss' --timeout 5000 || return 1
  "$b" send term -k Escape || return 1
  wait_gone term 'Press a key   Esc to dismiss' || return 1
  read -r x y < <(screen_pos term ' 1 2 ') || return 1
  "$b" send term --mouse "click,$((x+1)),$y,1" || return 1
  "$b" wait term --idle 200 --timeout 5000 || return 1
  "$b" screenshot term --json | python3 -c '
import json,sys
lines=json.load(sys.stdin)["lines"]
assert " 1D " in lines[22] and not any("Layout Panel" in line for line in lines)
' || return 1
  "$b" send term --mouse "click,$((x+1)),$y,1" || return 1
  "$b" wait term --match 'Layout Panel 1' --timeout 5000 || return 1
  "$b" send term -k Delete || return 1
  "$b" wait term --idle 200 --timeout 5000 || return 1
  "$b" screenshot term --json | python3 -c '
import json,sys
lines=json.load(sys.stdin)["lines"]
assert " 1D " in lines[0] and " 1 " not in lines[-1] and " 2 " in lines[-1]
' || return 1
  "$b" send term --mouse "click,$((x+1)),$y,3" || return 1
  "$b" wait term --idle 200 --timeout 5000 || return 1
  "$b" screenshot term --json | python3 -c '
import json,sys
lines=json.load(sys.stdin)["lines"]
assert " 2 " not in lines[-1] and not any("Layout Panel" in line for line in lines)
' || return 1
  [ "$(mux_slots)" = "$homes" ] || return 1
  "$b" send term -k C-Space x
}

register_layout_slot_tests() {
  run_test "custom layouts preserve homes and support bar selection, editing and deletion" test_layout_slots
}
