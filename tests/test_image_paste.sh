# A deterministic clipboard reader in the nested compositor only. Never
# access the desktop clipboard in tests, even on a WSL developer machine.
test_image_path_paste() {
  [ "$(uname -s)" = Linux ] || return 77
  local b="$BACKMUX_TEST_BIN" name bin="$HOME/bin" begin=$'\033[200~' end=$'\033[201~'
  mkdir -p "$bin" || return 1
  cp docs/images/whiptail-form.png "$HOME/input.png" || return 1
  cat >"$bin/timeout" <<'EOF'
#!/bin/sh
# WSL bridge unavailable. Exercise the Wayland fallback.
[ "$4" = wl-paste ] || exit 1
if [ -p "$HOME/gate" ]; then
  touch "$HOME/reading"
  read -r line <"$HOME/gate" || exit 1
fi
cat "$HOME/input.png"
EOF
  chmod +x "$bin/timeout" || return 1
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
  for name in agy gemini editor; do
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

register_paste_tests() {
  run_test "Translate empty bracketed pastes for Codex and preserve text and Claude input" test_codex_empty_paste
  run_test "Paste clipboard PNG paths without submitting in local panes" test_image_path_paste
}
