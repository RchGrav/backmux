/* console/link_files.c - the recording of a linked machine's process, read
 * from that machine (link_files.h). */
#include "link_files.h"
#include "link_lists.h"
#include "mux_links.h"

/* The most one request asks for: LINKED_FILES_READ_MAX in
 * runtime/linked_files.c. */
#define PIECE (1024 * 1024)
/* A small read asks for this much from its offset, so the reads that
 * follow it are answered here: each request waits a round trip. */
#define AHEAD (256 * 1024)
#define WAIT_MS 10000
#define RANGES 256

static const char *const kinds[] = {"runs", "pinot"};

/* One file: the copy of its bytes here, and the last answer held in memory. */
struct copy {
    int fd;                      /* the bytes copied, at their offsets; -1: none are */
    char data[BACKMUX_PATH_MAX]; /* its path; "": this file is not copied */
    char have[BACKMUX_PATH_MAX]; /* "ino INO end END", then "FROM TO" for each range copied */
    unsigned long long ino, end; /* the file's inode there; where its bytes that never change end */
    bool checked;                /* its size was asked, with that inode: the bytes copied are its own */
    int n;
    struct {
        uint64_t from, to;
    } r[RANGES];
    uint64_t size; /* as last asked; 0 before */
    char *win;     /* AHEAD bytes from win_at, until the size is asked again */
    uint64_t win_at;
    size_t win_len;
};

struct link_files {
    int to, from;  /* the helper's standard input and output */
    int cancel[2]; /* readable from cancellation through close */
#ifdef BACKMUX_TESTING
    int entered;
#endif
    bool probing;  /* the first request's answer has not been read */
    bool answered; /* the stream is up */
    bool dead;     /* the machine did not answer: each call fails at once */
    bool missing;  /* the process has no recording there */
    struct copy k[BACKMUX_RECORDING_PINOT + 1];
};

/* ---- the copy ------------------------------------------------------------------ */

/* What was copied before; the files are made when the file there is found
 * (sized). */
static void copy_open(struct copy *k, const char *dir, const char *id, const char *kind) {
    char *text = NULL, *save = NULL;
    if (backmux_checked_snprintf(k->data, sizeof(k->data), "%s/%s.%s", dir, id, kind) != 0 ||
        backmux_checked_snprintf(k->have, sizeof(k->have), "%s.have", k->data) != 0) {
        k->data[0] = '\0';
        return;
    }
    k->fd = open(k->data, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
    if (k->fd < 0 || backmux_read_owned_file_no_symlink(k->have, &text) != 0) return;
    char *line = strtok_r(text, "\n", &save);
    if (line && sscanf(line, "ino %llu end %llu", &k->ino, &k->end) == 2) {
        unsigned long long from, to;
        while ((line = strtok_r(NULL, "\n", &save)) && k->n < RANGES)
            if (sscanf(line, "%llu %llu", &from, &to) == 2 && from < to) k->r[k->n].from = from, k->r[k->n++].to = to;
    }
    free(text);
}

static void copy_save(const struct copy *k) {
    char tmp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(tmp, sizeof(tmp), "%s.new", k->have) != 0) return;
    int fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
    FILE *out = fd >= 0 ? fdopen(fd, "w") : NULL;
    if (!out) {
        if (fd >= 0) close(fd);
        return;
    }
    fprintf(out, "ino %llu end %llu\n", k->ino, k->end);
    for (int i = 0; i < k->n; i++) fprintf(out, "%llu %llu\n", (unsigned long long)k->r[i].from, (unsigned long long)k->r[i].to);
    if (fclose(out) == 0) (void)rename(tmp, k->have);
    else (void)unlink(tmp);
}

/* Another file there now (its inode differs): nothing copied is its. */
static void copy_reset(struct copy *k, unsigned long long ino) {
    k->n = 0, k->end = 0, k->ino = ino;
    if (ftruncate(k->fd, 0) != 0) k->checked = false;
    copy_save(k);
}

static bool copy_has(const struct copy *k, uint64_t off, size_t len) {
    for (int i = 0; i < k->n; i++)
        if (k->r[i].from <= off && off + len <= k->r[i].to) return true;
    return false;
}

