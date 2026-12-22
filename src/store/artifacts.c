#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/store.h"

void backmux_unlink_saved_frames(const struct backmux_store *store, const char *id) {
    static const char *const suffixes[] = {".screen", ".altscreen"};
    char path[BACKMUX_PATH_MAX];
    for (size_t i = 0; i < sizeof(suffixes) / sizeof(*suffixes); i++)
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s%s", store->log_dir, id, suffixes[i]) == 0)
            unlink(path);
}

bool backmux_owns_console(const struct backmux_store *store, const char *id, pid_t broker) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return false;
    bool same = r.has_console && r.has_broker && r.broker_pid == broker;
    backmux_free_run_record(&r);
    return same;
}

/* Only descend through launch directories. Neither accounting nor removal
 * follows a symlink, or treats unrelated children as capture files. */
static int pinot_tree(int parent, const char *name, bool launch, bool remove, uint64_t *total) {
    int fd = openat(parent, name, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return -1;
    DIR *dir = fdopendir(fd);
    if (!dir) { close(fd); return -1; }
    int error = 0;
    for (;;) {
        errno = 0;
        struct dirent *ent = readdir(dir);
        if (!ent) { error = errno; break; }
        const char *n = ent->d_name;
        if (!strcmp(n, ".") || !strcmp(n, "..")) continue;
        struct stat st;
        if (fstatat(fd, n, &st, AT_SYMLINK_NOFOLLOW)) {
            if (errno == ENOENT) continue;
            error = errno;
            break;
        }
        if (!launch && S_ISDIR(st.st_mode) && strlen(n) == 16 && strspn(n, "0123456789abcdef") == 16) {
            if (pinot_tree(fd, n, true, remove, total) != 0) { error = errno; break; }
            continue;
        }
        size_t split = strspn(n, "0123456789");
        if (!S_ISREG(st.st_mode) || !split || n[split] != '_' || !n[split + 1] ||
            n[split + 1 + strspn(n + split + 1, "0123456789abcdef")]) continue;
        if (remove && unlinkat(fd, n, 0) && errno != ENOENT) { error = errno; break; }
        if ((uint64_t)st.st_blocks > (UINT64_MAX - *total) / 512) { error = EOVERFLOW; break; }
        *total += (uint64_t)st.st_blocks * 512;
    }
    closedir(dir);
    if (error) { errno = error; return -1; }
    return remove ? unlinkat(parent, name, AT_REMOVEDIR) : 0;
}

uint64_t backmux_pinot_allocated(int dir, const char *name) {
    uint64_t bytes = 0;
    return pinot_tree(dir, name, false, false, &bytes) ? UINT64_MAX : bytes;
}

int backmux_remove_pinot(int dir, const char *name) {
    uint64_t bytes = 0;
    return pinot_tree(dir, name, false, true, &bytes);
}

void backmux_unlink_log_artifacts(const char *log_path) {
    static const char *const suffixes[] = {
        ".log.gap", ".runs.gap", ".pinot.gap", ".th6.gap", ".log", ".screen", ".altscreen", ".msgs", ".runs", ".th6", ".th6.tail",
        ".th6.closing", ".output", ".history", ".acp.queue", ".acp.queue.lock", ".acp.name"
    };
    size_t len = strlen(log_path);
    if (len < 5 || strcmp(log_path + len - 4, ".log")) return;
    char path[BACKMUX_PATH_MAX];
    if (!backmux_checked_snprintf(path, sizeof(path), "%.*s.pinot", (int)(len - 4), log_path))
        (void)backmux_remove_pinot(AT_FDCWD, path);
    for (size_t i = 0; i < sizeof(suffixes) / sizeof(suffixes[0]); i++)
        if (backmux_checked_snprintf(path, sizeof(path), "%.*s%s", (int)(len - 4), log_path, suffixes[i]) == 0)
            unlink(path);
}

static const char *const recording_parts[] = {".runs", ".pinot", ".th6", ".th6.tail", ".th6.closing"};

bool backmux_recording_suffix(const char *suffix) {
    for (size_t i = 0; i < sizeof(recording_parts) / sizeof(*recording_parts); i++)
        if (!strcmp(suffix, recording_parts[i])) return true;
    return false;
}

/* During a handoff two names may refer to one allocation. Count it
 * under the first recording suffix, independent of directory order. */
bool backmux_recording_duplicate(int dir, const char *name, const struct stat *st) {
    if (st->st_nlink < 2) return false;
    for (size_t i = 0; i < sizeof(recording_parts) / sizeof(*recording_parts); i++) {
        if (!strcmp(name + ID_HEX_LEN, recording_parts[i])) break;
        char other[ID_STR_LEN + 16];
        struct stat prev;
        snprintf(other, sizeof(other), "%.*s%s", ID_HEX_LEN, name, recording_parts[i]);
        if (!fstatat(dir, other, &prev, AT_SYMLINK_NOFOLLOW) &&
            prev.st_dev == st->st_dev && prev.st_ino == st->st_ino) return true;
    }
    return false;
}

bool backmux_recording_exists(const struct backmux_store *store, const char *id) {
    for (size_t i = 0; i < sizeof(recording_parts) / sizeof(*recording_parts); i++)
        if (backmux_media_exists(store, id, recording_parts[i])) return true;
    return false;
}

uint64_t backmux_recording_allocated_at(int dir, const char *id) {
    if (dir < 0 || !backmux_valid_id(id)) return UINT64_MAX;
    uint64_t total = 0;
    for (size_t i = 0; i < sizeof(recording_parts) / sizeof(*recording_parts); ++i) {
        struct stat st;
        char name[ID_STR_LEN + 16];
        snprintf(name, sizeof(name), "%s%s", id, recording_parts[i]);
        if (fstatat(dir, name, &st, AT_SYMLINK_NOFOLLOW) != 0) {
            if (errno == ENOENT) continue;
            return UINT64_MAX;
        }
        if (S_ISDIR(st.st_mode) && !strcmp(name + ID_HEX_LEN, ".pinot")) {
            uint64_t bytes = backmux_pinot_allocated(dir, name);
            if (bytes == UINT64_MAX || bytes > UINT64_MAX - total) return UINT64_MAX;
            total += bytes;
            continue;
        }
        if (!S_ISREG(st.st_mode) || backmux_recording_duplicate(dir, name, &st)) continue;
        if ((uint64_t)st.st_blocks > (UINT64_MAX - total) / 512) return UINT64_MAX;
        total += (uint64_t)st.st_blocks * 512;
    }
    return total;
}

/* st_blocks reports allocated space in 512-byte units. */
int backmux_recording_disk_bytes(const struct backmux_store *store, uint64_t *bytes) {
    DIR *dir = opendir(store->log_dir);
    if (!dir) return -1;
    int fd = dirfd(dir);
    uint64_t total = 0;
    for (;;) {
        errno = 0;
        struct dirent *entry = readdir(dir);
        if (!entry) break;
        const char *name = entry->d_name;
        /* The archive, and the screens beside it. */
        if (strlen(name) <= ID_HEX_LEN || !backmux_recording_suffix(name + ID_HEX_LEN)) continue;
        char id[ID_STR_LEN];
        memcpy(id, name, ID_HEX_LEN);
        id[ID_HEX_LEN] = '\0';
        if (!backmux_valid_id(id)) continue;
        struct stat st;
        if (fstatat(fd, name, &st, AT_SYMLINK_NOFOLLOW) != 0) {
            if (errno == ENOENT) continue;
            break;
        }
        if (S_ISDIR(st.st_mode) && !strcmp(name + ID_HEX_LEN, ".pinot")) {
            uint64_t bytes = backmux_pinot_allocated(fd, name);
            if (bytes == UINT64_MAX || bytes > UINT64_MAX - total) { if (!errno) errno = EOVERFLOW; break; }
            total += bytes;
            continue;
        }
        if (!S_ISREG(st.st_mode) || st.st_blocks <= 0 || backmux_recording_duplicate(fd, name, &st)) continue;
        uint64_t blocks = (uint64_t)st.st_blocks;
        if (blocks > (UINT64_MAX - total) / 512) {
            errno = EOVERFLOW;
            break;
        }
        total += blocks * 512;
    }
    int error = errno;
    closedir(dir);
    if (error) { errno = error; return -1; }
    *bytes = total;
    return 0;
}

static void remove_shim_leaf(const char *dir_path) {
    char child[BACKMUX_PATH_MAX];
    static const char *const shims[] = {"xdg-open", "open"};
    for (size_t i = 0; i < sizeof(shims) / sizeof(shims[0]); i++) {
        if (backmux_checked_snprintf(child, sizeof(child), "%s/%s", dir_path, shims[i]) == 0)
            (void)unlink(child);
    }
    (void)rmdir(dir_path);
}

/* Remove stale browser-shim directories left behind by crashed sign-in runs
 * (matching <prefix><pid> or <prefix><pid>-<seq> where <pid> is dead and owned
 * by geteuid()). Never removes the shared auth-wrap parent so concurrent
 * interfaces cannot race on create(). */
static void sweep_wrap_dir(const char *parent, const char *prefix) {
    if (!parent || !*parent) return;
    DIR *dir = opendir(parent);
    if (!dir) return;
    size_t plen = strlen(prefix);
    uid_t me = geteuid();
    struct dirent *e;
    while ((e = readdir(dir)) != NULL) {
        const char *name = e->d_name;
        if (strncmp(name, prefix, plen) != 0) continue;
        const char *p = name + plen;
        if (*p < '1' || *p > '9') continue;
        char *end = NULL;
        long pid_val = strtol(p, &end, 10);
        if (!end || (*end != '\0' && *end != '-') || pid_val <= 0 || pid_val > INT_MAX) continue;
        pid_t pid = (pid_t)pid_val;
        if (kill(pid, 0) == 0 || errno != ESRCH) continue;
        char path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", parent, name) != 0) continue;
        struct stat st;
        if (lstat(path, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != me) continue;
        if (*end == '\0') {
            DIR *sub = opendir(path);
            if (sub) {
                struct dirent *se;
                while ((se = readdir(sub)) != NULL) {
                    if (!strcmp(se->d_name, ".") || !strcmp(se->d_name, "..")) continue;
                    char sp[BACKMUX_PATH_MAX];
                    struct stat sst;
                    if (backmux_checked_snprintf(sp, sizeof(sp), "%s/%s", path, se->d_name) == 0 &&
                        lstat(sp, &sst) == 0 && S_ISDIR(sst.st_mode) && sst.st_uid == me)
                        remove_shim_leaf(sp);
                }
                closedir(sub);
            }
        }
        remove_shim_leaf(path);
    }
    closedir(dir);
}

void backmux_sweep_auth_wraps(const char *store_base) {
    if (store_base && *store_base) {
        char wrap_root[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(wrap_root, sizeof(wrap_root), "%s/auth-wrap", store_base) == 0)
            sweep_wrap_dir(wrap_root, "");
    }
    const char *tmp = getenv("TMPDIR");
    if (tmp && *tmp) sweep_wrap_dir(tmp, "backmux-auth-wrap-");
    if (!tmp || strcmp(tmp, "/tmp") != 0) sweep_wrap_dir("/tmp", "backmux-auth-wrap-");
}
