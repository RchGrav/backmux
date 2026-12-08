#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* runtime/remote_rename.c - backmux remote rename OLD NEW for a machine
 * added here (backmux remote add, backmux connect). A machine that links
 * this one is renamed by linked_rename.c.
 *
 * The machine's command, color and link move to the new name, and the
 * records of the processes started there name it, so start, recall and
 * restart reach it. A process running there keeps running: its relay read
 * the command when it started. The copies of its recordings move.
 * <store>/links/OLD.renamed names the new name, so a target or pane that
 * still says OLD reaches it (backmux_link_renamed). A link to it ends and
 * connects again under the new name. */

struct retarget {
    const char *dir, *old, *name;
};

/* A record of a process started on OLD names NEW. The caller holds the
 * store lock, so no broker rewrites the record meanwhile. */
static int retarget(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)id;
    const struct retarget *t = ctx;
    if (!r || !r->recipe.has_host || strcmp(r->recipe.host, t->old)) return 0;
    char *j = NULL, **argv = NULL, out[BACKMUX_PATH_MAX];
    int argc = 0;
    if (backmux_read_owned_file_no_symlink(path, &j) == 0 && backmux_json_get_argv_alloc(j, &argv, &argc) == 0) {
        snprintf(r->recipe.host, sizeof(r->recipe.host), "%s", t->name);
        if (backmux_write_record_atomic(t->dir, r, argc, argv, out, sizeof(out)) != 0)
            fprintf(stderr, "backmux: %s still names %s: its record cannot be written: %s\n", r->has_name ? r->name : r->id,
                    t->old, strerror(errno));
    }
    backmux_free_argv_alloc(argv, argc);
    free(j);
    return 0;
}

static bool link_file(const struct backmux_store *store, const char *name, const char *suffix) {
    char path[BACKMUX_PATH_MAX];
    return linked_path(store, name, suffix, path, sizeof(path)) == 0 && backmux_path_exists(path);
}

static void drop(const struct backmux_store *store, const char *name, const char *suffix) {
    char path[BACKMUX_PATH_MAX];
    if (linked_path(store, name, suffix, path, sizeof(path)) == 0) (void)unlink(path);
}

void remote_claim_name(const struct backmux_store *store, const char *name) {
    if (store) drop(store, name, ".renamed");
}

int remote_rename(const struct backmux_store *store, const char *home, const char *old, const char *name) {
    struct backmux_remote m, other;
    if (!backmux_valid_alias(name)) {
        fprintf(stderr, "backmux: error: %s is not a valid name: use letters, digits, '-' and '_'\n", name);
        return BACKMUX_EXIT_USAGE;
    }
    if (backmux_remote_find(home, old, &m) != 0) {
        fprintf(stderr, "backmux: error: no remote machine is named %s\n", old);
        return 6;
    }
    if (!strcmp(old, name)) return 0;
    if (backmux_remote_find(home, name, &other) == 0 || link_file(store, name, ".from") || link_file(store, name, ".sock")) {
        fprintf(stderr, "backmux: error: the name %s is taken by another machine\n", name);
        return 1;
    }
    char **words = NULL;
    int nw = 0;
    if (backmux_split_words(m.command, &words, &nw) != 0 || !nw) {
        fprintf(stderr, "backmux: error: the command for %s cannot be read: check it with backmux remote ls\n", old);
        return 1;
    }
    if (m.linked) remote_link_stop(store, old);
    /* the old name goes first, so the new one fits in a full list */
    int saved = backmux_remote_put(home, old, 0, NULL) == 0 ? backmux_remote_put(home, name, nw, words) : -1;
    if (saved != 0) {
        int err = errno;
        (void)backmux_remote_put(home, old, nw, words);
        backmux_free_argv_alloc(words, nw);
        if (m.linked) (void)backmux_remote_link_put(home, old, true), remote_link_start(old);
        fprintf(stderr, "backmux: error: cannot save the settings: %s\n", strerror(err));
        return 1;
    }
    backmux_free_argv_alloc(words, nw);
    (void)backmux_remote_color_put(home, name, m.color); /* the color it had, set or from its place */
    if (m.linked) (void)backmux_remote_link_put(home, name, true);
    remote_forget(home, old), remote_forget(home, name); /* what the machine is, asked again under the new name */

    char from[BACKMUX_PATH_MAX], to[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(from, sizeof(from), "%s/links/cache/%s", store->base, old) == 0 &&
        backmux_checked_snprintf(to, sizeof(to), "%s/links/cache/%s", store->base, name) == 0 && backmux_path_exists(from) &&
        rename(from, to) != 0)
        linked_files_forget(store, old);
    drop(store, old, ".list");
    drop(store, old, ".status");
    remote_claim_name(store, name); /* NEW was a machine's old name */
    if (backmux_checked_snprintf(path, sizeof(path), "%s/links", store->base) == 0 && backmux_mkdir_p_mode(path, 0700) == 0 &&
        linked_path(store, old, ".renamed", path, sizeof(path)) == 0)
        remote_write_whole(path, name, strlen(name));

    struct retarget t = {store->record_dir, old, name};
    int lock = backmux_store_lock(store->record_dir);
    (void)backmux_for_each_record(store->record_dir, retarget, &t);
    backmux_store_unlock(lock);

    if (m.linked) remote_link_start(name);
    printf("Renamed %s to %s.\n", old, name);
    return 0;
}
