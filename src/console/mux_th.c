/* console/mux_th.c - a pane's recording, as the terminal reads it
 * (mux_th.h): the archive the pane's broker writes (record.c), opened
 * read-only, here or on the pane's machine. */
#include "mux_th.h"
#include "link_files.h"
#include "th_rec.h"
#include <ctype.h>
#include <dirent.h>

static int io_read_at(void *ctx, uint64_t offset, void *data, size_t len) {
    int fd = *(int *)ctx;
    size_t got = 0;
    while (got < len) {
        ssize_t n = pread(fd, (char *)data + got, len - got, (off_t)(offset + got));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1;
        got += (size_t)n;
    }
    return 0;
}

static int io_size(void *ctx, uint64_t *size_out) {
    struct stat st;
    if (fstat(*(int *)ctx, &st) != 0) return -1;
    *size_out = (uint64_t)st.st_size;
    return 0;
}

/* A reader never writes: the calls only a writer makes fail if asked. */
static int io_append(void *ctx, const void *data, size_t len, uint64_t *at) {
    (void)ctx, (void)data, (void)len, (void)at;
    return -1;
}

static int io_nothing(void *ctx) {
    (void)ctx;
    return 0;
}

#define LINK_CONNECT_MS 20000 /* the machine's command connects first */

bool mux_th_linked(const struct mux_th_src *src) { return src->link != NULL; }

static bool parse_origin_hex(const char *name, uint64_t *out) {
    if (strlen(name) != 16) return false;
    for (int i = 0; i < 16; i++)
        if (!isxdigit((unsigned char)name[i])) return false;
    char *end = NULL;
    uint64_t v = strtoull(name, &end, 16);
    if (!end || *end != '\0') return false;
    *out = v;
    return true;
}

static bool parse_chunk_idx(const char *name, unsigned long *out) {
    if (!isdigit((unsigned char)name[0])) return false;
    char *end = NULL;
    unsigned long idx = strtoul(name, &end, 10);
    if (!end || end == name || *end != '_' || !isxdigit((unsigned char)end[1])) return false;
    *out = idx;
    return true;
}

void mux_th_watch(struct backmux_event_watch *w, const char *runs_path) {
    backmux_event_watch_init(w);
    if (!runs_path || !*runs_path) return;
    (void)backmux_event_watch_add_file(w, -1, runs_path);
    size_t n = strlen(runs_path);
    if (n < 6 || strcmp(runs_path + n - 5, ".runs") != 0) return;
    char pinot_dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(pinot_dir, sizeof(pinot_dir), "%.*s.pinot", (int)(n - 5), runs_path) != 0) return;
    if (!backmux_event_watch_add_dir_updates(w, pinot_dir)) {
        char *slash = strrchr(pinot_dir, '/');
        if (slash) *slash = '\0';
        (void)backmux_event_watch_add_dir_create(w, slash ? pinot_dir : ".");
        if (slash) *slash = '/';
        if (!backmux_event_watch_add_dir_updates(w, pinot_dir)) return;
    }
    DIR *d = opendir(pinot_dir);
    if (!d) return;
    bool have_origin = false;
    uint64_t best_origin = 0;
    char best_name[24] = "";
    struct dirent *e;
    while ((e = readdir(d)) != NULL) {
        uint64_t v = 0;
        if (parse_origin_hex(e->d_name, &v) && (!have_origin || v > best_origin)) {
            have_origin = true;
            best_origin = v;
            memcpy(best_name, e->d_name, 17);
        }
    }
    closedir(d);
    if (!have_origin) return;
    char origin_dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(origin_dir, sizeof(origin_dir), "%s/%s", pinot_dir, best_name) != 0) return;
    (void)backmux_event_watch_add_dir_updates(w, origin_dir);
    DIR *od = opendir(origin_dir);
    if (!od) return;
    bool have_chunk = false;
    unsigned long best_idx = 0;
    char best_chunk[64] = "";
    while ((e = readdir(od)) != NULL) {
        unsigned long idx = 0;
        size_t len = strlen(e->d_name);
        if (len < sizeof(best_chunk) && parse_chunk_idx(e->d_name, &idx) && (!have_chunk || idx > best_idx)) {
            have_chunk = true;
            best_idx = idx;
            memcpy(best_chunk, e->d_name, len + 1);
        }
    }
    closedir(od);
    if (!have_chunk) return;
    char chunk_path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(chunk_path, sizeof(chunk_path), "%s/%s", origin_dir, best_chunk) == 0)
        (void)backmux_event_watch_add_file(w, -1, chunk_path);
}

void mux_th_wait_arm(struct mux_th_wait *wt, const struct mux *m, const struct pane *p) {
    if (wt->watching) backmux_event_watch_close(&wt->watch);
    backmux_event_watch_init(&wt->watch);
    wt->watching = false;
    wt->waited_beat = false;
    wt->runs_path[0] = '\0';
    if (!p->machine[0] && !p->ended &&
        backmux_checked_snprintf(wt->runs_path, sizeof(wt->runs_path), "%s/%s.runs", m->store->log_dir, p->id) == 0) {
        mux_th_watch(&wt->watch, wt->runs_path);
        wt->watching = true;
    }
}

