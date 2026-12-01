#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/names/adjectives.h"
#include "backmux/names/nouns.h"

struct name_exists_walk {
    const char *name;
    const char *ignore_id;
};

static int name_exists_cb(const char *id, const char *path, struct backmux_run_record *r, void *vctx) {
    (void)path;
    const struct name_exists_walk *w = vctx;
    if (w->ignore_id && strcmp(id, w->ignore_id) == 0) return 0;
    return r && r->has_name && strcmp(r->name, w->name) == 0;
}

/* Pending launches reserve names in .<id>.reserve under the store lock.
 * Reservations modified less than 600 seconds ago block name reuse. */
static bool name_reserved_in_store(const struct backmux_store *store, const char *name, const char *ignore_id) {
    DIR *d = opendir(store->record_dir);
    if (!d) return false;
    bool taken = false;
    struct dirent *de;
    size_t suffix = strlen(".reserve");
    while (!taken && (de = readdir(d))) {
        size_t len = strlen(de->d_name);
        if (de->d_name[0] != '.' || len != 1 + ID_HEX_LEN + suffix || strcmp(de->d_name + 1 + ID_HEX_LEN, ".reserve"))
            continue;
        if (ignore_id && !strncmp(de->d_name + 1, ignore_id, ID_HEX_LEN)) continue;
        char path[BACKMUX_PATH_MAX], held[ALIAS_MAX_LEN + 2];
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", store->record_dir, de->d_name) != 0) continue;
        int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) continue;
        struct stat st;
        ssize_t n = (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && time(NULL) - st.st_mtime < 600)
                        ? read(fd, held, sizeof(held) - 1) : -1;
        close(fd);
        if (n <= 0) continue;
        held[n] = '\0';
        taken = !strcmp(held, name);
    }
    closedir(d);
    return taken;
}

int backmux_run_name_exists(const struct backmux_store *store, const char *name, const char *ignore_id) {
    if (!store || !backmux_valid_alias(name)) return 0;
    struct name_exists_walk w = { name, ignore_id };
    int rc = backmux_for_each_record(store->record_dir, name_exists_cb, &w);
    if (rc == 0 && name_reserved_in_store(store, name, ignore_id)) rc = 1;
    if (rc == 0 && backmux_inbox_live(store, name)) rc = 1;
    return rc;
}

/* Claims NAME for the process mid-launch: written into its .<id>.reserve, which
 * the record write removes. */
static void reserve_run_name(const struct backmux_store *store, const char *id, const char *name) {
    char path[BACKMUX_PATH_MAX];
    if (!id || backmux_checked_snprintf(path, sizeof(path), "%s/.%s.reserve", store->record_dir, id) != 0) return;
    int fd = open(path, O_WRONLY | O_TRUNC | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return;
    (void)backmux_write_all(fd, name, strlen(name));
    close(fd);
}

int backmux_pick_run_name_locked(const struct backmux_store *store, const char *id, const char *requested,
                              char out[ALIAS_MAX_LEN + 1]) {
    if (requested && *requested) {
        if (!backmux_valid_alias(requested)) {
            fprintf(stderr, "backmux: error: invalid process name '%s'\n", requested);
            return 5;
        }
        if (backmux_run_name_exists(store, requested, id)) {
            fprintf(stderr, "backmux: error: process name '%s' already exists\n", requested);
            return BACKMUX_EXIT_NAME_TAKEN;
        }
        snprintf(out, ALIAS_MAX_LEN + 1, "%s", requested);
        return 0;
    }

    size_t adj_n = adjectives_count;
    size_t noun_n = nouns_count;
    size_t total = adj_n * noun_n;
    /* The word lists are 256 each, so the id's first byte picks the adjective
     * and its second byte the noun: an uncontested name spells the id's first
     * four hex digits. A taken name steps to the next adjective. */
    _Static_assert(sizeof(adjectives) / sizeof(adjectives[0]) == 256, "adjectives must hold 256 words");
    _Static_assert(sizeof(nouns) / sizeof(nouns[0]) == 256, "nouns must hold 256 words");
    unsigned long long seed = 0;
    for (size_t i = 0; id && id[i] && i < 4; i++) {
        unsigned nibble = (unsigned)(id[i] <= '9' ? id[i] - '0' : id[i] - 'a' + 10);
        seed |= (unsigned long long)nibble << (i < 2 ? (1 - i) * 4 : 8 + (3 - i) * 4);
    }
    for (size_t tries = 0; tries < total; tries++) {
        unsigned long long candidate = seed + tries;
        size_t adj_idx = (size_t)(candidate % adj_n);
        size_t noun_idx = (size_t)((candidate / adj_n) % noun_n);
        if (backmux_checked_snprintf(out,
                                  ALIAS_MAX_LEN + 1,
                                  "%s_%s",
                                  adjectives[adj_idx],
                                  nouns[noun_idx]) != 0) {
            return 3;
        }
        if (!backmux_run_name_exists(store, out, id)) return 0;
    }
    char display[ID_DISPLAY_HEX_LEN + 1];
    backmux_run_id_display(id, display);
    return backmux_checked_snprintf(out, ALIAS_MAX_LEN + 1, "run_%s", display) == 0 ? 0 : 3;
}

/* The check and the claim happen under the store lock, so two launches at
 * once cannot both take one name. */
int backmux_generate_run_name_for_id(const struct backmux_store *store, const char *id, const char *requested, char out[ALIAS_MAX_LEN + 1]) {
    int lock_fd = store ? backmux_store_lock(store->record_dir) : -1;
    int rc = backmux_pick_run_name_locked(store, id, requested, out);
    if (rc == 0 && store) reserve_run_name(store, id, out);
    backmux_store_unlock(lock_fd);
    return rc;
}
