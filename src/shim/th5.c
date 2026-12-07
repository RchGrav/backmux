#include "shim.h"

/* shim/th5.c - the format-5 recording, made in spool mode (SPEC.md A21 in
 * libth), sent through the spool log. The tail file, NAME.tail, holds the
 * open chunk and grows; each chunk that closes is a file of its own,
 * NAME.chunk-<start>, whole once it has that name; finishing writes
 * NAME.end. Once a chunk is in the log its file goes: the log is the copy
 * kept until the relay has it. */

#define TAIL_MAGIC "THT5"
#define PIECE (1u << 20)

static int read_small(const char *path, unsigned char *buf, size_t cap, size_t *len) {
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return -1;
    ssize_t n;
    do n = read(fd, buf, cap);
    while (n < 0 && errno == EINTR);
    close(fd);
    if (n < 0) return -1;
    *len = (size_t)n;
    return 0;
}

static int by_name(const void *a, const void *b) {
    return strcmp(*(char *const *)a, *(char *const *)b);
}

/* Sends a whole file as one record, then deletes it. */
static void send_file(struct spool *log, const char *name) {
    int fd = open(name, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    struct stat st;
    if (fd < 0) return;
    unsigned char *buf = NULL;
    if (fstat(fd, &st) == 0 && st.st_size > 0 && (uint64_t)st.st_size <= SHIM_REC_MAX &&
        (buf = malloc((size_t)st.st_size)) != NULL) {
        ssize_t n;
        do n = pread(fd, buf, (size_t)st.st_size, 0);
        while (n < 0 && errno == EINTR);
        if (n == st.st_size && spool_append(log, SHIM_REC_TH5_CHUNK, NULL, 0, buf, (size_t)n) == 0) (void)unlink(name);
    }
    free(buf);
    close(fd);
}

/* The chunks that closed, oldest first: their names sort by start time. */
static void send_chunks(const struct th5_spool *t, struct spool *log) {
    const char *base = strrchr(t->path, '/');
    base = base ? base + 1 : t->path;
    char prefix[256];
    if (backmux_checked_snprintf(prefix, sizeof(prefix), "%s.chunk-", base) != 0) return;
    DIR *d = opendir(".");
    if (!d) return;
    char **names = NULL;
    size_t n = 0, cap = 0;
    for (struct dirent *e; (e = readdir(d)) != NULL;) {
        size_t len = strlen(e->d_name);
        if (strncmp(e->d_name, prefix, strlen(prefix)) != 0 || (len > 5 && !strcmp(e->d_name + len - 5, ".part"))) continue;
        if (n == cap) {
            char **grown = realloc(names, (cap = cap ? cap * 2 : 8) * sizeof(*names));
            if (!grown) break;
            names = grown;
        }
        if (!(names[n] = strdup(e->d_name))) break;
        n++;
    }
    closedir(d);
    if (n) qsort(names, n, sizeof(*names), by_name);
    for (size_t i = 0; i < n; i++) {
        send_file(log, names[i]);
        free(names[i]);
    }
    free(names);
}

void th5_spool_collect(struct th5_spool *t, struct spool *log, bool finished) {
    char path[BACKMUX_PATH_MAX];
    unsigned char buf[64];
    size_t len = 0;
    if (!t->head_sent) {
        /* The file holds its header alone (16 bytes); without it there is
         * no recording to send. */
        if (read_small(t->path, buf, sizeof(buf), &len) != 0 || len != 16) return;
        if (spool_append(log, SHIM_REC_TH5_HEAD, NULL, 0, buf, len) != 0) return;
        t->head_sent = true;
    }
    if (backmux_checked_snprintf(path, sizeof(path), "%s.tail", t->path) != 0) return;
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    unsigned char head[12];
    bool have = fd >= 0 && pread(fd, head, sizeof(head), 0) == (ssize_t)sizeof(head) && !memcmp(head, TAIL_MAGIC, 4);
    uint64_t start = 0;
    for (int i = 11; have && i >= 4; i--) start = start << 8 | head[i];
    /* A chunk closes as the next one opens: the chunks go before the tail
     * that follows them, which may lean on them for its keyframe. */
    if (!have || start != t->tail_start || finished) send_chunks(t, log);
    struct stat st;
    if (have && fstat(fd, &st) == 0) {
        if (start != t->tail_start) t->tail_start = start, t->tail_sent = 0;
        unsigned char *piece = malloc(PIECE);
        while (piece && t->tail_sent < (uint64_t)st.st_size) {
            ssize_t n = pread(fd, piece, PIECE, (off_t)t->tail_sent);
            if (n <= 0) break;
            unsigned char at[16];
            remote_put_u64(at, start);
            remote_put_u64(at + 8, t->tail_sent);
            if (spool_append(log, SHIM_REC_TH5_TAIL, at, sizeof(at), piece, (size_t)n) != 0) break;
            t->tail_sent += (uint64_t)n;
        }
        free(piece);
    }
    if (fd >= 0) close(fd);
    if (finished && backmux_checked_snprintf(path, sizeof(path), "%s.end", t->path) == 0 &&
        read_small(path, buf, sizeof(buf), &len) == 0 && len == 8) {
        uint64_t end = 0;
        for (int i = 7; i >= 0; i--) end = end << 8 | buf[i];
        unsigned char be[8];
        remote_put_u64(be, end);
        if (spool_append(log, SHIM_REC_TH5_END, NULL, 0, be, sizeof(be)) == 0) (void)unlink(path);
    }
}
