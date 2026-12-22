/* console/broker_sender.c - name the sender of a message the console
 * delivers, and wake the console when a sender's record appears. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/core.h"
#include "backmux/console_internal.h"
#include "backmux/platform.h"
#include "backmux/store.h"

struct name_lookup {
    const char *name;
    char id[ID_STR_LEN];
    int matches;
};

static int match_record_name(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct name_lookup *nl = ctx;
    if (!r) return 0; /* a corrupt record */
    if (r->has_name && !strcmp(r->name, nl->name)) {
        snprintf(nl->id, sizeof(nl->id), "%s", id);
        nl->matches++;
    }
    return 0;
}

/* Who is speaking: the sender's process (its BACKMUX_ID, or a name), named as
 * its record names it now - so a renamed process is shown, and answered, by its
 * new name. Not a proof: anything that can reach this console runs as the
 * console's user (the socket admits no one else), and could as well type
 * any text with backmux send. Why no more than that: the session and
 * ancestry check this replaced guarded only against the user's own
 * processes, cost every agent a longer header and a verify step, and read
 * as "safe" when it meant only "from". 1 found, -1 no record (yet: a process
 * that messages the moment it starts can beat its own record write), 0 not
 * one process. */
int backmux_broker_resolve_sender(const char *record_dir, const char *claim, char *label, size_t n,
                                  char id[ID_STR_LEN]) {
    label[0] = '\0';
    id[0] = '\0';
    if (!record_dir) return 0;
    if (backmux_resolve_record_id(record_dir, claim, id, ID_STR_LEN) != 0) {
        struct name_lookup nl = {.name = claim};
        (void)backmux_for_each_record(record_dir, match_record_name, &nl);
        if (nl.matches != 1) return nl.matches == 0 ? -1 : 0;
        memcpy(id, nl.id, ID_STR_LEN);
    }
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(record_dir, id, &r, path, sizeof(path)) != 0) return -1;
    char display[ID_DISPLAY_HEX_LEN + 1];
    backmux_run_id_display(r.id, display);
    snprintf(label, n, "%s", r.has_name && r.name[0] ? r.name : display);
    backmux_free_run_record(&r);
    return 1;
}

/* While a message waits for its sender's record: the descriptor that becomes
 * readable when a record in RECORD_DIR is written or removed (inotify on
 * Linux, a kqueue on macOS), armed on the first call; -1 if none can be set. */
int backmux_broker_sender_watch_fd(struct backmux_event_watch *w, const char *record_dir) {
    if (!w->watching_path && (!record_dir || !backmux_event_watch_add_dir(w, record_dir))) return -1;
    return w->watch_fd;
}

struct bm_broker_tap *backmux_broker_tap_open_for(const struct backmux_store *store, const char *run_id,
                                                  uint16_t rows, uint16_t cols, bool is_pty) {
    if (!store || !store->console_dir[0] || !run_id || !run_id[0]) return NULL;
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.pinot.sock", store->console_dir, run_id) != 0)
        return NULL;
    return bm_broker_tap_open(path, rows, cols, is_pty);
}

void backmux_broker_own_like_log(int logfd, int fd) {
    struct stat st;
    if (geteuid() == 0 && logfd >= 0 && fstat(logfd, &st) == 0 && st.st_uid != 0)
        if (fchown(fd, st.st_uid, st.st_gid) != 0) { /* best effort: stays root's */ }
}

void backmux_broker_write_beside_log(const struct backmux_store *store, const char *run_id,
                                     const char *log_path, int logfd, const char *suffix,
                                     const unsigned char *blob, size_t len) {
    size_t ll = log_path ? strlen(log_path) : 0;
    if (ll < 5 || strcmp(log_path + ll - 4, ".log") != 0) return;
    char path[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%.*s%s", (int)(ll - 4), log_path, suffix) != 0 ||
        backmux_checked_snprintf(tmp, sizeof(tmp), "%s.tmp.%ld", path, (long)getpid()) != 0)
        return;
    int lock = backmux_store_lock(store->record_dir);
    if (lock < 0) return;
    struct stat named, opened;
    int fd = -1;
    if (backmux_owns_console(store, run_id, getpid()) &&
        lstat(log_path, &named) == 0 && fstat(logfd, &opened) == 0 &&
        named.st_dev == opened.st_dev && named.st_ino == opened.st_ino)
        fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd >= 0) {
        backmux_broker_own_like_log(logfd, fd);
        bool ok = backmux_write_all(fd, blob, len) == 0;
        if (close(fd) != 0) ok = false;
        if (!ok || rename(tmp, path) != 0) unlink(tmp);
    }
    backmux_store_unlock(lock);
}

struct backmux_recorder *backmux_recorder_open(const char *log_path, int logfd, struct backmux_screen *screen,
                                                bool pty, bool split_output, struct bm_broker_tap *tap) {
    uint64_t origin;
    struct backmux_recorder *r = backmux_recorder_index_open(log_path, logfd, screen, pty, split_output, &origin);
    if (r && !bm_broker_tap_record(tap, log_path, origin))
        (void)backmux_capture_gap(log_path, ".pinot", 0);
    return r;
}
