#!/usr/bin/env bash
# Exercise the same platform object linked into GNU static release binaries.
# An isolated NSS configuration routes dynamic lookups to DNS only. Static
# Backmux must still use its built-in files resolver and never load host NSS.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
printf '192.0.2.37 backmux-fixture.invalid\n' > "$tmp/hosts"
printf 'hosts: backmux_fixture dns\n' > "$tmp/nsswitch.conf"
cat > "$tmp/resolve.c" <<'C'
#include "backmux/app.h"
#include <netdb.h>
#include <arpa/inet.h>
int main(void) {
    if (backmux_platform_init_resolver() != 0) return 1;
    struct addrinfo hints = {.ai_family = AF_INET, .ai_socktype = SOCK_STREAM};
    struct addrinfo *result = NULL;
    if (getaddrinfo("backmux-fixture.invalid", "443", &hints, &result)) return 2;
    const struct sockaddr_in *addr = (const struct sockaddr_in *)result->ai_addr;
    int ok = addr->sin_addr.s_addr == inet_addr("192.0.2.37") && addr->sin_port == htons(443);
    freeaddrinfo(result);
    return ok ? 0 : 3;
}
C
cc -static -Iinclude "$tmp/resolve.c" obj/platform/paths-static.o obj/core/util.o obj/core/json.o -o "$tmp/resolve"
unshare -Urnm bash -ec '
  mount --bind "$1/hosts" /etc/hosts
  mount --bind "$1/nsswitch.conf" /etc/nsswitch.conf
  strace -e openat -o "$1/trace" "$1/resolve"
  if grep -q libnss_ "$1/trace"; then
      echo "Static resolver tried to load a host NSS module" >&2
      exit 1
  fi
' _ "$tmp"
