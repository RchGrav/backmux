# tests/test_connect.sh - backmux connect (runtime/connect.c): sign in with
# ssh, save the machine under the host name it reports, and open its shell.
# A stand-in ssh signs in to a "machine" whose home is $TEST_ROOT/lab/home.
# Sourced by test_backmux.sh; wait_screen (test_remote.sh) and record_path
# are used here.

# The stand-in ssh in $TEST_ROOT/lab/bin, and the machine's uname, which
# reports the host name Lab-Box.example.net. This home's key in the
# machine's authorized_keys signs in (unless FAKE_SSH_NOKEY is set), and so
# does a shared connection (not for a new master, which signs in afresh as
# ssh does); otherwise only the password "secret", from
# SSH_ASKPASS. Each connection is logged in $TEST_ROOT/lab/log.
make_fake_ssh() {
  local lab="$TEST_ROOT/lab"
  mkdir -p "$lab/bin" "$lab/remote-bin" "$lab/home" || return 1
  cat >"$lab/bin/ssh" <<'EOF'
#!/bin/sh
d=${FAKE_SSH_DIR:?}; batch=0; cp=; master=0; op=
while [ $# -gt 0 ]; do
  case $1 in
    -o) case $2 in BatchMode=yes) batch=1 ;; ControlPath=none) cp= ;; ControlPath=*) cp=${2#ControlPath=} ;; ControlMaster=yes) master=1 ;; esac; shift 2 ;;
    -O) op=$2; shift 2 ;;
    -*) shift ;;
    *) target=$1; shift; break ;;
  esac
done
echo "ssh $target batch=$batch master=$master shared=${cp:+yes} op=$op" >>"$d/log"
[ -n "$op" ] && { rm -f "$d/shared"; exit 0; }
home=$d/home signed=
k=$(cut -d' ' -f2 "$HOME/.ssh/id_ed25519.pub" 2>/dev/null)
[ -z "$FAKE_SSH_NOKEY" ] && [ -n "$k" ] && grep -qF "$k" "$home/.ssh/authorized_keys" 2>/dev/null && signed=key
[ $master = 0 ] && [ -n "$cp" ] && [ -e "$d/shared" ] && signed=shared
if [ -z "$signed" ]; then
  [ $batch = 1 ] && { echo "$target: Permission denied (publickey,password)." >&2; exit 255; }
  pw=; [ -n "$SSH_ASKPASS" ] && pw=$("$SSH_ASKPASS" "$target's password: ")
  [ "$pw" = secret ] || { echo "$target: Permission denied (publickey,password)." >&2; exit 255; }
  echo "password accepted" >>"$d/log"
fi
[ $master = 1 ] && : >"$d/shared"
cd "$home" || exit 255
[ $# -eq 0 ] && exec env HOME="$home" PATH="$d/remote-bin:$PATH" sh -i
exec env HOME="$home" PATH="$d/remote-bin:$PATH" sh -c "$*"
EOF
  printf '#!/bin/sh\n[ "$1" = -n ] && { echo Lab-Box.example.net; exit 0; }\nexec uname "$@"\n' >"$lab/remote-bin/uname" || return 1
  sed -i 's|exec uname|exec /bin/uname|' "$lab/remote-bin/uname" && chmod +x "$lab/bin/ssh" "$lab/remote-bin/uname" && actor_chown "$lab"
}

# backmux connect WORDS with the stand-in ssh, and no terminal.
connect_here() {
  env PATH="$TEST_ROOT/lab/bin:$PATH" FAKE_SSH_DIR="$TEST_ROOT/lab" "$BACKMUX_TEST_BIN" connect "$@" </dev/null 2>&1
}