/* Adds [from, to) to the sorted ranges, joined with those it meets. */
static void copy_add(struct copy *k, uint64_t from, uint64_t to) {
    int i = 0, j;
    while (i < k->n && k->r[i].to < from) i++;
    for (j = i; j < k->n && k->r[j].from <= to; j++) {
        if (k->r[j].from < from) from = k->r[j].from;
        if (k->r[j].to > to) to = k->r[j].to;
    }
    if (j == i && k->n == RANGES) return;
    memmove(&k->r[i + 1], &k->r[j], (size_t)(k->n - j) * sizeof(k->r[0]));
    k->r[i].from = from, k->r[i].to = to;
    k->n += 1 - (j - i);
}

static int pread_all(int fd, void *buf, size_t len, uint64_t at) {
    for (char *p = buf; len;) {
        ssize_t r = pread(fd, p, len, (off_t)at);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) return -1;
        p += r, len -= (size_t)r, at += (uint64_t)r;
    }
    return 0;
}

static int pwrite_all(int fd, const void *buf, size_t len, uint64_t at) {
    for (const char *p = buf; len;) {
        ssize_t w = pwrite(fd, p, len, (off_t)at);
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return -1;
        p += w, len -= (size_t)w, at += (uint64_t)w;
    }
    return 0;
}

/* Copies the bytes read at off that never change. */
static void copy_read(struct copy *k, uint64_t off, const char *buf, size_t len) {
    size_t stable = !k->checked || off >= k->end ? 0 : k->end - off < len ? (size_t)(k->end - off) : len;
    if (stable && !copy_has(k, off, stable) && pwrite_all(k->fd, buf, stable, off) == 0) {
        copy_add(k, off, off + stable);
        copy_save(k);
    }
}

/* ---- asking the machine -------------------------------------------------------- */

void link_files_cancel(struct link_files *f) {
    /* Nonblocking. A full pipe already signals cancellation. */
    (void)backmux_write_all(f->cancel[1], "x", 1);
}

static int wait_read(struct link_files *f, void *buf, size_t n) {
    for (char *at = buf; n;) {
        struct pollfd p[] = {{.fd = f->from, .events = POLLIN}, {.fd = f->cancel[0], .events = POLLIN}};
#ifdef BACKMUX_TESTING
        if (f->entered >= 0) {
            (void)backmux_write_all(f->entered, "r", 1);
            f->entered = -1;
        }
#endif
        int ready = poll(p, 2, WAIT_MS);
        if (ready < 0 && errno == EINTR) continue;
        if (ready <= 0 || p[1].revents) return -1;
        ssize_t r = read(f->from, at, n);
        if (r < 0 && (errno == EINTR || errno == EAGAIN)) continue;
        if (r <= 0) return -1;
        at += r, n -= (size_t)r;
    }
    return 0;
}

static int read_head(struct link_files *f, char *head, size_t cap) {
    size_t n = 0;
    for (char c;;) {
        if (wait_read(f, &c, 1) != 0) {
            f->dead = true;
            return -1;
        }
        if (c == '\n') break;
        if (n + 1 < cap) head[n++] = c;
    }
    head[n] = '\0';
    f->answered = true;
    return 0;
}

/* A file's size and inode there, as an "o SIZE INODE" answer gave them:
 * the bytes copied are its own while its inode is the same. The bytes held
 * in memory stay while it has not changed. */
