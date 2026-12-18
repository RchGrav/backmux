#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"

/* Older readers expect the exit code and name on the first line. A
 * restored wait also requires the execution ID on the second line.
 * Record publication time under the store lock. Filesystem timestamps
 * can tie when a name is reused by two short jobs. */
struct exit_note {
    char name[ALIAS_MAX_LEN + 1], execution[33];
    int code, term_signal;
    struct timespec modified;
};

void backmux_write_exit_note(const struct backmux_store *store, const struct backmux_run_record *r) {
    char path[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/.%s.exit.tmp", store->record_dir, r->id) != 0) return;
    int fd = backmux_open_unique_temp(store->record_dir, "exit", 0600, tmp, sizeof(tmp));
    if (fd < 0) return;
    char line[ALIAS_MAX_LEN + 96];
    struct timespec now = {0};
    (void)clock_gettime(CLOCK_REALTIME, &now);
    int n = snprintf(line, sizeof(line), "%d %s\n%s %d\n%lld %ld\n", r->exit_code, r->has_name ? r->name : "",
                     r->execution_id, r->has_term_signal ? r->term_signal : 0, (long long)now.tv_sec, now.tv_nsec);
    struct stat dir;
    bool ok = n > 0 && (size_t)n < sizeof(line);
    if (geteuid() == 0 && stat(store->record_dir, &dir) == 0 && dir.st_uid)
        ok = ok && fchown(fd, dir.st_uid, dir.st_gid) == 0;
    if (!ok || backmux_write_all(fd, line, (size_t)n) != 0) ok = false;
    if (close(fd) || !ok || rename(tmp, path)) unlink(tmp);
}

static bool read_note(const struct backmux_store *store, const char *id, struct exit_note *note) {
    char path[BACKMUX_PATH_MAX], buf[ALIAS_MAX_LEN + 96];
    if (!backmux_valid_id(id) ||
        backmux_checked_snprintf(path, sizeof(path), "%s/.%s.exit.tmp", store->record_dir, id) != 0) return false;
    int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return false;
    struct stat st;
    ssize_t got = fstat(fd, &st) == 0 && S_ISREG(st.st_mode) ? read(fd, buf, sizeof(buf) - 1) : -1;
    close(fd);
    if (got <= 0 || time(NULL) - st.st_mtime > 60) return false;
    buf[got] = 0;
    char *second = strchr(buf, '\n');
    if (second) *second++ = 0;
    memset(note, 0, sizeof(*note));
    if (sscanf(buf, "%3d %64s", &note->code, note->name) < 1 || note->code < 0 || note->code > 255) return false;
    if (second && sscanf(second, "%32[0-9a-f] %3d", note->execution, &note->term_signal) != 2)
        note->execution[0] = 0;
#ifdef __APPLE__
    note->modified = st.st_mtimespec;
#else
    note->modified = st.st_mtim;
#endif
    const char *third = second ? strchr(second, '\n') : NULL;
    long long seconds;
    long nanos;
    if (third && sscanf(third + 1, "%18lld %9ld", &seconds, &nanos) == 2 && seconds > 0 && nanos >= 0)
        note->modified = (struct timespec){.tv_sec = (time_t)seconds, .tv_nsec = nanos};
    return true;
}

bool backmux_removed_execution(const struct backmux_store *store, const char *id, const char *execution,
                               int *code, int *term_signal) {
    struct exit_note note;
    if (!store || !read_note(store, id, &note)) return false;
    if (execution && *execution && strcmp(execution, note.execution)) return false;
    *code = note.code;
    if (term_signal) *term_signal = note.term_signal;
    return true;
}

bool backmux_auto_removed_exit(const struct backmux_store *store, const char *token, int *code) {
    if (!store || !token || !*token) return false;
    if (backmux_valid_id(token)) return backmux_removed_execution(store, token, NULL, code, NULL);
    DIR *d = opendir(store->record_dir);
    if (!d) return false;
    bool prefix = backmux_valid_id_prefix(token), found = false;
    struct timespec newest = {0};
    const struct dirent *e;
    while ((e = readdir(d))) {
        size_t n = strlen(e->d_name);
        if (e->d_name[0] != '.' || n != ID_STR_LEN + 9 || strcmp(e->d_name + n - 9, ".exit.tmp") != 0) continue;
        char id[ID_STR_LEN];
        memcpy(id, e->d_name + 1, ID_STR_LEN - 1);
        id[ID_STR_LEN - 1] = 0;
        struct exit_note note;
        if (!read_note(store, id, &note)) continue;
        if (strcmp(token, note.name) && !(prefix && !strncmp(token, id, strlen(token)))) continue;
        if (!found || note.modified.tv_sec > newest.tv_sec ||
            (note.modified.tv_sec == newest.tv_sec && note.modified.tv_nsec > newest.tv_nsec)) {
            found = true;
            newest = note.modified;
            *code = note.code;
        }
    }
    closedir(d);
    return found;
}
