#!/usr/bin/env bash
# Run from Backmux root after make backmux. Supply the external crate build
# directory and one or more trusted, isolated Window Panel captures.
set -euo pipefail
if [ "$#" -lt 2 ]; then
    echo "usage: bash experiments/fluitty/check.sh PATH/target/debug window.altscreen [...]" >&2
    exit 2
fi
d=$1
shift
tmp=$(mktemp -d)
trap 'rm -f "$tmp/fixture.o" "$tmp/check" "$tmp/grid"; rmdir "$tmp"' EXIT
cc -O2 -std=c11 -Wall -Wextra -Werror -Iinclude -Ithird_party/libvterm/include \
    -Icrates/libth/include -Icrates/backmux/include -c experiments/fluitty/fixture.c -o "$tmp/fixture.o"
objects=( "$tmp/fixture.o" obj/screen/{snapshot_format,marks,screen,links,screen_hooks,snapshot_text}.o obj/vterm/*.o )
args=()
for obj in "${objects[@]}"; do
    args+=(-C "link-arg=$obj")
done
rustc --edition 2021 --test experiments/fluitty/projection.rs \
    --extern fluitty_present="$d/libfluitty_present.rlib" --extern fluitty_render="$d/libfluitty_render.rlib" \
    --extern fluitty_scene_api="$d/libfluitty_scene_api.rlib" -L dependency="$d/deps" \
    "${args[@]}" -o "$tmp/check"
for file in "$@"; do
    BM_SNAPSHOT="$file" "$tmp/check" --nocapture
done
rustc --edition 2021 --test experiments/fluitty/live.rs \
    --extern fluitty_host_adapter="$d/libfluitty_host_adapter.rlib" \
    --extern fluitty_scene_api="$d/libfluitty_scene_api.rlib" -L dependency="$d/deps" -o "$tmp/grid"
"$tmp/grid"
