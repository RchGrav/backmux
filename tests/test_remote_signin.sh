# tests/test_remote_signin.sh - a machine that refuses to sign in
# (docs/ssh-manager.md, part B). Connections without a terminal pass ssh
# -o BatchMode=yes; remote check says whether the machine signs in without
# a password; remote link refuses one that does not; a link whose machine
# stops accepting the sign-in shows needs sign-in in remote ls and Sign-in
# in the Remotes tab. Sourced by test_backmux.sh, which calls
# register_remote_signin_tests; link_setup and its helpers come from
# test_link.sh, wait_screen from test_remote.sh.

# A stand-in for ssh: it notes its words and the process ID of each
# connection, refuses to sign in while $TEST_ROOT/needs-password exists, as
# ssh does with BatchMode=yes, and otherwise runs its last word on the other
# machine (link_setup's $TEST_ROOT/there).
signin_fake_ssh() {
  local there="$TEST_ROOT/there" adir
  adir=$(actor_dir) || return 1
  mkdir -p "$TEST_ROOT/sshbin" || return 1
  cat >"$TEST_ROOT/sshbin/ssh" <<FAKE || return 1
#!/bin/sh
for w in "\$@"; do last=\$w; done
echo "\$*" >>"$adir/ssh.words"
if [ -e "$TEST_ROOT/needs-password" ]; then echo "user@pwbox: Permission denied (publickey,password)." >&2; exit 255; fi
echo "\$\$ \$last" >>"$adir/ssh.pids"
exec env HOME="$there" BACKMUX_TEST_INVOKING_HOME="$there" PATH="$there/bin:/usr/bin:/bin" sh -c "\$last"
FAKE
  chmod 755 "$TEST_ROOT/sshbin/ssh" && "$BACKMUX_TEST_BIN" remote add pwbox -- "$TEST_ROOT/sshbin/ssh" pwbox >/dev/null
}

signin_check_steps() {
  local out rc adir
  adir=$(actor_dir) || return 1
  signin_fake_ssh || return 1
  out=$("$BACKMUX_TEST_BIN" remote check pwbox) || { echo "check: $out" >&2; return 1; }
  [[ "$out" =~ ^pwbox:\ Linux\ .*,\ installed\;\ signs\ in\ without\ a\ password$ ]] || { echo "check: $out" >&2; return 1; }
  grep -q -- '^-o BatchMode=yes pwbox ' "$adir/ssh.words" || { echo "check passed no BatchMode:" >&2; cat "$adir/ssh.words" >&2; return 1; }
  # the machine stops accepting the sign-in: check and link say so at once
  touch "$TEST_ROOT/needs-password" || return 1
  rc=0; "$BACKMUX_TEST_BIN" remote check pwbox >/dev/null 2>"$TEST_ROOT/check.err" || rc=$?
  [ "$rc" -eq 1 ] || { echo "check: exit $rc" >&2; return 1; }
  grep -q '^backmux: error: pwbox needs sign-in: it did not accept a key from here, and without a terminal no password can be typed (ssh said: user@pwbox: Permission denied (publickey,password).)$' "$TEST_ROOT/check.err" ||
    { cat "$TEST_ROOT/check.err" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" remote link pwbox >/dev/null 2>"$TEST_ROOT/link.err" || rc=$?
  [ "$rc" -eq 1 ] || { echo "link: exit $rc" >&2; return 1; }
  grep -q '^backmux: error: not linked: pwbox needs sign-in: ' "$TEST_ROOT/link.err" || { cat "$TEST_ROOT/link.err" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" remote ls | grep '^pwbox ' | grep -q 'linked'; then echo "pwbox was linked" >&2; "$BACKMUX_TEST_BIN" remote ls >&2; return 1; fi
  # it accepts the sign-in again: the link connects, with BatchMode
  rm "$TEST_ROOT/needs-password" || return 1
  out=$("$BACKMUX_TEST_BIN" remote link pwbox) || { echo "link: $out" >&2; return 1; }
  [ "$out" = "Linked pwbox: its processes are listed in the Record Manager." ] || { echo "link: $out" >&2; return 1; }
  grep -q -- '^-o BatchMode=yes pwbox .*serve --link' "$adir/ssh.words" || { cat "$adir/ssh.words" >&2; return 1; }
  # then refuses it, and the connection ends: the link says why
  local pid
  pid=$(grep 'serve --link' "$adir/ssh.pids" | tail -1 | cut -d' ' -f1)
  [ -n "$pid" ] || { cat "$adir/ssh.pids" >&2; return 1; }
  touch "$TEST_ROOT/needs-password" && kill "$pid" || return 1
  for _ in $(seq 1 200); do "$BACKMUX_TEST_BIN" remote ls | grep '^pwbox ' | grep -q 'needs sign-in' && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" remote ls | grep -q '^pwbox .*installed, needs sign-in ' || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  # the Remotes tab shows it in the State column
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name siws -- "$BACKMUX_TEST_REAL_BIN" shell --name sish /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait siws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send siws -k C-Space -k r || return 1
  wait_screen siws 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" send siws -k Tab -k Tab -k Tab -k Tab || return 1 # the fifth tab
  wait_screen siws 'c Check' || return 1
  "$BACKMUX_TEST_BIN" screenshot siws | grep -q 'pwbox .*Sign-in' || { echo "the Remotes tab does not show Sign-in" >&2; "$BACKMUX_TEST_BIN" screenshot siws >&2; return 1; }
  "$BACKMUX_TEST_BIN" screenshot siws | grep -q 'there .*Remote' || { "$BACKMUX_TEST_BIN" screenshot siws >&2; return 1; }
}

test_remote_signin() {
  link_setup || return 1
  local rc=0
  signin_check_steps || rc=$?
  "$BACKMUX_TEST_BIN" remote unlink pwbox >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" kill siws sish >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

register_remote_signin_tests() {
  run_test "a machine that refuses to sign in: remote check and remote link say so at once; a link to it shows needs sign-in in remote ls and Sign-in in the Remotes tab" test_remote_signin
}
