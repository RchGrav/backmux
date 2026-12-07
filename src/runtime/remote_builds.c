#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "remote_builds.h"

#include <strings.h>

/* runtime/remote_builds.c - the shims this binary carries for remote
 * machines, embedded when it was built: this machine's own, built with it,
 * and those in remote-builds/ (scripts/build_remote_builds.sh makes them;
 * gen/remote_embed.c holds them). */

#define HASH_HEX 12

struct build {
    const char *os, *arch; /* linux or darwin; x86_64 or aarch64 */
    const unsigned char *data;
    size_t len;
    char hash[HASH_HEX + 1];
};

static struct build g_builds[REMOTE_BUILDS_MAX];
static int g_count = -1;

/* x86_64 or aarch64, as Linux and macOS each spell them. */
static const char *arch_name(const char *m) {
    if (!strcmp(m, "x86_64") || !strcmp(m, "amd64")) return "x86_64";
    if (!strcmp(m, "aarch64") || !strcmp(m, "arm64")) return "aarch64";
    return m;
}

/* Linux or Darwin, as uname -s says it: linux or darwin. */
static const char *os_name(const char *s) {
    if (!strcasecmp(s, "linux")) return "linux";
    if (!strcasecmp(s, "darwin")) return "darwin";
    return s;
}

static void load_table(void) {
    if (g_count >= 0) return;
    g_count = 0;
    for (int i = 0; i < remote_embedded_count && g_count < REMOTE_BUILDS_MAX; i++) {
        const struct remote_embedded *e = &remote_embedded[i];
        struct build *b = &g_builds[g_count++];
        struct sha256_ctx c;
        unsigned char digest[32];
        *b = (struct build){.os = e->os, .arch = e->arch, .data = e->start, .len = (size_t)(e->end - e->start)};
        backmux_sha256_init(&c);
        backmux_sha256_update(&c, b->data, b->len);
        backmux_sha256_final(&c, digest);
        backmux_hex_encode(digest, HASH_HEX / 2, b->hash, sizeof(b->hash));
    }
}

int remote_build_count(void) {
    load_table();
    return g_count;
}

const char *remote_build_hash(int i) {
    load_table();
    return i >= 0 && i < g_count ? g_builds[i].hash : NULL;
}

int remote_build_for(const char *os, const char *arch) {
    load_table();
    for (int i = 0; i < g_count; i++)
        if (!strcmp(g_builds[i].os, os_name(os)) && !strcmp(g_builds[i].arch, arch_name(arch))) return i;
    return -1;
}

int remote_build_bytes(int i, const unsigned char **data, size_t *len) {
    load_table();
    if (i < 0 || i >= g_count) return -1;
    *data = g_builds[i].data, *len = g_builds[i].len;
    return 0;
}
