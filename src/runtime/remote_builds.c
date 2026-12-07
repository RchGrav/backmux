#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "remote_builds.h"

#include <strings.h>
#include <sys/utsname.h>

/* runtime/remote_builds.c - the builds this binary carries for remote
 * machines: those embedded when it was built (scripts/build_remote_builds.sh
 * makes them, gen/remote_embed.c holds them), and this binary itself for a
 * machine of its own system and processor when none is embedded for it. */

#define HASH_HEX 12

struct build {
    const char *os, *arch; /* linux or darwin; x86_64 or aarch64 */
    const unsigned char *data;
    size_t len;
    bool gz;   /* gzip-compressed: an embedded build */
    bool self; /* this binary: read from its own file when first needed */
    bool read;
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

static void add(const char *os, const char *arch, const unsigned char *data, size_t len, bool gz, bool self) {
    if (g_count >= REMOTE_BUILDS_MAX) return;
    for (int i = 0; i < g_count; i++)
        if (!strcmp(g_builds[i].os, os) && !strcmp(g_builds[i].arch, arch)) return;
    g_builds[g_count++] = (struct build){.os = os, .arch = arch, .data = data, .len = len, .gz = gz, .self = self};
}

static void load_table(void) {
    if (g_count >= 0) return;
    g_count = 0;
    for (int i = 0; i < remote_embedded_count; i++) {
        const struct remote_embedded *e = &remote_embedded[i];
        add(e->os, e->arch, e->start, (size_t)(e->end - e->start), true, false);
    }
    static struct utsname u;
    if (uname(&u) == 0) add(os_name(u.sysname), arch_name(u.machine), NULL, 0, false, true);
}

int remote_build_count(void) {
    load_table();
    return g_count;
}

/* A whole file into memory (the binary may be root's: no owner check). */
static int read_whole(const char *path, char **out, size_t *len) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    struct stat st;
    if (fd < 0) return -1;
    if (fstat(fd, &st) != 0 || st.st_size <= 0) {
        close(fd);
        return -1;
    }
    char *buf = malloc((size_t)st.st_size);
    size_t got = 0;
    while (buf && got < (size_t)st.st_size) {
        ssize_t n = read(fd, buf + got, (size_t)st.st_size - got);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        got += (size_t)n;
    }
    close(fd);
    if (!buf || got != (size_t)st.st_size) {
        free(buf);
        return -1;
    }
    *out = buf, *len = got;
    return 0;
}

static bool read_build(struct build *b) {
    if (b->read) return b->data != NULL;
    b->read = true;
    if (b->self) {
        char path[BACKMUX_PATH_MAX], *text = NULL;
        size_t len = 0;
        if (backmux_resolve_self_executable_path("backmux", path, sizeof(path)) != 0 ||
            read_whole(path, &text, &len) != 0)
            return false;
        b->data = (const unsigned char *)text, b->len = len;
    }
    if (!b->data) return false;
    struct sha256_ctx c;
    unsigned char digest[32];
    backmux_sha256_init(&c);
    backmux_sha256_update(&c, b->data, b->len);
    backmux_sha256_final(&c, digest);
    backmux_hex_encode(digest, HASH_HEX / 2, b->hash, sizeof(b->hash));
    return true;
}

const char *remote_build_hash(int i) {
    load_table();
    return i >= 0 && i < g_count && read_build(&g_builds[i]) ? g_builds[i].hash : NULL;
}

int remote_build_for(const char *os, const char *arch) {
    load_table();
    for (int i = 0; i < g_count; i++)
        if (!strcmp(g_builds[i].os, os_name(os)) && !strcmp(g_builds[i].arch, arch_name(arch))) return i;
    return -1;
}

int remote_build_bytes(int i, const unsigned char **data, size_t *len, bool *gz) {
    load_table();
    if (i < 0 || i >= g_count || !read_build(&g_builds[i])) return -1;
    *data = g_builds[i].data, *len = g_builds[i].len, *gz = g_builds[i].gz;
    return 0;
}