void mux_th_wait_rearm(struct mux_th_wait *wt) {
    if (wt->watching) backmux_event_watch_close(&wt->watch);
    mux_th_watch(&wt->watch, wt->runs_path);
    wt->watching = wt->runs_path[0] != '\0';
}

bool mux_th_wait_begin(struct mux_th_wait *wt, struct mux_history_pending *pending,
                       bool ended, bool linked, bool unsupported) {
    if (ended || linked || unsupported || wt->waited_beat) return false;
    wt->waited_beat = true;
    pending->deadline = mux_mono_ms() + 150;
    return true;
}

void mux_th_wait_close(struct mux_th_wait *wt, struct mux_history_pending *pending) {
    if (pending && !pending->connecting) pending->deadline = 0;
    if (wt->watching) backmux_event_watch_close(&wt->watch);
    else backmux_event_watch_init(&wt->watch);
    wt->watching = false;
}

int64_t mux_th_local_due(const struct mux_history_pending *pending, const struct backmux_event_watch *w, int64_t now) {
    if (!pending->deadline || pending->connecting) return -1;
    int64_t rem = pending->deadline > now ? pending->deadline - now : 0;
    /* Kernel file watches wake immediately; poll only where OS file events are unavailable. */
    return w->watching_path ? rem : (rem < 16 ? rem : 16);
}

static th_reader *open_here(const struct mux *m, const struct pane *p, struct mux_th_src *src) {
    char path[BACKMUX_PATH_MAX];
    th_reader *r = NULL;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.runs", m->store->log_dir, p->id) != 0) return NULL;
    src->fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    struct stat st;
    if (src->fd < 0) return NULL;
    if (fstat(src->fd, &st) != 0 || !S_ISREG(st.st_mode)) {
        close(src->fd);
        src->fd = -1;
        return NULL;
    }
    /* The reader retains the pointer to the caller's file descriptor. */
    th_io io = {.ctx = &src->fd, .append = io_append, .read_at = io_read_at, .size = io_size, .flush = io_nothing, .sync = io_nothing};
    if (th_reader_open(&r, &io) != TH_OK) {
        close(src->fd);
        src->fd = -1;
        return NULL;
    }
    return r;
}

/* A linked pane waits for the file stream. Local reads use the published tail. */
th_reader *mux_th_open(const struct mux *m, struct pane *p, struct mux_th_src *src, struct mux_history_pending *pending) {
    th_reader *r;
    *pending = (struct mux_history_pending){0};
    if (!src->link) src->fd = -1;
    if (p->machine[0] && !src->link) {
        if (!(src->link = link_files_open(m->store, p->machine, p->id))) return NULL;
        link_files_io(src->link, &src->io);
        *pending = (struct mux_history_pending){.connecting = true, .deadline = mux_mono_ms() + LINK_CONNECT_MS};
        return NULL;
    }
    if (src->link) r = link_files_ready(src->link) > 0 ? backmux_archive_open_io(&src->io) : NULL;
    else r = open_here(m, p, src);
    uint64_t committed_end;
    if (r && src->link && th_reader_committed_end(r, &committed_end) == TH_OK)
        link_files_stable(src->link, BACKMUX_RECORDING_RUNS, committed_end);
    return r;
}

bool mux_th_waiting(struct mux_history_pending *pending, struct mux_th_src *src, th_reader *r, int64_t now) {
    if (!pending->deadline) return false;
    (void)r;
    if (pending->connecting && now < pending->deadline && link_files_ready(src->link) == 0) return true;
    pending->deadline = 0;
    pending->connecting = false;
    return false;
}

void mux_th_moves(const struct mux *m, const struct pane *p, struct mux_th_src *src, struct backmux_moves *moves) {
    char archive[BACKMUX_PATH_MAX];
    if (src->link) backmux_moves_open_io(moves, &src->io);
    else if (backmux_checked_snprintf(archive, sizeof(archive), "%s/%s.runs", m->store->log_dir, p->id) == 0)
        backmux_moves_open(moves, archive);
}

bool mux_th_refresh(struct mux_th_src *src, th_reader *r, struct backmux_moves *moves) {
    uint64_t stable;
    if (moves) {
        backmux_moves_refresh(moves);
    }
    if (th_reader_refresh(r) != TH_OK) return false;
    if (src->link && th_reader_committed_end(r, &stable) == TH_OK) link_files_stable(src->link, BACKMUX_RECORDING_RUNS, stable);
    return true;
}

void mux_th_close(struct mux_th_src *src) {
    if (src->fd >= 0) close(src->fd);
    link_files_close(src->link);
    *src = (struct mux_th_src){.fd = -1};
}