# A password signs in once. The machine accepts no key, so the shell is a
# plain ssh session over the shared connection: no second password. The
# machine is saved under its host name; another address with that name is
# saved as lab-box-2, and the same address again is kept. A wrong password
# saves nothing; the user given twice is refused. With autokey off no key
# is added unless -k is given; by default the key is added.
test_connect_password() {
  local out lab="$TEST_ROOT/lab"
  make_fake_ssh || return 1
  "$BACKMUX_TEST_BIN" config set autokey off >/dev/null || return 1
  out=$(connect_here lab.example -p secret) || { echo "connect failed: $out" >&2; return 1; }
  echo "$out" | grep -q "Saved lab.example as remote machine lab-box." || { echo "not saved: $out" >&2; return 1; }
  echo "$out" | grep -q "lab-box accepts no key from here" || { echo "no plain-session note: $out" >&2; return 1; }
  [ "$(grep -c 'password accepted' "$lab/log")" = 1 ] || { echo "the password was not asked exactly once:" >&2; cat "$lab/log" >&2; return 1; }
  tail -1 "$lab/log" | grep -q "ssh lab.example batch=0 master=0 shared=yes" || { echo "the shell did not use the shared connection:" >&2; cat "$lab/log" >&2; return 1; }
  "$BACKMUX_TEST_BIN" remote ls | grep -q "^lab-box .*ssh lab.example$" || { "$BACKMUX_TEST_BIN" remote ls >&2; return 1; }
  ! grep -rqs secret "$HOME" || { echo "the password was kept: $(grep -rls secret "$HOME")" >&2; return 1; }
  out=$(connect_here bob@10.0.0.5 -p secret) || return 1
  echo "$out" | grep -q "Saved bob@10.0.0.5 as remote machine lab-box-2." || { echo "no second name: $out" >&2; return 1; }
  out=$(connect_here lab.example -p secret) || return 1
  echo "$out" | grep -q "lab.example is saved already as remote machine lab-box." || { echo "saved twice: $out" >&2; return 1; }
  out=$(connect_here -u carol lab.example -p wrong) && { echo "a wrong password signed in: $out" >&2; return 1; }
  echo "$out" | grep -q "cannot sign in to carol@lab.example" || { echo "$out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" remote ls | grep -q carol && { echo "a failed sign-in was saved" >&2; return 1; }
  out=$(connect_here alice@lab.example -u bob) && return 1
  echo "$out" | grep -q "the user is given twice" || { echo "$out" >&2; return 1; }
  [ ! -e "$HOME/.ssh/id_ed25519" ] || { echo "a key was made with autokey off" >&2; return 1; }
  # the machine takes no key, so each shell is a plain session and nothing waits
  out=$(FAKE_SSH_NOKEY=1 connect_here lab.example -k -p secret) || return 1
  echo "$out" | grep -q "Added this machine's key to lab-box's" || { echo "-k added no key: $out" >&2; return 1; }
  [ -e "$HOME/.ssh/id_ed25519" ] || { echo "no key was made" >&2; return 1; }
  : >"$lab/home/.ssh/authorized_keys" && actor_chown "$lab/home/.ssh/authorized_keys" || return 1
  "$BACKMUX_TEST_BIN" config unset autokey >/dev/null || return 1
  out=$(FAKE_SSH_NOKEY=1 connect_here lab.example -p secret) || return 1
  echo "$out" | grep -q "Added this machine's key to lab-box's" || { echo "no key by default: $out" >&2; return 1; }
  grep -q "backmux:" "$lab/home/.ssh/authorized_keys" || return 1
}

# In a terminal, by default: the key is made and added, the key then signs in,
# and the shell is a terminal process on the machine (--host lab-box) in
# that terminal.
test_connect_key_terminal() {
  local lab="$TEST_ROOT/lab" id
  make_fake_ssh || return 1
  "$BACKMUX_TEST_BIN" -dt --size 100 30 --name conn -- env PATH="$lab/bin:$PATH" FAKE_SSH_DIR="$lab" SHELL=/bin/sh \
    "$BACKMUX_TEST_REAL_BIN" connect -u alice lab.example -p secret >/dev/null || return 1
  wait_screen conn "Saved alice@lab.example as remote machine lab-box." || return 1
  wait_screen conn "Added this machine's key to lab-box's" || return 1
  grep -q "backmux:" "$lab/home/.ssh/authorized_keys" || { echo "the key was not added" >&2; return 1; }
  for _ in $(seq 1 100); do
    id=$(grep -l '"host": "lab-box"' "$HOME"/.local/state/backmux/*.json 2>/dev/null | head -1) || true
    [ -n "$id" ] && break
    sleep 0.1
  done
  [ -n "$id" ] || { echo "no process runs on lab-box" >&2; "$BACKMUX_TEST_BIN" screenshot conn >&2; return 1; }
  # Type only after the machine's shell prints its prompt: input typed while
  # the session sets up its terminal can be discarded with the old settings.
  "$BACKMUX_TEST_BIN" wait conn --match '$' --timeout 10000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send conn --text 'echo "THERE:$HOME"' -k Enter || return 1
  wait_screen conn "THERE:$lab/home" || return 1
  grep -q "batch=1 master=0 shared= op=$" "$lab/log" || { echo "no key check:" >&2; cat "$lab/log" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send conn --text 'exit' -k Enter || return 1
  "$BACKMUX_TEST_BIN" end conn >/dev/null 2>&1 || true
}

# In a terminal: connect signs in where it was typed, and the machine's
# shell opens in a new pane (start_shell_workspace and the other helpers:
# test_pane_open.sh).
test_connect_in_workspace() {
  local lab="$TEST_ROOT/lab" n id
  make_fake_ssh || return 1
  start_shell_workspace || return 1
  "$BACKMUX_TEST_BIN" send term --text "export PATH='$lab/bin':\$PATH FAKE_SSH_DIR='$lab' SHELL=/bin/sh" -k Enter || return 1
  type_backmux "connect lab.example -p secret" || return 1
  n=$(other_pane) || return 1
  id=$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' "$n") || return 1
  grep -q '"host": "lab-box"' "$(record_path "$id")" || { echo "$n does not run on lab-box" >&2; return 1; }
  wait_screen term "┥ $n ┝" || return 1
  "$BACKMUX_TEST_BIN" end "$n" >/dev/null || return 1
  wait_screen term '┥ myshell ┝' || return 1
  wait_screen term "Saved lab.example as remote machine lab-box." || return 1
  "$BACKMUX_TEST_BIN" end term myshell >/dev/null 2>&1 || true
}

register_connect_tests() {
  run_test "connect: a password signs in once, the machine is saved by its host name (-2 for a second address); the key is added unless autokey is off, and -k adds it then" test_connect_password
  run_test "connect: by default the key is added and the shell runs on the machine, in that terminal" test_connect_key_terminal
  run_test "connect: typed in a terminal, it signs in there and the machine's shell opens in a new pane" test_connect_in_workspace
}
