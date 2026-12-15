#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/store.h"
#include "backmux/core.h"

/* THE resolver: the store's one id/prefix resolution, exported so no layer
 * grows its own directory scan again. Exact id wins if its file exists;
 * otherwise the prefix must match exactly one <id>.json. Returns -2 when it
 * matches several (the caller says so, rather than "no process matches"). */
int backmux_resolve_record_id(const char *dir, const char *token, char *resolved, size_t n) {
    if (!dir || !*dir || !token || !*token || !resolved || n == 0) return -1;
    if (backmux_valid_id(token)) {
        char exact[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(exact, sizeof(exact), "%s/%s.json", dir, token) == 0 &&
            access(exact, F_OK) == 0)
            return backmux_checked_snprintf(resolved, n, "%s", token);
    }
    if (!backmux_valid_id_prefix(token)) return -1;
    DIR *d = opendir(dir);
    if (!d) return -1;
    int matches = 0;
    const struct dirent *e;
    while ((e = readdir(d))) {
        char id[ID_STR_LEN];
        if (!backmux_record_json_filename_id(e->d_name, id, sizeof(id))) continue;
        if (strncmp(id, token, strlen(token)) != 0) continue;
        matches++;
        if (backmux_checked_snprintf(resolved, n, "%s", id) != 0) {
            closedir(d);
            return -1;
        }
    }
    closedir(d);
    return matches == 1 ? 0 : (matches > 1 ? -2 : -1);
}

static int walk_records(const char *record_dir, backmux_record_fn fn, void *ctx, bool checked) {
    DIR *d = opendir(record_dir);
    if (!d) return checked ? -1 : 0;
    int rc = 0;
    const struct dirent *e;
    while (rc == 0) {
        errno = 0;
        e = readdir(d);
        if (!e) {
            if (checked && errno) rc = -1;
            break;
        }
        char id[ID_STR_LEN], path[BACKMUX_PATH_MAX];
        if (!backmux_record_json_filename_id(e->d_name, id, sizeof(id))) continue;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", record_dir, e->d_name) != 0) {
            if (checked) rc = -1;
            continue;
        }
        struct backmux_run_record r;
        bool loaded = backmux_load_record(path, &r) == 0;
        bool valid = loaded && backmux_valid_record(&r) && strcmp(r.id, id) == 0;
        rc = fn(id, path, valid ? &r : NULL, ctx);
        if (loaded) backmux_free_run_record(&r);
    }
    closedir(d);
    return rc;
}

int backmux_for_each_record(const char *record_dir, backmux_record_fn fn, void *ctx) {
    return walk_records(record_dir, fn, ctx, false);
}

int backmux_walk_records_checked(const char *record_dir, backmux_record_fn fn, void *ctx) {
    return walk_records(record_dir, fn, ctx, true);
}
