#!/usr/bin/env bash
# A screenshot contains the terminal's visible contents. Publish complete, private files.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys"
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT
cd "$root"
"$bm" detach --name pic --size 80 24 -- /bin/sh -c 'echo ready; exec cat' >/dev/null
"$bm" wait pic --match ready --timeout 5000
umask 022
"$bm" screenshot pic --image first.png
printf 'previous' >second.png
chmod 0644 second.png
ln second.png saved
"$bm" screenshot pic --image "$root/second.png" --text >grid
grep -q ready grid
"$bm" screenshot pic --image - >stream
"$bm" detach --name big --size 1000 1000 -- /bin/sh -c 'echo ready; exec cat' >/dev/null
"$bm" wait big --match ready --timeout 5000
cp first.png original
ln -s original link.png
if "$bm" screenshot pic --image link.png 2>err; then exit 1; fi
test -L link.png
mkfifo capture.pipe
cat capture.pipe >from_pipe &
reader=$!
"$bm" screenshot pic --image capture.pipe
wait "$reader"
test -p capture.pipe
rc=0
"$bm" screenshot big --image first.png --scale 4 2>err || rc=$?
test "$rc" = 3
python3 - <<'PY'
from pathlib import Path
import stat
for name in ['original', 'second.png', 'stream', 'from_pipe']:
    assert Path(name).read_bytes().startswith(b'\x89PNG\r\n\x1a\n'), name
assert Path('first.png').read_bytes() == Path('original').read_bytes(), 'failed capture destroyed previous file'
assert Path('saved').read_text() == 'previous', 'overwrote another hard link'
for name in ['first.png', 'second.png']:
    mode = stat.S_IMODE(Path(name).stat().st_mode)
    assert mode == 0o600, (name, oct(mode))
assert not list(Path('.').glob('.screenshot.*.tmp'))
PY
echo "Screenshot file permissions, output streams and failure recovery passed"
