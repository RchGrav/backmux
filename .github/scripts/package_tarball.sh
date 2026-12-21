#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 || $# -gt 4 ]]; then
  echo "usage: $0 <target> <version> [binary_path] [output_dir]" >&2
  exit 1
fi

target="$1"
version="$2"
binary_path="${3:-backmux}"
output_dir="${4:-dist}"
[[ "$target" =~ ^[a-z0-9_-]+$ && "$version" =~ ^[A-Za-z0-9.-]+$ ]] || {
  echo "Invalid archive target or version" >&2
  exit 2
}
stage_dir=$(mktemp -d)
trap 'rm -rf "$stage_dir"' EXIT
archive_name="backmux-${version}-${target}.tar.xz"

mkdir -p "$output_dir"
cp "${binary_path}" "${stage_dir}/backmux"
chmod +x "${stage_dir}/backmux"
if [[ "$target" == macos-* ]]; then
  strip -x "${stage_dir}/backmux"
fi

cp LICENSE "${stage_dir}/"
cat >"${stage_dir}/README.txt" <<'EOF'
Backmux

Run ./backmux --version to verify the binary.
Run ./backmux help for commands and ./backmux help install for installation.

Documentation: https://github.com/RchGrav/backmux#readme
Installation: https://github.com/RchGrav/backmux/blob/main/docs/install.md
EOF
licenses="$stage_dir/licenses"
mkdir -p "$licenses/zstd"
cp crates/backmux/src/weather/scene/stars.LICENSE "$licenses/stars.LICENSE"
cp third_party/libvterm/LICENSE "$licenses/libvterm.txt"
cp third_party/noto-emoji/OFL.txt "$licenses/noto-emoji.txt"
cp third_party/unifont/OFL.txt "$licenses/unifont.txt"
cp third_party/dejavu/LICENSE "$licenses/dejavu.txt"
cp third_party/rust-libc/LICENSE-MIT "$licenses/rust-libc.txt"
cp crates/libth/third_party/fzstd/LICENSE "$licenses/fzstd.txt"
cp third_party/zstd/LICENSE* "$licenses/zstd/"
if [[ "$target" == *-musl-static ]]; then
  cp third_party/musl/COPYRIGHT "$licenses/musl.txt"
  cp third_party/llvm-libunwind/LICENSE.TXT "$licenses/llvm-libunwind.txt"
fi
if [[ "$target" == *-gnu-static && -f /usr/share/doc/libc6/copyright ]]; then
  cp /usr/share/doc/libc6/copyright "$licenses/glibc.txt"
fi

archive_path="${output_dir}/${archive_name}"
if [[ $(tar --version 2>/dev/null) == *'GNU tar'* ]]; then
  tar -C "${stage_dir}" \
    --sort=name \
    --mtime='UTC 1970-01-01' \
    --owner=0 \
    --group=0 \
    --numeric-owner \
    -cf - . | xz --threads=1 --lzma2=preset=9e,dict=8MiB > "${archive_path}"
else
  COPYFILE_DISABLE=1 tar -C "${stage_dir}" -cf - . | xz --threads=1 --lzma2=preset=9e,dict=8MiB > "${archive_path}"
fi

echo "${archive_path}"
