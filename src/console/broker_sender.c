/* console/broker_sender.c - name the sender of a message the console
 * delivers, and wake the console when a sender's record appears. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/core.h"
#include "backmux/console_internal.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/term.h"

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

int backmux_broker_emit_pane_size(int fd, struct bm_broker_tap *tap, uint16_t fallback_rows, uint16_t fallback_cols) {
    if (fd < 0) return 0;
    uint16_t rows = fallback_rows, cols = fallback_cols;
    uint32_t epoch = 1, rev = 0;
    uint8_t flags = 1;
    if (tap) bm_broker_tap_query_state(tap, &rows, &cols, &epoch, &rev, &flags);
    unsigned char pkt[CONSOLE_FRAME_HEADER_LEN + CONSOLE_SIZE_PAYLOAD_LEN];
    pkt[0] = CONSOLE_OUTPUT_SIZE;
    console_store_be16(pkt + 1, CONSOLE_SIZE_PAYLOAD_LEN);
    console_store_be16(pkt + 3, rows);
    console_store_be16(pkt + 5, cols);
    console_store_be32(pkt + 7, epoch);
    console_store_be32(pkt + 11, rev);
    pkt[15] = flags;
    return backmux_console_write_wait(fd, pkt, sizeof(pkt));
}

void backmux_broker_reply_size_state(const struct bm_broker_tap *tap, int output_fd) {
    char json[1024] = "{}";
    if (tap) (void)bm_broker_tap_state_json(tap, json, sizeof(json));
    char out[1088];
    int n = snprintf(out, sizeof(out), "ok %s\n", json);
    if (n <= 0) return;
    unsigned char len[4];
    console_store_be32(len, (uint32_t)n);
    if (backmux_console_write_wait(output_fd, len, 4) == 0)
        (void)backmux_console_write_wait(output_fd, out, (size_t)n);
}

static const char EOF_ECHO[] = "^D\b\b";

void backmux_broker_send_eof(int in_fd, bool *eof_echo, size_t *eof_echo_got) {
    if (in_fd < 0) return;
    struct termios t;
    bool have = tcgetattr(in_fd, &t) == 0;
    unsigned char eof = have && t.c_cc[VEOF] != _POSIX_VDISABLE ? t.c_cc[VEOF] : 0x04;
#ifdef __APPLE__
    if (have && eof == 0x04 && (t.c_lflag & ICANON) && (t.c_lflag & ECHO) && (t.c_lflag & ECHOCTL)) {
        *eof_echo = true;
        *eof_echo_got = 0;
    }
#else
    (void)eof_echo;
    (void)eof_echo_got;
#endif
    (void)backmux_write_all(in_fd, &eof, 1);
}

size_t backmux_broker_strip_eof_echo(bool *eof_echo, size_t *eof_echo_got, const char *in, size_t n, char *out) {
    size_t o = 0;
    for (size_t i = 0; i < n; i++) {
        if (!*eof_echo) {
            out[o++] = in[i];
            continue;
        }
        if (in[i] == EOF_ECHO[*eof_echo_got]) {
            if (++(*eof_echo_got) == sizeof(EOF_ECHO) - 1) *eof_echo = false;
            continue;
        }
        memcpy(out + o, EOF_ECHO, *eof_echo_got);
        o += *eof_echo_got;
        *eof_echo_got = 0;
        if (in[i] == EOF_ECHO[0]) *eof_echo_got = 1;
        else out[o++] = in[i];
    }
    return o;
}

const char *backmux_broker_signal_target(const char *args, bool relay, pid_t target, bool target_done) {
    const char *v = backmux_console_kv_get(args, "sig");
    int sig = v ? atoi(v) : 0;
    if (sig != SIGTERM && sig != SIGKILL && sig != SIGINT && sig != SIGHUP)
        return "error unsupported signal\n";
    if (relay) sig = sig == SIGHUP ? SIGUSR1 : sig == SIGKILL ? SIGUSR2 : sig;
    if (target <= 0) return "error the process has ended\n";
    bool pg_ok = !target_done && kill(-target, sig) == 0;
    int sess = !relay ? backmux_signal_session(target, sig == SIGKILL ? 0 : target, sig, NULL) : 0;
    if (!pg_ok && sess == 0) return "error the process has ended\n";
    return NULL;
}
