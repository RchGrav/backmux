#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"

static bool ended(const struct backmux_store *store, const char *id, const char *boot, bool include_lost) {
    struct backmux_run_record record;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &record, path, sizeof(path)) == 0) {
        enum run_state state = backmux_eval_state(&record, boot);
        backmux_free_run_record(&record);
        bool eligible = state == STATE_EXITED || state == STATE_FAILED || (include_lost && state == STATE_STALE);
        return eligible && !backmux_existing_run_claimed(store, id);
    }
    struct stat st;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.json", store->record_dir, id) != 0 ||
        lstat(path, &st) == 0 || errno != ENOENT) return false;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/.%s.reserve", store->record_dir, id) != 0) return false;
    if (lstat(path, &st) != 0) return errno == ENOENT;
    return time(NULL) - st.st_mtime >= 600 && !backmux_existing_run_claimed(store, id);
}

int backmux_collect_history(const struct backmux_store *store, const char *boot, bool include_lost, int *removed) {
    DIR *dir = opendir(store->log_dir);
    if (!dir) return errno == ENOENT ? 0 : -1;
    int result = 0, fd = dirfd(dir);
    for (;;) {
        errno = 0;
        struct dirent *entry = readdir(dir);
        if (!entry) {
            if (errno) result = -1;
            break;
        }
        const char *name = entry->d_name;
        if (!strncmp(name, ".acp-queue.tmp.", 15) ||
            (!strncmp(name, ".acp-queue.", 11) && backmux_has_suffix(name, ".tmp"))) {
            struct stat st;
            if (fstatat(fd, name, &st, AT_SYMLINK_NOFOLLOW) == 0 && S_ISREG(st.st_mode) &&
                time(NULL) - st.st_mtime > 60)
                (void)unlinkat(fd, name, 0);
            continue;
        }
        if (strlen(name) <= ID_HEX_LEN) continue;
        /* Sweep obsolete 64-hex legacy artifacts from before 12-hex IDs. */
        if (strlen(name) > 64 && strspn(name, "0123456789abcdef") == 64 &&
            (!strcmp(name + 64, ".history") || !strcmp(name + 64, ".scrollback") ||
             !strcmp(name + 64, ".screen") || !strcmp(name + 64, ".altscreen"))) {
            if (unlinkat(fd, name, 0) == 0) (*removed)++;
            else if (errno != ENOENT) result = -1;
            continue;
        }
        const char *ext = name + ID_HEX_LEN;
        bool log = !strcmp(ext, ".log") || !strcmp(ext, ".output");
        /* Collect run records, screen chunks, and legacy Format 6 / frame files together. */
        bool recording = backmux_recording_suffix(ext);
        bool legacy_file = !strcmp(ext, ".th6") || !strcmp(ext, ".th6.tail") ||
                           !strcmp(ext, ".th6.closing") || !strcmp(ext, ".th6.gap") ||
                           !strcmp(ext, ".screen") || !strcmp(ext, ".altscreen");
        bool log_gap = !strcmp(ext, ".log.gap");
        bool rec_gap = !strcmp(ext, ".runs.gap") || !strcmp(ext, ".pinot.gap");
        bool metadata = !strcmp(ext, ".history");
        if (!log && !recording && !legacy_file && !metadata && !log_gap && !rec_gap) continue;
        char id[ID_STR_LEN];
        memcpy(id, name, ID_HEX_LEN);
        id[ID_HEX_LEN] = '\0';
        if (!backmux_valid_id(id)) continue;

        int lock = backmux_store_lock(store->record_dir);
        if (lock < 0) { result = -1; break; }
        struct backmux_history h;
        if (backmux_history_read(store, id, &h) == 0 && ended(store, id, boot, include_lost)) {
            bool remove = ((log || log_gap) && !h.log_protected) ||
                          ((recording || rec_gap || legacy_file) && !h.recording_protected);
            if (remove) {
                int rc = unlinkat(fd, name, 0);
                if (rc && !strcmp(ext, ".pinot") && (errno == EISDIR || errno == EPERM))
                    rc = backmux_remove_pinot(fd, name);
                if (rc == 0) (*removed)++;
                else if (errno != ENOENT) result = -1;
            }
            /* The directory can return the metadata before the last file. */
            if ((metadata || remove) &&
                !backmux_media_exists(store, id, ".log") && !backmux_media_exists(store, id, ".output") &&
                !backmux_recording_exists(store, id) && !backmux_media_exists(store, id, ".log.gap") &&
                !backmux_media_exists(store, id, ".pinot.gap") &&
                !backmux_media_exists(store, id, ".runs.gap")) {
                char meta[ID_STR_LEN + 10];
                snprintf(meta, sizeof(meta), "%s.history", id);
                if (unlinkat(fd, meta, 0) != 0 && errno != ENOENT) result = -1;
            }
        }
        backmux_store_unlock(lock);
    }
    closedir(dir);
    backmux_sweep_auth_wraps(store->base);
    return result;
}
