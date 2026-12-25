#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "indexed_log.h"
#include "remote_internal.h"
#include "th_rec.h"

/* runtime/linked_files.c - another machine reads the recording of a
 * process here (docs/linked-workspaces.md, section 10, rule 1).
 *
 * backmux remote serve --files ID answers requests on its standard input,
 * one line each, about the files of process ID in the store's log folder:
 *   s FILE              "o SIZE INODE", or "n" when the file is not there
 *   r FILE OFFSET LEN   "d LEN" and the LEN bytes, or "n"
 *   w LEN               and LEN bytes, a PNG image pasted into the process
 *                       there: "p PATH", the file it was stored in, or "n"
 * FILE is runs (ID.runs), th6 (ID.th6), closing (ID.th6.closing), or tail
 * (ID.th6.tail). LEN is at most LINKED_FILES_READ_MAX. Each request opens
 * the file again: closing and tail are replaced while the recording runs.
 *
 * The terminal reads them through backmux remote _files NAME ID: over the
 * machine's command, or from a machine that links this one, over a stream
 * back ("files TOKEN ID" up the link, linked_streams.c), whose other end
 * runs backmux remote _reverse NAME TOKEN ID --files. */

static const char *const kinds[] = {"runs", "th6", "closing", "tail"};
static const char *const suffixes[] = {".runs", ".th6", ".th6.closing", ".th6.tail"};

/* One request line, without its newline; -1 at the end of input. */
static int read_line(int fd, char *line, size_t cap) {
    size_t n = 0;
    for (;;) {
        char c;
        ssize_t r = read(fd, &c, 1);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) return -1;
        if (c == '\n') break;
        if (n + 1 < cap) line[n++] = c;
    }
    line[n] = '\0';
    return 0;
}

static int pread_all(int fd, char *buf, size_t len, off_t at) {
    while (len) {
        ssize_t r = pread(fd, buf, len, at);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) return -1;
        buf += r, len -= (size_t)r, at += r;
    }
    return 0;
}

/* The file of kind k, opened: a regular file, or -1. */
static int open_kind(const struct backmux_store *store, const char *id, int k, struct stat *st) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s%s", store->log_dir, id, suffixes[k]) != 0) return -1;
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd >= 0 && (fstat(fd, st) != 0 || !S_ISREG(st->st_mode))) close(fd), fd = -1;
    return fd;
}

/* Materialize the decompressed logical output log of process ID into an
 * unlinked temporary descriptor for byte-range serving. */
static int open_decompressed_log(const struct backmux_store *store, const char *id, off_t *size_out,
                                 unsigned long long *ino_out) {
    char path[BACKMUX_PATH_MAX];
    struct stat orig;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.log", store->log_dir, id) != 0) return -1;
    if (stat(path, &orig) != 0 || !S_ISREG(orig.st_mode)) return -1;
    FILE *tmp = tmpfile();
    if (!tmp) return -1;
    int rc = backmux_indexed_log_copy(path, fileno(tmp));
    if (rc > 0) {
        int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
        rc = fd >= 0 ? 0 : -1;
        unsigned char raw[65536];
        for (off_t left = rc == 0 ? orig.st_size : 0; left > 0;) {
            ssize_t r = read(fd, raw, (uint64_t)left < sizeof(raw) ? (size_t)left : sizeof(raw));
            if (r < 0 && errno == EINTR) continue;
            if (r <= 0 || fwrite(raw, 1, (size_t)r, tmp) != (size_t)r) { rc = -1; break; }
            left -= r;
        }
        if (fd >= 0) close(fd);
    }
    struct stat ts;
    int dup_fd = (rc == 0 && fflush(tmp) == 0 && fstat(fileno(tmp), &ts) == 0) ? dup(fileno(tmp)) : -1;
    fclose(tmp);
    if (dup_fd >= 0) { *size_out = ts.st_size; *ino_out = (unsigned long long)orig.st_ino; }
    return dup_fd;
}

/* The most bytes of a pasted image: MAX in crates/backmux-app/src/clipboard.rs. */
#define IMAGE_MAX (32u << 20)

/* Stores the image that follows a w request and answers its path; -1 when
 * the stream ended. */
static int take_image(int in, int out, size_t len) {
    char path[256], line[264] = "n\n";
    unsigned char *png = len && len <= IMAGE_MAX ? malloc(len) : NULL;
    if (!png) return -1; /* the bytes that follow are not requests */
    size_t have = 0;
    while (have < len) {
        ssize_t r = read(in, png + have, len - have);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) break;
        have += (size_t)r;
    }
    if (have == len && bm_image_store(png, len, path, sizeof(path))) snprintf(line, sizeof(line), "p %s\n", path);
    free(png);
    return have == len ? backmux_write_all(out, line, strlen(line)) : -1;
}

