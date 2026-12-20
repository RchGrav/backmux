#!/usr/bin/env bash
# BM-19: C runtime and Rust API/Todo agree on absolute XDG_STATE_HOME.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

BM="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-xdg.XXXXXX")"
trap 'HOME="$TMP/h" XDG_STATE_HOME="$TMP/s" XDG_CONFIG_HOME="$TMP/c" "$BM" purge all >/dev/null 2>&1 || true; rm -rf "$TMP"' EXIT
mkdir -p "$TMP/h" "$TMP/s" "$TMP/c" "$TMP/sys"

# Custom absolute XDG_STATE_HOME: both C and Rust must use $TMP/s/backmux.
env HOME="$TMP/h" XDG_STATE_HOME="$TMP/s" XDG_CONFIG_HOME="$TMP/c" BACKMUX_TEST_SYSTEM_STATE_DIR="$TMP/sys" \
  "$BM" list >/dev/null
env HOME="$TMP/h" XDG_STATE_HOME="$TMP/s" XDG_CONFIG_HOME="$TMP/c" BACKMUX_TEST_SYSTEM_STATE_DIR="$TMP/sys" \
  "$BM" run -di --name xdg-probe -- /bin/sh -c 'echo xdg-ok' >/dev/null
env HOME="$TMP/h" XDG_STATE_HOME="$TMP/s" XDG_CONFIG_HOME="$TMP/c" BACKMUX_TEST_SYSTEM_STATE_DIR="$TMP/sys" \
  "$BM" wait xdg-probe --exit --timeout 5000 >/dev/null
env HOME="$TMP/h" XDG_STATE_HOME="$TMP/s" XDG_CONFIG_HOME="$TMP/c" BACKMUX_TEST_SYSTEM_STATE_DIR="$TMP/sys" \
  "$BM" api task.create '{"title":"after list"}' >/dev/null

[ -d "$TMP/s/backmux/console" ] || { echo "missing console/ under XDG_STATE_HOME" >&2; exit 1; }
[ -n "$(find "$TMP/s/backmux" -maxdepth 1 -name '*.th6' -print -quit)" ] || { echo "missing .th6 under XDG_STATE_HOME" >&2; exit 1; }
[ -n "$(find "$TMP/s/backmux/tasks" -maxdepth 1 -name '*.sqlite' -print -quit)" ] || { echo "missing sqlite under XDG_STATE_HOME" >&2; exit 1; }
[ ! -e "$TMP/h/.local/state/backmux" ] || { echo "unexpected state created under \$HOME/.local/state/backmux" >&2; exit 1; }

# Relative XDG_STATE_HOME must be ignored and fall back to $HOME/.local/state/backmux.
env HOME="$TMP/hr" XDG_STATE_HOME="relative/state" XDG_CONFIG_HOME="$TMP/c" BACKMUX_TEST_SYSTEM_STATE_DIR="$TMP/sys" \
  sh -c 'mkdir -p "$HOME" && "$1" list >/dev/null && "$1" api task.create "{\"title\":\"fallback\"}" >/dev/null' _ "$BM"
[ -d "$TMP/hr/.local/state/backmux/console" ] || { echo "relative XDG_STATE_HOME did not fall back for C" >&2; exit 1; }
[ -n "$(find "$TMP/hr/.local/state/backmux/tasks" -maxdepth 1 -name '*.sqlite' -print -quit)" ] || { echo "relative XDG_STATE_HOME did not fall back for Rust" >&2; exit 1; }

echo "test_xdg_state_home: PASS"
