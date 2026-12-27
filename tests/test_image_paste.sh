# A deterministic clipboard reader in the nested compositor only. Never
# access the desktop clipboard in tests, even on a WSL developer machine.
# The folder of the fake reader; without ~/input.png it finds no image.
fake_clipboard() {
  mkdir -p "$HOME/bin" || return 1
  cp docs/images/whiptail-form.png "$HOME/input.png" || return 1
  cat >"$HOME/bin/timeout" <<'EOF'
#!/bin/sh
# WSL bridge unavailable. Exercise the Wayland fallback.
[ "$4" = wl-paste ] || exit 1
if [ -p "$HOME/gate" ]; then
  touch "$HOME/reading"
  read -r line <"$HOME/gate" || exit 1
fi
cat "$HOME/input.png"
EOF
  chmod +x "$HOME/bin/timeout"
}

test_image_path_paste() {
  [ "$(uname -s)" = Linux ] || return 77
  local b="$BACKMUX_TEST_BIN" name bin="$HOME/bin" begin=$'\033[200~' end=$'\033[201~'
  fake_clipboard || return 1
  cat >"$HOME/reader.py" <<'PY'
import os, pathlib, sys, tty
tty.setraw(0)
print("\033[?2004hREADY", flush=True)
def expect(data):
    for byte in data:
        assert os.read(0, 1) == bytes([byte])
expect(b"\033[200~Hi\033[201~")
expect(b"\033[200~")
if sys.argv[1] == "gemini":
    expect(b"@")
path = bytearray()
while not path.endswith(b".png"):
    path.extend(os.read(0, 1))
expect(b"\033[201~")
file = pathlib.Path(path.decode())
assert file.read_bytes() == (pathlib.Path.home() / "input.png").read_bytes()
file.unlink()
print("MATCHED", flush=True)
expect(b"!")  # no implicit Enter
print("DONE", flush=True)
os.read(0, 1)
PY
  for name in agy gemini claude other editor; do
    "$b" -dt --name "view-$name" --size 100 24 -- env PATH="$bin:$PATH" \
      "$BACKMUX_TEST_REAL_BIN" shell --name "app-$name" bash --norc || return 1
    "$b" wait "view-$name" --match "app-$name" --timeout 5000 || return 1
    "$b" send "app-$name" "exec -a $name python3 ~/reader.py $name" --enter || return 1
    "$b" wait "view-$name" --match READY --timeout 5000 || return 1
    "$b" send "view-$name" --text "${begin}Hi$end" || return 1
    if [ "$name" = editor ]; then
      "$b" send "view-$name" -k C-Space -k I || return 1
    else
      "$b" send "view-$name" --text "$begin" || return 1
      "$b" send "view-$name" --text "$end" || return 1
    fi
    "$b" wait "app-$name" --match MATCHED --timeout 5000 ||
      { "$b" screenshot "view-$name" >&2; return 1; }
    "$b" send "view-$name" --text '!' || return 1
    "$b" wait "app-$name" --match DONE --timeout 5000 || return 1
    "$b" end "view-$name" "app-$name" >/dev/null 2>&1 || true
  done

  # Hold the reader until the same PID has exec'd another program. The
  # compositor must keep accepting input and discard the stale completion.
  mkfifo "$HOME/gate" || return 1
  "$b" -dt --name stale --size 110 24 -- env PATH="$bin:$PATH" \
    "$BACKMUX_TEST_REAL_BIN" shell --name receiver bash --norc || return 1
  "$b" wait stale --match receiver --timeout 5000 || return 1
  "$b" send stale -k C-Space -k I || return 1
  python3 "$(dirname "${BASH_SOURCE[0]}")/wait_file.py" "$HOME/reading" || return 1
  "$b" send stale --text "exec python3 -c 'import os;print(6*7,flush=True);os.read(0,1)'" --enter || return 1
  "$b" wait stale --match 42 --timeout 5000 || return 1
  printf 'release\n' >"$HOME/gate" || return 1
  "$b" wait stale --match 'Image paste cancelled' --timeout 5000 || return 1
  if "$b" screenshot receiver | grep -q '/tmp/backmux-clipboard'; then return 1; fi
}

