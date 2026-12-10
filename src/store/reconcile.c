#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "store_internal.h"

/* Prior-boot reconciliation for local unstamped records.
 *
 * A machine restart kills every local process without giving its broker or
 * waiter a chance to stamp an exit or unlink its console socket. On the next
 * boot, stamp those local unstamped records as "lost" (with no exit code) and
 * unlink their dead console sockets so lists, inspect, and the Record Manager
 * do not carry stale "running" records or dead socket files across boots.
 *
 * Remote records (recipe.has_host) are never touched here: their boot_id or
 * lifecycle belongs to another machine and the remote shim. */

static bool store_writable_by_owner(const struct backmux_store *store) {
    if (!store || !store->record_dir[0]) return false;
    struct stat sd;
    return stat(store->record_dir, &sd) == 0 && sd.st_uid == geteuid();
}

bool backmux_record_needs_prior_boot_reconcile(const struct backmux_run_record *r, const char *current_boot) {
    if (!r || !current_boot || !current_boot[0]) return false;
    if (r->recipe.has_host || r->recipe.host[0] != '\0') return false;
    if (r->has_exit_code || r->has_term_signal) return false;
    if (r->has_launch_error && r->launch_error[0] != '\0') return false;
    if (r->has_state && (!strcmp(r->state, "lost") || !strcmp(r->state, "failed") ||
                         !strcmp(r->state, "created") || !strcmp(r->state, "exited")))
        return false;
    return r->has_boot && r->boot_id[0] != '\0' && strcmp(r->boot_id, current_boot) != 0;
}

static void unlink_if_non_symlink_in_dir(int dirfd, const char *name) {
    if (!name || !name[0] || strchr(name, '/') || !strcmp(name, ".") || !strcmp(name, "..")) return;
    struct stat st;
    if (fstatat(dirfd, name, &st, AT_SYMLINK_NOFOLLOW) != 0) return;
    if (S_ISLNK(st.st_mode) || S_ISDIR(st.st_mode)) return;
    (void)unlinkat(dirfd, name, 0);
}

static void unlink_dead_console_sock(const struct backmux_store *store, const char *id,
                                     const struct backmux_run_record *r) {
    if (!store->console_dir[0]) return;
    int cfd = open(store->console_dir, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (cfd < 0) return;
    char default_name[ID_STR_LEN + 8] = "";
    if (backmux_checked_snprintf(default_name, sizeof(default_name), "%s.sock", id) == 0)
        unlink_if_non_symlink_in_dir(cfd, default_name);
    if (r->has_console && r->console_sock[0]) {
        size_t dlen = strlen(store->console_dir);
        while (dlen > 0 && store->console_dir[dlen - 1] == '/') dlen--;
        if (dlen > 0 && strncmp(r->console_sock, store->console_dir, dlen) == 0 && r->console_sock[dlen] == '/') {
            const char *base = r->console_sock + dlen + 1;
            if (strcmp(base, default_name) != 0) unlink_if_non_symlink_in_dir(cfd, base);
        }
    }
    close(cfd);
}

static void update_public_index_if_present(const struct backmux_store *store, const struct backmux_run_record *r) {
    if (store->kind != STORE_SYSTEM_MANAGED || !store->public_dir[0]) return;
    char pub_path[BACKMUX_PATH_MAX];
    struct stat st;
    if (backmux_checked_snprintf(pub_path, sizeof(pub_path), "%s/%s.json", store->public_dir, r->id) != 0) return;
    if (lstat(pub_path, &st) != 0 || !S_ISREG(st.st_mode)) return;
    (void)backmux_write_public_index_atomic(store, r, NULL);
}

int backmux_reconcile_prior_boot_record(const struct backmux_store *store, const char *id, const char *current_boot) {
    if (!store_writable_by_owner(store) || !id || !backmux_valid_id(id) || !current_boot || !current_boot[0])
        return 0;
    int lock_fd = backmux_store_lock(store->record_dir);
    if (lock_fd < 0) return 0;
    int changed = 0;
    struct backmux_run_record cur;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &cur, path, sizeof(path)) == 0) {
        if (backmux_record_needs_prior_boot_reconcile(&cur, current_boot) &&
            !backmux_existing_run_claimed(store, id)) {
            snprintf(cur.state, sizeof(cur.state), "lost");
            cur.has_state = true;
            cur.has_exit_code = false;
            cur.exit_code = 0;
            cur.has_term_signal = false;
            cur.term_signal = 0;
            int argc = cur.recipe.argc;
            char **argv = cur.recipe.argv;
            if (argc <= 0 || !argv) {
                argc = cur.observed_argc;
                argv = cur.observed_argv;
            }
            char rewritten[BACKMUX_PATH_MAX] = {0};
            if (backmux_write_record_atomic(store->record_dir, &cur, argc, argv, rewritten, sizeof(rewritten)) == 0) {
                update_public_index_if_present(store, &cur);
                unlink_dead_console_sock(store, id, &cur);
                changed = 1;
            }
        }
        backmux_free_run_record(&cur);
    }
    backmux_store_unlock(lock_fd);
    return changed;
}

struct reconcile_walk {
    const char *boot_id;
    char (*ids)[ID_STR_LEN];
    size_t count, cap;
};

static int collect_prior_boot_cb(const char *id, const char *path, struct backmux_run_record *r, void *vctx) {
    (void)path;
    struct reconcile_walk *w = vctx;
    if (!backmux_record_needs_prior_boot_reconcile(r, w->boot_id)) return 0;
    if (w->count == w->cap) {
        size_t cap = w->cap ? w->cap * 2 : 8;
        if (cap < w->cap || cap > SIZE_MAX / sizeof(*w->ids)) return 0;
        void *next = realloc(w->ids, cap * sizeof(*w->ids));
        if (!next) return 0;
        w->ids = next;
        w->cap = cap;
    }
    snprintf(w->ids[w->count++], ID_STR_LEN, "%s", id);
    return 0;
}

void backmux_reconcile_prior_boot(const struct backmux_store *store) {
    if (!store_writable_by_owner(store)) return;
    char boot[128];
    const char *current_boot = backmux_boot_id_or_null(boot);
    if (!current_boot) return;
    struct reconcile_walk w = { .boot_id = current_boot };
    (void)backmux_for_each_record(store->record_dir, collect_prior_boot_cb, &w);
    for (size_t i = 0; i < w.count; i++)
        (void)backmux_reconcile_prior_boot_record(store, w.ids[i], current_boot);
    free(w.ids);
}