static void sized(struct copy *k, unsigned long long size, unsigned long long ino) {
    bool same = k->checked && k->ino == ino && k->size == size;
    if (k->fd < 0 && k->data[0]) k->fd = open(k->data, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    k->checked = k->fd >= 0;
    if (k->checked && k->ino != ino) copy_reset(k, ino);
    if (!same) k->win_len = 0;
    k->size = size;
}

/* The answer to the first request ("s runs"): whether the archive is there. */
static int read_probe(struct link_files *f) {
    char head[64];
    unsigned long long size, ino;
    f->probing = false;
    if (read_head(f, head, sizeof(head)) != 0) return -1;
    f->missing = sscanf(head, "o %llu %llu", &size, &ino) != 2;
    if (!f->missing) sized(&f->k[BACKMUX_RECORDING_RUNS], size, ino);
    return 0;
}

/* Sends one request and reads the first line of its answer into head. -1
 * when the machine does not answer. */
static int ask(struct link_files *f, const char *line, char *head, size_t cap) {
    if (f->dead || backmux_write_all(f->to, line, strlen(line)) != 0) {
        f->dead = true;
        return -1;
    }
    if (f->probing && read_probe(f) != 0) return -1;
    return read_head(f, head, cap);
}

/* One request for len bytes (at most PIECE) at off into buf; those that
 * never change are copied. */
static int fetch(struct link_files *f, int file, uint64_t off, char *buf, size_t len) {
    struct copy *k = &f->k[file];
    char line[80], head[64];
    unsigned long long got = 0;
    snprintf(line, sizeof(line), "r %s %llu %zu\n", kinds[file], (unsigned long long)off, len);
    if (ask(f, line, head, sizeof(head)) != 0 || sscanf(head, "d %llu", &got) != 1 || got != len) return -1;
    if (wait_read(f, buf, len) != 0) {
        f->dead = true;
        return -1;
    }
    copy_read(k, off, buf, len);
    return 0;
}

static int io_size(void *ctx, int file, uint64_t *size_out) {
    struct link_files *f = ctx;
    char line[32], head[64];
    unsigned long long size, ino;
    if (file < 0 || file > BACKMUX_RECORDING_PINOT) return -1;
    snprintf(line, sizeof(line), "s %s\n", kinds[file]);
    if (ask(f, line, head, sizeof(head)) != 0 || sscanf(head, "o %llu %llu", &size, &ino) != 2) return -1;
    sized(&f->k[file], size, ino);
    *size_out = size;
    return 0;
}

static int io_read(void *ctx, int file, uint64_t offset, void *data, size_t len) {
    struct link_files *f = ctx;
    if (file < 0 || file > BACKMUX_RECORDING_PINOT) return -1;
    struct copy *k = &f->k[file];
    if (k->win_len && k->win_at <= offset && offset + len <= k->win_at + k->win_len) {
        memcpy(data, k->win + (offset - k->win_at), len);
        return 0;
    }
    if (k->checked && copy_has(k, offset, len)) return pread_all(k->fd, data, len, offset);
    /* Pinot range headers are sparse. Read-ahead here would also fetch
     * the compressed payload of every unrelated chunk. */
    if (file != BACKMUX_RECORDING_PINOT && len < AHEAD && offset < k->size && (k->win || (k->win = malloc(AHEAD)))) {
        size_t want = k->size - offset < AHEAD ? (size_t)(k->size - offset) : AHEAD;
        k->win_len = 0; /* a failed read leaves part of it overwritten */
        if (want >= len && fetch(f, file, offset, k->win, want) == 0) {
            k->win_at = offset, k->win_len = want;
            memcpy(data, k->win, len);
            return 0;
        }
        if (f->dead) return -1;
    }
    for (char *at = data; len;) { /* a large read, or past the size last asked */
        size_t piece = len < PIECE ? len : PIECE;
        if (fetch(f, file, offset, at, piece) != 0) return -1;
        at += piece, offset += piece, len -= piece;
    }
    return 0;
}

/* ---- the copies of processes no longer listed ------------------------------------ */

struct listed_ids {
    const char *machine;
    char (*id)[ID_STR_LEN];
    size_t n, cap;
};

static bool collect(const struct link_row *row, void *v) {
    struct listed_ids *w = v;
    if (strcmp(row->machine, w->machine) != 0) return false;
    if (w->n == w->cap) {
        size_t cap = w->cap ? w->cap * 2 : 64;
        char (*grown)[ID_STR_LEN] = realloc(w->id, cap * sizeof(*grown));
        if (!grown) return true;
        w->id = grown, w->cap = cap;
    }
    memcpy(w->id[w->n++], row->id, ID_STR_LEN);
    return false;
}

/* The copies of processes the machine no longer lists go. Its list is
 * there only while the link is up: without it, nothing goes. */
static void prune(const struct backmux_store *store, const char *dir, const char *machine) {
    char list[BACKMUX_PATH_MAX];
    struct stat st;
    const char *home = backmux_console_home();
    if (backmux_checked_snprintf(list, sizeof(list), "%s/links/%s.list", store->base, machine) != 0 || stat(list, &st) != 0)
        return;
    struct listed_ids w = {.machine = machine};
    link_lists_each(store, home, collect, &w);
    DIR *d = opendir(dir);
    for (struct dirent *e; d && (e = readdir(d));) {
        if (strlen(e->d_name) <= ID_HEX_LEN || e->d_name[ID_HEX_LEN] != '.') continue;
        bool listed = false;
        for (size_t i = 0; i < w.n && !listed; i++) listed = !strncmp(e->d_name, w.id[i], ID_HEX_LEN);
        if (!listed) (void)unlinkat(dirfd(d), e->d_name, 0);
    }
    if (d) closedir(d);
    free(w.id);
}

/* ---- the stream ---------------------------------------------------------------- */

/* Requests are single lines smaller than PIPE_BUF. A full write pipe is
 * a failed transport, never a reason to block while cancelling a read. */
static struct link_files *connect_pipes(int to, int from) {
    struct link_files *f = calloc(1, sizeof(*f));
    if (!f || backmux_cloexec_pipe(f->cancel) != 0) {
        close(to), close(from);
        free(f);
        return NULL;
    }
    f->to = to, f->from = from;
    for (int i = 0; i <= BACKMUX_RECORDING_PINOT; i++) f->k[i].fd = -1;
#ifdef BACKMUX_TESTING
    f->entered = -1;
#endif
    int fds[] = {to, from, f->cancel[0], f->cancel[1]};
    for (size_t i = 0; i < sizeof(fds) / sizeof(*fds); i++) {
        int flags = fcntl(fds[i], F_GETFL);
        if (flags < 0 || fcntl(fds[i], F_SETFL, flags | O_NONBLOCK) < 0) {
            link_files_close(f);
            return NULL;
        }
    }
    return f;
}

#ifdef BACKMUX_TESTING
struct link_files *link_files_test_open(int to, int from, int entered) {
    struct link_files *f = connect_pipes(to, from);
    if (f) f->entered = entered;
    return f;
}
#endif

struct link_files *link_files_open(const struct backmux_store *store, const char *machine, const char *id) {
    if (!backmux_valid_alias(machine) || !backmux_valid_id(id)) return NULL;
    int to[2] = {-1, -1}, from[2] = {-1, -1};
    char *args[] = {"remote", "_files", (char *)machine, (char *)id, NULL};
    if (backmux_cloexec_pipe(to) != 0 || backmux_cloexec_pipe(from) != 0 ||
        mux_links_spawn(args, to[0], from[1], -1) != 0) {
        for (int i = 0; i < 2; i++) {
            if (to[i] >= 0) close(to[i]);
            if (from[i] >= 0) close(from[i]);
        }
        return NULL;
    }
    close(to[0]), close(from[1]);
    struct link_files *f = connect_pipes(to[1], from[0]);
    if (!f) return NULL;
    static const char probe[] = "s runs\n"; /* answered once the stream is up */
    f->probing = backmux_write_all(f->to, probe, sizeof(probe) - 1) == 0;
    f->dead = !f->probing;
    char dir[BACKMUX_PATH_MAX];
    bool cache = backmux_checked_snprintf(dir, sizeof(dir), "%s/links/cache/%s", store->base, machine) == 0 &&
                 backmux_mkdir_p_mode(dir, 0700) == 0;
    if (cache) prune(store, dir, machine);
    for (int i = 0; i <= BACKMUX_RECORDING_PINOT; i++) {
        /* .closing and .tail are replaced while the recording runs: never copied */
        if (cache && i == BACKMUX_RECORDING_RUNS) copy_open(&f->k[i], dir, id, kinds[i]);
    }
    return f;
}

int link_files_ready(struct link_files *f) {
    if (f->probing) {
        struct pollfd p = {.fd = f->from, .events = POLLIN};
        int ready = poll(&p, 1, 0);
        if (ready == 0) return 0;
        if (ready < 0 || !(p.revents & POLLIN)) f->dead = true;
        else (void)read_probe(f);
    }
    return f->dead || f->missing ? -1 : 1;
}

void link_files_close(struct link_files *f) {
    if (!f) return;
    close(f->cancel[0]), close(f->cancel[1]);
    close(f->to), close(f->from); /* the helper sees its input end, and ends */
    for (int i = 0; i <= BACKMUX_RECORDING_PINOT; i++) {
        if (f->k[i].fd >= 0) close(f->k[i].fd);
        free(f->k[i].win);
    }
    free(f);
}

void link_files_io(struct link_files *f, struct backmux_recording_io *io) {
    *io = (struct backmux_recording_io){.ctx = f, .size = io_size, .read_at = io_read};
}

void link_files_stable(struct link_files *f, int file, uint64_t end) {
    if (!f || file < 0 || file > BACKMUX_RECORDING_PINOT) return;
    struct copy *k = &f->k[file];
    uint64_t size;
    if (!k->checked && (!k->data[0] || io_size(f, file, &size) != 0)) return; /* its inode is not known yet */
    if (!k->checked || end <= k->end) return;
    k->end = end;
    copy_save(k);
    if (k->win_len) copy_read(k, k->win_at, k->win, k->win_len); /* read before the end was known */
}
