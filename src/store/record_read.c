#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/store.h"
#include "backmux/core.h"
#include "store_internal.h"

/* The strict record reader: one table-driven pass over the schema in
 * record.c (required fields hard-fail, every id-like integer narrows with
 * ERANGE), then the few reader-owned defaults, shims, and nested objects. */

int backmux_record_checked_i64_to_pid(int64_t v, pid_t *out) {
    pid_t narrowed = (pid_t)v;
    if ((int64_t)narrowed != v) {
        errno = ERANGE;
        return -1;
    }
    *out = narrowed;
    return 0;
}

static int read_fields(const char *j, struct backmux_run_record *r) {
    for (size_t i = 0; i < backmux_record_field_count; i++) {
        const struct backmux_record_field *fs = &backmux_record_fields[i];
        if (fs->flags & RF_WRONLY) continue;
        char *p = (char *)r + fs->off;
        bool ok = false;
        int64_t v = 0;
        switch (fs->type) {
        case RF_STR:
            ok = backmux_json_get_str(j, fs->key, p, fs->size) == 0 &&
                 !((fs->flags & RF_ALIAS) && !backmux_valid_alias(p)) &&
                 !((fs->flags & RF_ABS) && p[0] != '/') &&
                 !((fs->flags & RF_NONEMPTY) && !p[0]);
            break;
        case RF_BOOL: {
            const char *present = NULL;
            if (backmux_json_find_key(j, fs->key, &present) == 0) {
                if (backmux_json_get_bool(j, fs->key, (bool *)p) != 0) return -1;
                ok = true;
            }
            break;
        }
        case RF_U64:
            ok = backmux_json_get_u64(j, fs->key, (uint64_t *)p) == 0;
            break;
        default:
            if (backmux_json_get_i64(j, fs->key, &v) != 0) break;
            if (fs->type == RF_I64) {
                *(int64_t *)p = v;
            } else if (fs->type == RF_INT) {
                *(int *)p = (int)v;
            } else if (fs->type == RF_PID) {
                if (backmux_record_checked_i64_to_pid(v, (pid_t *)p) != 0) return -1;
            } else if (fs->type == RF_UID) {
                if (v < 0 || (uintmax_t)(uid_t)v != (uintmax_t)v) { errno = ERANGE; return -1; }
                *(uid_t *)p = (uid_t)v;
            } else { /* RF_GID */
                if (v < 0 || (uintmax_t)(gid_t)v != (uintmax_t)v) { errno = ERANGE; return -1; }
                *(gid_t *)p = (gid_t)v;
            }
            ok = true;
            break;
        }
        if (!ok) {
            if (fs->flags & RF_REQ) return -1;
            continue;
        }
        if (fs->has_off != RF_ALWAYS) *(bool *)((char *)r + fs->has_off) = true;
    }
    return 0;
}

static void read_launch_details(const char *j, struct backmux_run_record *r) {
    const char *obj = NULL;
    if (backmux_json_find_key(j, "mode", &obj) == 0 && obj && *obj == '{') {
        bool b = false;
        if (backmux_json_get_bool(obj, "interactive", &b) == 0) r->recipe.mode_interactive = b;
        if (backmux_json_get_bool(obj, "tty", &b) == 0) r->recipe.mode_tty = b;
        if (backmux_json_get_bool(obj, "detach", &b) == 0) r->recipe.mode_detach = b;
        if (backmux_json_get_bool(obj, "wait", &b) == 0) r->recipe.mode_wait = b;
        if (backmux_json_get_bool(obj, "allow_multi", &b) == 0) r->recipe.allow_multi = b;
        if (backmux_json_get_bool(obj, "chat", &b) == 0) r->recipe.mode_chat = b;
        if (backmux_json_get_bool(obj, "shell", &b) == 0) r->recipe.mode_shell = b;
    }
    if (backmux_json_find_key(j, "terminal", &obj) == 0 && obj && *obj == '{') {
        struct backmux_term_state *t = &r->term;
        r->has_term = backmux_json_get_str(obj, "cwd", t->cwd, sizeof(t->cwd)) == 0;
        (void)backmux_json_get_str(obj, "exe", t->exe, sizeof(t->exe));
        uint64_t size = 0;
        if (backmux_json_get_u64(obj, "rows", &size) == 0 && size <= BACKMUX_TERM_MAX_DIM) t->rows = (unsigned)size;
        if (backmux_json_get_u64(obj, "cols", &size) == 0 && size <= BACKMUX_TERM_MAX_DIM) t->cols = (unsigned)size;
        (void)backmux_json_get_i64(obj, "observed_unix_ns", &t->observed_unix_ns);
        (void)backmux_json_get_bool(obj, "hosting_shell", &t->hosting_shell);
        (void)backmux_json_get_bool(obj, "foreground_unread", &t->foreground_unread);
        int64_t children = 0;
        t->children = -1;
        if (backmux_json_get_i64(obj, "children", &children) == 0) t->children = (int)children;
        if (backmux_json_get_argv_alloc(obj, &t->argv, &t->argc) != 0) {
            t->argv = NULL;
            t->argc = 0;
        }
        (void)backmux_json_get_str(obj, "foreground", t->foreground, sizeof(t->foreground));
        const char *w = NULL;
        if (backmux_json_find_key(obj, "workload", &w) == 0 && w && *w == '{') {
            int64_t pid = 0;
            if (backmux_json_get_i64(w, "pid", &pid) == 0) t->workload_pid = (pid_t)pid;
            (void)backmux_json_get_str(w, "cwd", t->workload_cwd, sizeof(t->workload_cwd));
            if (backmux_json_get_argv_alloc(w, &t->workload_argv, &t->workload_argc) != 0) {
                t->workload_argv = NULL;
                t->workload_argc = 0;
            }
        }
    }
    if (backmux_json_get_argv_alloc(j, &r->recipe.argv, &r->recipe.argc) != 0) {
        r->recipe.argv = NULL;
        r->recipe.argc = 0;
    }
    if (backmux_json_get_env_alloc(j, &r->recipe.env, &r->recipe.envc) != 0) {
        r->recipe.env = NULL;
        r->recipe.envc = 0;
    }
    if (backmux_json_get_secrets_alloc(j, &r->recipe.secrets, &r->recipe.secretc) != 0) {
        r->recipe.secrets = NULL;
        r->recipe.secretc = 0;
    }
    if (backmux_json_get_str_array_alloc(j, "sandbox_mounts", &r->recipe.sandbox_mounts, &r->recipe.sandbox_mountc) != 0) {
        r->recipe.sandbox_mounts = NULL;
        r->recipe.sandbox_mountc = 0;
    }
    if (backmux_json_get_str_array_alloc(j, "sandbox_tmpfs", &r->recipe.sandbox_tmpfs, &r->recipe.sandbox_tmpfsc) != 0) {
        r->recipe.sandbox_tmpfs = NULL;
        r->recipe.sandbox_tmpfsc = 0;
    }
    if (backmux_json_get_str_array_alloc(j, "sandbox_ports", &r->recipe.sandbox_ports, &r->recipe.sandbox_portc) != 0) {
        r->recipe.sandbox_ports = NULL;
        r->recipe.sandbox_portc = 0;
    }
}

