#pragma once
/* runtime/remote_builds.h - the builds of backmux this one can copy to a
 * remote machine (remote_builds.c): one per system and processor, each named
 * by the first hex digits of the SHA-256 of its bytes. */
#include <stdbool.h>
#include <stddef.h>

#define REMOTE_BUILDS_MAX 6

/* A build embedded when backmux was built, gzip-compressed
 * (gen/remote_embed.c, from scripts/gen_remote_embed.sh). os is linux or
 * darwin; arch is x86_64 or aarch64. */
struct remote_embedded {
    const char *os, *arch;
    const unsigned char *start, *end;
};
extern const struct remote_embedded remote_embedded[];
extern const int remote_embedded_count;

int remote_build_count(void);
/* The build's hash, or NULL when its bytes cannot be read. */
const char *remote_build_hash(int i);
/* The build for uname -s and uname -m as a machine reports them, or -1. */
int remote_build_for(const char *os, const char *arch);
/* Its bytes; *gz says they are gzip-compressed. */
int remote_build_bytes(int i, const unsigned char **data, size_t *len, bool *gz);
