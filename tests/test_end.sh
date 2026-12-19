test_end_a_pane() {
  local b="$BACKMUX_TEST_BIN" c r x shell
  "$b" -dt --name term --size 120 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name ena bash --norc || return 1
  "$b" wait term --match '┥ ena ┝' --timeout 5000 || return 1
  "$b" send ena 'exec cat' --enter || return 1
  "$b" wait ena --match 'exec cat' --timeout 5000 || return 1
  "$b" send term -k C-Space -k Enter || return 1
  "$b" wait term --match '┲' --timeout 5000 || return 1
  shell=$(slot_name 11D)
  [ -n "$shell" ] || return 1
  "$b" wait "$shell" --idle 200 --timeout 3000 || return 1
  "$b" send term -k C-Space -k k || return 1
  wait_slots "11A:ena " || return 1
  "$b" send term -k C-Space -k k || return 1
  "$b" wait term --match 'Do you want to terminate running' --timeout 5000 || return 1
  "$b" screenshot term | grep -q 'cat\.' || return 1
  "$b" send term --text $'\033[200~pasted\r\n\033[201~' || return 1
  "$b" send term -k Esc || return 1
  wait_gone term 'Terminate' || return 1
  read -r x r < <(screen_pos term '[x]') || return 1
  "$b" send term --mouse "click,$x,0" || return 1
  "$b" wait term --match 'Terminate' --timeout 5000 || return 1
  "$b" send term --mouse "click,$x,0" || return 1
  read -r c r < <(screen_pos term Cancel) || return 1
  "$b" send term --mouse "click,$c,$r" || return 1
  wait_gone term 'Terminate' || return 1
  "$b" resize term 80 24 || return 1
  "$b" send term -k C-Space --text '?' || return 1
  "$b" wait term --match 'Show Help Screen' --timeout 5000 || return 1
  "$b" send term -k Escape || return 1
  wait_gone term 'Keys after' || return 1
  "$b" send term -k C-Space -k k -k Enter || return 1
  wait_slots "" || return 1
  "$b" end term >/dev/null 2>&1 || true
}

# The prefix waits for the next key, however long: the prefix twice is one
# Ctrl-Space for the program; the prefix and anything that is not one of
# backmux's keys is cancelled, both dropped; the prefix then ? shows the
# keys, any key puts them away, and the screen is plain attach again.
test_lead_key_commands_and_cancel() {
  "$BACKMUX_TEST_BIN" detach --name kp -- sh -c 'stty raw -echo; echo KP-UP; exec cat -v' >/dev/null || return 1
  start_term term kp 80 24 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space || return 1
  "$BACKMUX_TEST_BIN" wait kp --match '^@' --timeout 5000 >/dev/null || { echo "the prefix twice did not send one" >&2; "$BACKMUX_TEST_BIN" screenshot kp >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space --text k || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Terminate' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send term -k Esc || return 1
  wait_gone term Terminate || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space --text j --text y || return 1
  "$BACKMUX_TEST_BIN" wait kp --match '^@y' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot kp >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space --text v || return 1
  "$BACKMUX_TEST_BIN" wait kp --match '^@y^V' --timeout 5000 || return 1
  if "$BACKMUX_TEST_BIN" screenshot kp | grep -q 'j'; then echo "a cancelled key reached the program" >&2; "$BACKMUX_TEST_BIN" screenshot kp >&2; return 1; fi
  if "$BACKMUX_TEST_BIN" screenshot kp | grep -q '\^@\^@'; then echo "the prefix twice sent two" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k C-Space --text '?' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Keys after Ctrl-Space' --timeout 5000 >/dev/null || { echo "the prefix then ? showed no keys" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  for label in 'Switch process in pane' 'Toggle the zoom bar' 'Show Help Screen' 'Playback Controls' 'Second press sends Ctrl-Space'; do
    out_has "$label" "$BACKMUX_TEST_BIN" screenshot term || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  done
  if "$BACKMUX_TEST_BIN" screenshot term | grep -q 'Ctrl-P'; then echo "the keys name Ctrl-P" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term --text z || return 1
  wait_gone term 'Keys after Ctrl-Space' || return 1
  # back to plain attach: the compositor's mouse reporting is off again, so
  # no movement is typed into the program
  "$BACKMUX_TEST_BIN" wait term --idle 160 --timeout 4000 || return 1
  out_has '"mouse": "none"' "$BACKMUX_TEST_BIN" screenshot term --json || { echo "mouse reporting left on after the keys went" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot kp | grep -q 'z'; then echo "the key that put the keys away reached the program" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term --text w || return 1
  "$BACKMUX_TEST_BIN" wait kp --match 'w' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot kp >&2; return 1; }
  "$BACKMUX_TEST_BIN" end kp >/dev/null 2>&1 || true
}
