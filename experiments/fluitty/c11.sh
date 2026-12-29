#!/usr/bin/env bash
# Run from the host root after make backmux and the external release build.
set -euo pipefail
engine=${1:?supply FluiTTY checkout path}
tmp=$(mktemp -d)
trap 'rm -f "$tmp/check"; rmdir "$tmp"' EXIT
"${CC:-cc}" -O2 -std=c11 -Wall -Wextra -Wpedantic -Werror -Iinclude -Ithird_party/libvterm/include \
    -Icrates/libth/include -Icrates/backmux/include -I"$engine/include" \
    experiments/fluitty/{fixture,c11}.c \
    obj/screen/{snapshot_format,marks,screen,links,screen_hooks,snapshot_text}.o obj/vterm/*.o \
    "$engine/target/release/libfluitty_host_adapter.a" -lpthread -ldl -lm -o "$tmp/check"
shift
"$tmp/check" "$@"
