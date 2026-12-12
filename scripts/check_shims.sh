#!/bin/sh
# Validate the protocol without executing a foreign binary. The banner is
# written verbatim by src/shim/main.c on every new transport.
set -eu
banner=$(awk '/^#define SHIM_BANNER / {split($0,a,"\""); sub(/\\n$/, "", a[2]); print a[2]}' include/backmux/link.h)
test -n "$banner"
for file do
    if ! gzip -dc "$file" | LC_ALL=C grep -aF "$banner" >/dev/null; then
        target=${file##*/}
        echo "$file does not contain $banner. Run scripts/build_remote_builds.sh ${target%.gz} on the target OS, then rebuild Backmux." >&2
        exit 1
    fi
done
