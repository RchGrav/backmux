/* Read restoration copies from older layout files. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"

static int member_directory(const struct backmux_store *store, char *dir, size_t size) {
    struct stat st;
    if (lstat(store->base, &st) != 0) return -1;
    if (!S_ISDIR(st.st_mode) || st.st_uid != geteuid() || (st.st_mode & 0022)) {
        errno = EACCES;
        return -1;
    }
    if (backmux_checked_snprintf(dir, size, "%s/layout-members", store->base) != 0) return -1;
    if (lstat(dir, &st) != 0) return -1;
    if (!S_ISDIR(st.st_mode) || st.st_uid != geteuid() || (st.st_mode & 0077)) {
        errno = EACCES;
        return -1;
    }
    return 0;
}

int backmux_load_layout_member(const struct backmux_store *store, const char *id, struct backmux_run_record *r) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    if (member_directory(store, dir, sizeof(dir)) != 0) return -1;
    return backmux_load_record_by_id(dir, id, r, path, sizeof(path));
}