# With no image to paste, the program gets the empty paste itself.
test_image_paste_no_image() {
  [ "$(uname -s)" = Linux ] || return 77
  local b="$BACKMUX_TEST_BIN" begin=$'\033[200~' end=$'\033[201~'
  fake_clipboard && mv "$HOME/input.png" "$HOME/none.png" || return 1
  "$b" -dt --name view --size 100 24 -- env PATH="$HOME/bin:$PATH" \
    "$BACKMUX_TEST_REAL_BIN" shell --name app bash --norc || return 1
  "$b" wait view --match app --timeout 5000 || return 1
  "$b" send app "exec -a claude python3 -c 'import os, tty
tty.setraw(0); print(\"\\033[?2004hREADY\", flush=True); d = b\"\"
while len(d) < 12: d += os.read(0, 12)
print(\"GOT\", d.hex(), \"END\", flush=True); os.read(0, 1)'" --enter || return 1
  "$b" wait view --regex '^READY' --timeout 5000 || return 1
  "$b" send view --text "$begin$end" || return 1
  "$b" wait app --match 'GOT 1b5b3230307e1b5b3230317e END' --timeout 5000 || return 1
  "$b" wait view --match 'No image on the clipboard' --timeout 5000
}

# A program that prints the path pasted into it, and checks the file.
image_reader() {
  cat >"$1" <<'PY'
import os, pathlib, sys, tty
tty.setraw(0)
print("\033[?2004hREADY", flush=True)
data = bytearray()
while not data.endswith(b"\033[201~"):
    data.extend(os.read(0, 1))
file = pathlib.Path(data[6:-6].decode())
assert data.startswith(b"\033[200~/") and file.stat().st_mode & 0o777 == 0o600
print("MATCHED" if file.read_bytes() == pathlib.Path(sys.argv[1]).read_bytes() else "DIFFERENT", flush=True)
file.unlink()
os.read(0, 1)
PY
}

# A program under ssh typed in a pane, and one started with --host: the image
# goes to the program's machine over a connection of its own. A failed copy
# says so and pastes nothing.
test_image_paste_remote() {
  [ "$(uname -s)" = Linux ] || return 77
  local b="$BACKMUX_TEST_BIN" empty=$'\033[200~\033[201~' words
  fake_clipboard && image_reader "$HOME/reader.py" || return 1
  # The connection the image takes: it notes its words, then runs the last
  # one, as the host's shell does.
  cat >"$HOME/bin/ssh" <<'EOF'
#!/bin/bash
printf '%s\n' "$*" >"$HOME/ssh.words"
[ ! -e "$HOME/ssh.down" ] || exit 255
exec sh -c "${@: -1}"
EOF
  chmod +x "$HOME/bin/ssh" && touch "$HOME/ssh.down" || return 1
  "$b" -dt --name view --size 100 24 -- env PATH="$HOME/bin:$PATH" \
    "$BACKMUX_TEST_REAL_BIN" shell --name app bash --norc || return 1
  "$b" wait view --match app --timeout 5000 || return 1
  # Its command line is ssh -p 22 HOST ...: the host is the program's path.
  "$b" send app "exec -a ssh python3 -u ~/reader.py ~/input.png" --enter || return 1
  "$b" wait view --match READY --timeout 5000 || return 1
  "$b" send view --text "$empty" || return 1
  "$b" wait view --match 'Cannot copy the clipboard image to the ssh host' --timeout 5000 || return 1
  mv "$HOME/ssh.down" "$HOME/ssh.up" || return 1
  "$b" send view --text "$empty" || return 1
  "$b" wait app --match MATCHED --timeout 5000 || { "$b" screenshot view >&2; return 1; }
  words=$(head -1 "$HOME/ssh.words")
  [[ "$words" == "-oBatchMode=yes "*" $HOME/reader.py exec sh -c "* ]] || { echo "ssh: $words" >&2; return 1; }
  "$b" end view app >/dev/null 2>&1 || true

  "$b" remote add here -- sh -c >/dev/null || return 1
  "$b" -dt --host here --name far -- python3 "$HOME/reader.py" "$HOME/input.png" >/dev/null || return 1
  "$b" wait far --match READY --timeout 10000 || return 1
  "$b" -dt --name view2 --size 100 24 -- env PATH="$HOME/bin:$PATH" \
    "$BACKMUX_TEST_REAL_BIN" shell --name app2 bash --norc || return 1
  "$b" wait view2 --match app2 --timeout 5000 || return 1
  "$b" send view2 -k C-Space -k r || return 1
  "$b" wait view2 --match 'Record Manager' --timeout 5000 || return 1
  "$b" send view2 --text /far -k Enter -k Enter || return 1
  "$b" wait view2 --match READY --timeout 10000 || { "$b" screenshot view2 >&2; return 1; }
  "$b" send view2 --text "$empty" || return 1
  "$b" wait far --match MATCHED --timeout 5000 || { "$b" screenshot view2 >&2; return 1; }
}

register_paste_tests() {
  run_test "Translate empty bracketed pastes for Codex and preserve text" test_codex_empty_paste
  run_test "Paste clipboard PNG paths without submitting in local panes" test_image_path_paste
  run_test "An empty paste with no clipboard image reaches the program" test_image_paste_no_image
  run_test "Paste a clipboard image over ssh and into a process on a remote machine" test_image_paste_remote
}
