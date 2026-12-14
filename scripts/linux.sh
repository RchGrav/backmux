#!/usr/bin/env bash
# Run the local Linux checks on a host with Apple `container`,
# docker, or podman. Builds the committed CI image (docker/Dockerfile.linux-ci),
# mounts the repo read-only, copies it inside (host tree never touched), and runs:
#
#   scripts/linux.sh                 # scripts/ci.sh  (builds, suite, sanitizers, cppcheck, lint)
#   scripts/linux.sh root            # scripts/test_root.sh  (root/sudoers/private-store lane)
#   scripts/linux.sh release [dir]   # scripts/release_build.sh -> Linux artifacts in <dir> (default dist/)
#   scripts/linux.sh -- <cmd>        # an arbitrary command in the container
#
# The committed Dockerfile supplies the tools for these checks. The default
# command does not run every separate GitHub Actions lane.
set -euo pipefail
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
repo="$(pwd)"
image="backmux-linux-ci"
dockerfile="docker/Dockerfile.linux-ci"

rt=""
for cand in container docker podman; do
  command -v "$cand" >/dev/null 2>&1 && { rt="$cand"; break; }
done
[ -n "$rt" ] || { echo "linux.sh: need Apple 'container', docker, or podman in PATH" >&2; exit 1; }

# what to run inside; `release` also bind-mounts a host output dir at /out so the
# packaged tarballs land back on the host (everything else writes only inside).
out_host=""
case "${1:-}" in
  root)            inner_cmd='chown -R ci:ci /work/backmux && exec sudo -u ci -H bash /work/backmux/scripts/test_root.sh' ;;
  release)         shift
                   out_host="${1:-dist}"
                   mkdir -p "$out_host"
                   out_host="$(cd "$out_host" && pwd)"
                   inner_cmd='bash scripts/release_build.sh /out' ;;
  --)              shift; inner_cmd="$*" ;;
  '')              inner_cmd='chown -R ci:ci /work/backmux && exec sudo -u ci -H bash scripts/ci.sh' ;;
  *)               inner_cmd="$*" ;;
esac

echo "linux.sh: runtime=$rt  image=$image  cmd=[$inner_cmd]${out_host:+  out=$out_host}"
"$rt" build -t "$image" -f "$dockerfile" docker

# Preserve source edits and Git metadata without copying host build artifacts.
inner="set -euo pipefail
# Some base images ship an empty machine ID. Give vault tests an ID
# that exists only for this container's lifetime.
if [ ! -s /etc/machine-id ]; then
  tr -d - </proc/sys/kernel/random/uuid >/etc/machine-id
fi
mkdir -p /work/backmux
tar -C /src --exclude='./target' --exclude='./obj' --exclude='./obj-test' \
  --exclude='./gen' --exclude='./dist' --exclude='./backmux' \
  --exclude='./backmux-dynamic' --exclude='./backmux-test' \
  --exclude='./viewer-demo' --exclude='./viewer-test' --exclude='./screen-test' --exclude='./marks-test' \
  -cf - . | tar -xf - -C /work/backmux
cd /work/backmux
git config --global --add safe.directory /work/backmux
$inner_cmd"

if [ -n "$out_host" ]; then
  "$rt" run --rm -v "$repo:/src:ro" -v "$out_host:/out" "$image" bash -c "$inner"
else
  "$rt" run --rm -v "$repo:/src:ro" "$image" bash -c "$inner"
fi
