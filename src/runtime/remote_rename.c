#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "remote_internal.h"
#include "machine_registry.h"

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
    struct registry_call *call;
};

/* A record of a process started on OLD names NEW. The caller holds the
 * store lock, so no broker rewrites the record meanwhile. */
static int retarget(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)id;
    const struct retarget *t = ctx;
    if (!r || !r->recipe.has_host || strcmp(r->recipe.host, t->old)) return 0;
    char *j = NULL, **argv = NULL, out[BACKMUX_PATH_MAX];
    int argc = 0;
    bool ok = backmux_read_owned_file_no_symlink(path, &j) == 0 && backmux_json_get_argv_alloc(j, &argv, &argc) == 0;
    if (ok) {
        snprintf(r->recipe.host, sizeof(r->recipe.host), "%s", t->name);
        ok = backmux_write_record_atomic(t->dir, r, argc, argv, out, sizeof(out)) == 0;
    }
    if (ok) t->call->rename.records_updated++;
    else {
        t->call->rename.records_failed++;
        t->call->rename.incomplete = true;
        fprintf(t->call->err, "backmux: cannot update process record %s. It still names %s.\n", r->id, t->old);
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

int remote_rename(struct registry_call *c, const struct backmux_store *store, const char *home,
                  const struct backmux_remote *source, const char *old, const char *name) {
    struct backmux_remote other;
    if (!backmux_valid_alias(name)) {
        c->error = "invalid_name";
        fprintf(c->err, "backmux: error: %s is not a valid machine name. See backmux help remote.\n", name);
        return BACKMUX_EXIT_USAGE;
    }
    if (!source && (!backmux_valid_alias(old) || !link_file(store, old, ".from"))) {
        c->error = "not_found";
        fprintf(c->err, "backmux: error: no remote machine is named %s, and no machine of that name links this one\n", old);
        return 6;
    }
    c->rename.incoming = !source;
    if (!strcmp(old, name)) return 0;
    int have = backmux_remote_find(home, name, &other);
    if (have < 0) {
        c->error = "read_failed";
        fprintf(c->err, "backmux: cannot check the new machine name: %s\n", strerror(errno));
        return 1;
    }
    if (!have || link_file(store, name, ".from") || link_file(store, name, ".sock")) {
        c->error = "name_taken";
        fprintf(c->err, "backmux: error: the name %s is taken by another machine\n", name);
        return 1;
    }
    if (c->admit && !c->admit(c->context)) {
        c->error = "cancelled";
        return 10;
    }
    if (!source) return linked_rename(c, store, home, old, name);
    if (backmux_remote_move(home, source, name)) {
        c->error = errno == EEXIST ? "name_taken" : errno == ESTALE ? "machine_changed" : "write_failed";
        fprintf(c->err, "backmux: cannot rename %s to %s: %s\n", old, name, strerror(errno));
        return 1;
    }
    c->rename.changed = true;
    c->color = backmux_remote_color_name(source->color);
    if (source->linked) remote_link_stop(store, old);
    remote_forget(home, old);
    remote_forget(home, name);

    char from[BACKMUX_PATH_MAX], to[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(from, sizeof(from), "%s/links/cache/%s", store->base, old) == 0 &&
        backmux_checked_snprintf(to, sizeof(to), "%s/links/cache/%s", store->base, name) == 0 && backmux_path_exists(from) &&
        rename(from, to) != 0) {
        c->rename.incomplete = true;
        fprintf(c->err, "backmux: cannot move the recording cache from %s to %s.\n", old, name);
    }
    drop(store, old, ".list");
    drop(store, old, ".status");
    remote_claim_name(store, name);
    if (linked_path(store, old, ".renamed", path, sizeof(path)) || !remote_write_whole(path, name, strlen(name))) {
        c->rename.incomplete = true;
        fprintf(c->err, "backmux: cannot redirect the previous machine name %s.\n", old);
    }

    struct retarget t = {store->record_dir, old, name, c};
    int lock = backmux_store_lock(store->record_dir);
    if (lock < 0 || backmux_walk_records_checked(store->record_dir, retarget, &t)) {
        c->rename.incomplete = true;
        fputs("backmux: cannot check all process records for the previous machine name.\n", c->err);
    }
    backmux_store_unlock(lock);
    if (source->linked) remote_link_start(name);
    fprintf(c->out, "Renamed %s to %s.\n", old, name);
    return 0;
}