int backmux_load_record(const char *path, struct backmux_run_record *r) {
    char *j = NULL;
    memset(r, 0, sizeof(*r));
    if (backmux_read_owned_file_no_symlink(path, &j) != 0) return -1;
    int rc = backmux_parse_record_json(j, r);
    free(j);
    return rc;
}

int backmux_parse_record_json(const char *j, struct backmux_run_record *r) {
    memset(r, 0, sizeof(*r));
    if (read_fields(j, r) != 0) return -1;
    /* Reader-side defaults and shims for the table's RF_WRONLY fields. */
    if (!r->run_id[0]) snprintf(r->run_id, sizeof(r->run_id), "%s", r->id);
    if (r->created_unix_ns == 0) r->created_unix_ns = r->start_unix_ns;
    if (!r->has_created_at && r->has_started_at) {
        snprintf(r->created_at, sizeof(r->created_at), "%s", r->started_at);
        r->has_created_at = true;
    }
    const char *obj = NULL;
    if (backmux_json_find_key(j, "initial_launch", &obj) == 0 && obj && *obj == '{') {
        struct backmux_initial_launch *initial = &r->initial;
        (void)backmux_json_get_argv_alloc(obj, &initial->argv, &initial->argc);
        (void)backmux_json_get_env_alloc(obj, &initial->env, &initial->envc);
        (void)backmux_json_get_str(obj, "executable", initial->executable, sizeof(initial->executable));
        (void)backmux_json_get_str(obj, "cwd", initial->cwd, sizeof(initial->cwd));
        (void)backmux_json_get_str(obj, "restart", initial->restart_policy, sizeof(initial->restart_policy));
        (void)backmux_json_get_bool(obj, "interactive", &initial->interactive);
        (void)backmux_json_get_bool(obj, "tty", &initial->tty);
        (void)backmux_json_get_bool(obj, "detach", &initial->detached);
        (void)backmux_json_get_bool(obj, "auto_remove", &initial->auto_remove);
    }
    read_launch_details(j, r);
    if (backmux_json_find_key(j, "observed", &obj) == 0 && obj && *obj == '{') {
        r->has_observed |= backmux_json_get_str(obj, "exe", r->observed_exe, sizeof(r->observed_exe)) == 0;
        r->has_observed |= backmux_json_get_str(obj, "cwd", r->observed_cwd, sizeof(r->observed_cwd)) == 0;
        r->has_observed |= backmux_json_get_argv_alloc(obj, &r->observed_argv, &r->observed_argc) == 0;
    }
    /* The display command line: argv rendered, else "?". */
    if (backmux_json_get_argv_display(j, r->cmdline, sizeof(r->cmdline)) != 0) {
        if (r->recipe.argc <= 0 || !r->recipe.argv ||
            backmux_format_argv_human(r->cmdline, sizeof(r->cmdline), r->recipe.argc, r->recipe.argv) != 0)
            snprintf(r->cmdline, sizeof(r->cmdline), "?");
    }
    return 0;
}

int backmux_load_record_by_id(const char *dir, const char *id, struct backmux_run_record *r, char *path, size_t n) {
    char resolved[ID_STR_LEN];
    if (backmux_resolve_record_id(dir, id, resolved, sizeof(resolved)) != 0) return -1;
    if (backmux_checked_snprintf(path, n, "%s/%s.json", dir, resolved) != 0) return -1;
    if (backmux_load_record(path, r) != 0) return -1;
    if (!backmux_valid_record(r) || strcmp(r->id, resolved) != 0) {
        backmux_free_run_record(r);
        return -1;
    }
    return 0;
}
