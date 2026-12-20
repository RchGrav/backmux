#!/usr/bin/env bash
# Wave 2A integration checks: BM-36 (empty resident workspace), BM-43 (PTY
# active-user-typing message hold & queued reply), BM-49 (:user@<machine> target
# forwarding). BM-47 is also covered by test_link_chat.sh.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

BM="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-w2a.XXXXXX")"
H="$TMP/h"
S="$TMP/s"
C="$TMP/c"
SYS="$TMP/sys"
mkdir -p "$H" "$S" "$C" "$SYS" "$TMP/bin"

bm() {
  env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_TOKEN -u BACKMUX_RUN_ID \
    HOME="$H" XDG_STATE_HOME="$S" XDG_CONFIG_HOME="$C" \
    BACKMUX_TEST_SYSTEM_STATE_DIR="$SYS" "$BM" "$@"
}

cleanup() {
  bm purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

bm config set wizard skipped >/dev/null 2>&1 || true

# --- BM-36: resident workspace stays open with zero attached panes ----------
bm detach --size 100 30 --name w2a-ws -- "$BM" shell --name w2a-sh1 /bin/sh >/dev/null
bm wait w2a-ws --match 'w2a-sh1' --timeout 8000 >/dev/null || {
  echo "BM-36: workspace did not start" >&2
  bm screenshot w2a-ws >&2 || true
  exit 1
}
bm send w2a-sh1 --text "exit" -k Enter >/dev/null
bm wait w2a-ws --match 'No terminals are attached here' --timeout 8000 >/dev/null || {
  echo "BM-36: resident workspace did not stay open with empty-state notice" >&2
  bm screenshot w2a-ws >&2 || true
  exit 1
}
bm send w2a-ws -k C-Space -k Enter >/dev/null
bm wait w2a-ws --match '1A' --timeout 8000 >/dev/null || {
  echo "BM-36: prefix Enter did not launch a new shell from empty workspace" >&2
  bm screenshot w2a-ws >&2 || true
  exit 1
}
bm send w2a-ws -k C-Space x >/dev/null
bm wait w2a-ws --exit --timeout 8000 >/dev/null || {
  echo "BM-36: prefix x did not leave resident workspace" >&2
  exit 1
}
echo "BM-36: PASS"

# --- BM-43: incoming PTY msg is queued while user has partial input ---------
env HOME="$H" XDG_STATE_HOME="$S" XDG_CONFIG_HOME="$C" \
  BACKMUX_TEST_SYSTEM_STATE_DIR="$SYS" BACKMUX_PTY_MSG_HOLD_MS=1500 \
  "$BM" detach --size 100 30 --name w2a-pty -- /bin/sh >/dev/null
bm wait w2a-pty --regex '[\$#]' --timeout 8000 >/dev/null
bm detach --size 100 30 --name w2a-view -- "$BM" attach w2a-pty >/dev/null
sleep 0.3

bm send w2a-view --text "echo partial-ok" >/dev/null
bm wait w2a-pty --match 'echo partial-ok' --timeout 5000 >/dev/null || {
  echo "BM-43: partial line did not reach pane" >&2
  bm screenshot w2a-pty >&2 || true
  exit 1
}

t0="$(date +%s)"
msg_id="$(bm msg w2a-pty "INCOMING-HELD-MSG")"
t1="$(date +%s)"
printf '%s' "$msg_id" | grep -Eq '^[0-9a-f]{6}$' || {
  echo "BM-43: expected 6-hex msg id, got: $msg_id" >&2
  exit 1
}
[ $((t1 - t0)) -lt 2 ] || {
  echo "BM-43: backmux msg blocked instead of returning queued immediately ($((t1 - t0))s)" >&2
  exit 1
}
if [ -z "$(find "$S/backmux/console" -maxdepth 1 -name '*.queued' -print -quit)" ]; then
  echo "BM-43: expected console/<id>.queued badge file while message is held" >&2
  exit 1
fi
sleep 0.2
if bm screenshot w2a-pty | grep -q 'INCOMING-HELD-MSG'; then
  echo "BM-43: incoming message interrupted active partial line!" >&2
  bm screenshot w2a-pty >&2 || true
  exit 1
fi
bm send w2a-view -k Enter >/dev/null
bm wait w2a-pty --match 'partial-ok' --timeout 5000 >/dev/null || {
  echo "BM-43: user partial line was corrupted" >&2
  bm screenshot w2a-pty >&2 || true
  exit 1
}
bm wait w2a-pty --match 'INCOMING-HELD-MSG' --timeout 5000 >/dev/null || {
  echo "BM-43: queued message did not deliver after Enter" >&2
  bm screenshot w2a-pty >&2 || true
  exit 1
}
bm kill w2a-view w2a-pty >/dev/null 2>&1 || true
echo "BM-43: PASS"

# --- BM-49: :user@<machine> forwards via remote_forward.c -------------------
cat >"$TMP/bin/fake-remote" <<'EOF'
#!/bin/sh
echo "REMOTE_OK:$*"
EOF
chmod +x "$TMP/bin/fake-remote"
bm remote add peer -- "$TMP/bin/fake-remote" >/dev/null
out="$(bm msg :user@peer "hello-remote" 2>&1)"
printf '%s\n' "$out" | grep -q 'REMOTE_OK:.*msg :user' || {
  echo "BM-49: :user@peer did not forward as msg :user (got: $out)" >&2
  exit 1
}
echo "BM-49: PASS"

echo "test_wave2a_ergonomics: PASS"
