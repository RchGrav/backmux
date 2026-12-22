#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"

struct inventory {
    struct backmux_session_item *items;
    size_t count, capacity;
    const char *boot_id;
    bool need_reconcile;
};

static struct backmux_session_item *append(struct inventory *items, const char *id) {
    if (items->count == items->capacity) {
        size_t cap = items->capacity ? items->capacity * 2 : 64;
        if (cap < items->capacity || cap > SIZE_MAX / sizeof(*items->items)) return NULL;
        void *buf = realloc(items->items, cap * sizeof(*items->items));
        if (!buf) return NULL;
        items->items = buf;
        items->capacity = cap;
    }
    struct backmux_session_item *item = &items->items[items->count++];
    *item = (struct backmux_session_item){0};
    snprintf(item->id, sizeof(item->id), "%s", id);
    return item;
}

static bool record_is_lost(const struct backmux_run_record *r, const char *boot_id) {
    if (r->has_state && !strcmp(r->state, "lost")) return true;
    if (r->has_exit_code || r->has_term_signal) return false;
    if (r->has_launch_error && r->launch_error[0] != '\0') return false;
    if (r->has_state && (!strcmp(r->state, "failed") || !strcmp(r->state, "created") || !strcmp(r->state, "exited")))
        return false;
    return r->has_boot && boot_id && boot_id[0] && strcmp(r->boot_id, boot_id) != 0;
}

static int saved_record(const char *id, const char *path, struct backmux_run_record *r, void *data) {
    (void)path;
    if (!r) return 0;
    struct inventory *inv = data;
    if (backmux_record_needs_prior_boot_reconcile(r, inv->boot_id)) inv->need_reconcile = true;
    struct backmux_session_item *item = append(inv, id);
    if (!item) return -1;
    item->has_record = true;
    item->saved = r->saved;
    item->protected = backmux_process_keep_running(r);
    item->lost = record_is_lost(r, inv->boot_id);
    item->created_ns = r->created_unix_ns;
    if (r->has_name) snprintf(item->name, sizeof(item->name), "%s", r->name);
    return 0;
}

static int add_media(const struct backmux_store *store, struct inventory *items) {
    DIR *dir = opendir(store->log_dir);
    if (!dir) return errno == ENOENT ? 0 : -1;
    int rc = 0;
    for (;;) {
        errno = 0;
        const struct dirent *entry = readdir(dir);
        if (!entry) { if (errno) rc = -1; break; }
        if (strlen(entry->d_name) <= ID_HEX_LEN) continue;
        const char *suffix = entry->d_name + ID_HEX_LEN;
        bool log = !strcmp(suffix, ".log") || !strcmp(suffix, ".output");
        bool recording = backmux_recording_suffix(suffix);
        bool gap = !strcmp(suffix, ".log.gap") || !strcmp(suffix, ".runs.gap") || !strcmp(suffix, ".th6.gap") || !strcmp(suffix, ".pinot.gap");
        if (!log && !recording && !gap) continue;
        struct stat st;
        if (fstatat(dirfd(dir), entry->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0) continue;
        bool chunks = S_ISDIR(st.st_mode) && !strcmp(suffix, ".pinot");
        if (chunks) {
            st.st_blocks = 0;
        } else if (!S_ISREG(st.st_mode)) continue;
        if (recording && backmux_recording_duplicate(dirfd(dir), entry->d_name, &st)) continue;
        char id[ID_STR_LEN];
        memcpy(id, entry->d_name, ID_HEX_LEN);
        id[ID_HEX_LEN] = '\0';
        if (!backmux_valid_id(id)) continue;
        struct backmux_session_item *item = append(items, id);
        if (!item) { rc = -1; break; }
        if (gap) {
            item->coverage = backmux_coverage_read(store, id);
            continue;
        }
        item->log = log;
        item->recording = recording;
        uint64_t bytes = st.st_blocks > 0 && (uint64_t)st.st_blocks <= UINT64_MAX / 512 ? (uint64_t)st.st_blocks * 512 : 0;
        if (chunks) {
            bytes = backmux_pinot_allocated(dirfd(dir), entry->d_name);
            if (bytes == UINT64_MAX) { rc = -1; break; }
        }
        if (log) item->log_bytes = bytes;
        else item->recording_bytes = bytes;
        item->created_ns = (int64_t)st.st_mtime * 1000000000;
    }
    closedir(dir);
    return rc;
}

static int by_id(const void *a, const void *b) {
    const struct backmux_session_item *left = a, *right = b;
    return strcmp(left->id, right->id);
}

static int newest_first(const void *a, const void *b) {
    const struct backmux_session_item *left = a, *right = b;
    if (left->created_ns == right->created_ns) return by_id(a, b);
    return left->created_ns > right->created_ns ? -1 : 1;
}

int backmux_session_list(const struct backmux_store *store, struct backmux_session_item **out, size_t *count) {
    *out = NULL;
    *count = 0;
    char boot[128];
    struct inventory items = {.boot_id = backmux_boot_id_or_null(boot)};
    if (backmux_for_each_record(store->record_dir, saved_record, &items) != 0 || add_media(store, &items) != 0) {
        free(items.items);
        return -1;
    }
    if (items.need_reconcile) backmux_reconcile_prior_boot(store);
    if (!items.count) return 0;
    qsort(items.items, items.count, sizeof(*items.items), by_id);
    size_t final = 0;
    for (size_t i = 0; i < items.count;) {
        struct backmux_session_item item = items.items[i++];
        while (i < items.count && !strcmp(item.id, items.items[i].id)) {
            struct backmux_session_item next = items.items[i++];
            bool log = item.log || next.log, recording = item.recording || next.recording;
            uint64_t log_bytes = item.log_bytes + next.log_bytes, recording_bytes = item.recording_bytes + next.recording_bytes;
            struct backmux_coverage coverage = item.coverage;
            if (next.coverage.log_gap || next.coverage.run_gap || next.coverage.screen_gap)
                coverage = next.coverage;
            if (next.has_record || (!item.has_record && (next.log || next.recording) &&
                (!(item.log || item.recording) || next.created_ns < item.created_ns))) item = next;
            item.coverage = coverage;
            item.log = log;
            item.recording = recording;
            item.log_bytes = log_bytes;
            item.recording_bytes = recording_bytes;
        }
        struct backmux_history history;
        bool usable = backmux_history_read(store, item.id, &history) == 0;
        item.log_protected = !usable || history.log_protected;
        item.recording_protected = !usable || history.recording_protected;
        if (!item.has_record && usable) {
            if (history.name[0]) snprintf(item.name, sizeof(item.name), "%s", history.name);
            if (history.created_ns > 0) item.created_ns = history.created_ns;
        }
        if (!item.has_record && !item.log && !item.recording) continue;
        items.items[final++] = item;
    }
    qsort(items.items, final, sizeof(*items.items), newest_first);
    *out = items.items;
    *count = final;
    return 0;
}