int linked_files_serve(const struct backmux_store *store, const char *id, int in, int out) {
    if (!backmux_valid_id(id)) return BACKMUX_EXIT_USAGE;
    (void)signal(SIGPIPE, SIG_IGN);
    /* a transport's ends are non-blocking (remote_connect.c); a request is waited for */
    (void)fcntl(in, F_SETFL, fcntl(in, F_GETFL) & ~O_NONBLOCK);
    (void)fcntl(out, F_SETFL, fcntl(out, F_GETFL) & ~O_NONBLOCK);
    th_chunk_list *chunks = NULL;
    int log_fd = -1;
    off_t log_size = 0;
    unsigned long long log_ino = 0;
    char line[128], *buf = malloc(LINKED_FILES_READ_MAX);
    while (buf && read_line(in, line, sizeof(line)) == 0) {
        char kind[16] = "", head[64];
        unsigned long long off = 0, len = 0;
        if (sscanf(line, "w %llu", &len) == 1) {
            if (take_image(in, out, (size_t)len) != 0) break;
            continue;
        }
        bool size_ask = line[0] == 's' && sscanf(line, "s %15s", kind) == 1;
        bool read_ask = !size_ask && sscanf(line, "r %15s %llu %llu", kind, &off, &len) == 3;
        int k = -1, fd = -1;
        for (int i = 0; i < (int)(sizeof(kinds) / sizeof(kinds[0])); i++)
            if (!strcmp(kind, kinds[i])) k = i;
        struct stat st;
        if (k >= 0 && (size_ask || read_ask)) fd = open_kind(store, id, k, &st);
        int hn = snprintf(head, sizeof(head), "n\n");
        bool data = false;
        if (!strcmp(kind, "pinot") && size_ask) {
            char path[BACKMUX_PATH_MAX];
            uint64_t size, generation;
            th_chunks_close(chunks);
            chunks = NULL;
            if (!backmux_checked_snprintf(path, sizeof(path), "%s/%s.pinot", store->log_dir, id))
                chunks = th_chunks_open(path, &size, &generation);
            if (chunks) hn = snprintf(head, sizeof(head), "o %" PRIu64 " %" PRIu64 "\n", size, generation);
        } else if (!strcmp(kind, "pinot") && read_ask && chunks && len <= LINKED_FILES_READ_MAX &&
                   th_chunks_read(chunks, off, buf, (size_t)len)) {
            hn = snprintf(head, sizeof(head), "d %llu\n", len);
            data = true;
        } else if (!strcmp(kind, "log") && size_ask) {
            if (log_fd >= 0) close(log_fd);
            log_fd = open_decompressed_log(store, id, &log_size, &log_ino);
            if (log_fd >= 0) hn = snprintf(head, sizeof(head), "o %lld %llu\n", (long long)log_size, log_ino);
        } else if (!strcmp(kind, "log") && read_ask && log_fd >= 0 && len <= LINKED_FILES_READ_MAX &&
                   off <= (unsigned long long)log_size && len <= (unsigned long long)log_size - off &&
                   pread_all(log_fd, buf, (size_t)len, (off_t)off) == 0) {
            hn = snprintf(head, sizeof(head), "d %llu\n", len);
            data = true;
        } else if (fd >= 0 && size_ask) {
            hn = snprintf(head, sizeof(head), "o %lld %llu\n", (long long)st.st_size, (unsigned long long)st.st_ino);
        } else if (fd >= 0 && len <= LINKED_FILES_READ_MAX && off <= (unsigned long long)st.st_size &&
                   len <= (unsigned long long)st.st_size - off && pread_all(fd, buf, (size_t)len, (off_t)off) == 0) {
            hn = snprintf(head, sizeof(head), "d %llu\n", len);
            data = true;
        }
        if (fd >= 0) close(fd);
        if (backmux_write_all(out, head, (size_t)hn) != 0 || (data && backmux_write_all(out, buf, (size_t)len) != 0)) break;
    }
    if (log_fd >= 0) close(log_fd);
    th_chunks_close(chunks);
    free(buf);
    return 0;
}

void linked_files_forget(const struct backmux_store *store, const char *name) {
    char dir[BACKMUX_PATH_MAX];
    if (!backmux_valid_alias(name) || backmux_checked_snprintf(dir, sizeof(dir), "%s/links/cache/%s", store->base, name) != 0)
        return;
    DIR *d = opendir(dir);
    for (struct dirent *e; d && (e = readdir(d));)
        if (e->d_name[0] != '.') (void)unlinkat(dirfd(d), e->d_name, 0);
    if (d) closedir(d);
    (void)rmdir(dir);
}

int linked_files_exec(const struct backmux_store *store, const char *home, const char *name, const char *id) {
    struct backmux_remote m;
    if (!backmux_valid_id(id) || !backmux_valid_alias(name)) {
        fprintf(stderr, "backmux: no process %s on %s\n", id, name);
        return 6;
    }
    (void)signal(SIGPIPE, SIG_IGN);
    if (backmux_remote_find(home, name, &m) != 0) { /* a machine that links this one */
        int fd = linked_back(store, name, id, NULL, false);
        if (fd < 0) return 1;
        linked_copy_both(STDIN_FILENO, STDOUT_FILENO, fd, fd);
        close(fd);
        return 0;
    }
    char **words = NULL, script[512];
    int nw = 0;
    if (backmux_split_words(m.command, &words, &nw) != 0 || !nw) {
        fprintf(stderr, "backmux: cannot read the command of %s\n", name);
        return 1;
    }
    snprintf(script, sizeof(script), REMOTE_FIND_BACKMUX "exec \"$b\" remote serve --files %s", id);
    struct transport t;
    int rc = transport_start(&t, words, script, true);
    backmux_free_argv_alloc(words, nw);
    if (rc != 0) return 1;
    linked_copy_both(STDIN_FILENO, STDOUT_FILENO, t.out, t.in);
    transport_stop(&t);
    return 0;
}
