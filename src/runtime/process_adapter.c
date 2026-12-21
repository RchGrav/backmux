#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/app.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"
#include "process_adapter.h"

void bm_process_close(struct bm_process_snapshot *s) {
    if (!s) return;
    backmux_free_run_record(&s->record);
    backmux_port_list_free(&s->ports);
    free(s->details);
    free(s);
}

int bm_process_ports(struct bm_process_snapshot *s, const char *const **items, size_t *count, bool *partial) {
    if (!s || !items || !count || !partial) return EINVAL;
    backmux_port_list_free(&s->ports);
    *partial = false;
    char boot[128];
    enum run_state state = backmux_eval_state(&s->record, backmux_boot_id_or_null(boot));
    if (state == STATE_UNKNOWN) return EIO;
    if (state == STATE_RUNNING) {
#if !defined(__linux__) && !defined(__APPLE__)
        return ENOTSUP;
#else
        if (s->record.recipe.has_host) return ENOTSUP;
#if defined(__linux__)
        uint64_t here = backmux_current_pid_ns();
        if (s->record.pid_ns && here && s->record.pid_ns != here) return ENOTSUP;
#endif
        if (s->record.pgid <= 1 || s->record.sid <= 0) return ENOTSUP;
        if (backmux_observe_run_ports(&s->record, &s->ports, partial)) return EIO;
        if (*partial && !s->ports.count) return EACCES;
        if (s->ports.incomplete_tables && !s->ports.count) return EIO;
        *partial |= s->ports.incomplete_tables;
#endif
    }
    *items = (const char *const *)s->ports.items;
    *count = s->ports.count;
    return 0;
}

int bm_process_system_directory(char *out, size_t cap) {
    struct backmux_store store;
    if (geteuid() != 0) return EPERM;
    if (!out || !cap || backmux_init_system_store(&store)) return EINVAL;
    if (access(store.record_dir, F_OK)) return errno;
    return backmux_checked_snprintf(out, cap, "%s", store.base) == 0 ? 0 : ENAMETOOLONG;
}

static int process_store(const char *directory, struct backmux_store *store) {
    if (directory && geteuid() == 0 && !backmux_init_system_store(store) && !strcmp(directory, store->base))
        return 0;
    return backmux_init_user_store_dir(directory, store);
}

int bm_process_store_id(const char *directory, char *out, size_t cap) {
    struct backmux_store store;
    if (!out || cap <= LINKED_TOKEN_LEN || process_store(directory, &store) != 0) return EINVAL;
    return linked_self_id(&store, out) == 0 ? 0 : EIO;
}

void bm_process_settle(const char *directory, const char *id, const char *execution) {
    struct backmux_store store;
    if (!id || !backmux_valid_id(id) || !execution || !*execution || process_store(directory, &store)) return;
    backmux_auto_remove_settle(&store, id, execution, 0);
}

int bm_process_removed(const char *directory, const char *id, const char *execution, int *code, int *term_signal) {
    struct backmux_store store;
    if (!execution || !*execution || !code || !term_signal || process_store(directory, &store))
        return EINVAL;
    return backmux_removed_execution(&store, id, execution, code, term_signal) ? 0 : ENOENT;
}

static int read_process(struct bm_process_snapshot *s, const struct backmux_store *store,
                        const char *token, int view, struct bm_process_fields *fields) {
    struct backmux_invocation inv = {.euid_root = store->kind == STORE_SYSTEM_MANAGED};
    struct backmux_resolved_target *matches = NULL;
    int count;
    int rc = backmux_resolve_quiet(&inv, store, inv.euid_root ? store : NULL, "inspect", token, &matches, &count);
    if (rc || count != 1) {
        free(matches);
        return rc == 6 ? EEXIST : rc == 3 ? EIO : ENOENT;
    }
    char id[ID_STR_LEN], path[BACKMUX_PATH_MAX];
    memcpy(id, matches->id, sizeof(id));
    free(matches);
    if (view != BM_OBSERVE) (void)backmux_refresh_terminal(store->record_dir, id);
    struct backmux_run_record *r = &s->record;
    if (backmux_load_record_by_id(store->record_dir, id, r, path, sizeof(path)) != 0)
        return errno == ENOENT ? ENOENT : EIO;
    if (strcmp(r->id, id)) return EINVAL;
    char boot[128];
    enum run_state state = view ? backmux_info_state(store, r) :
                                     backmux_eval_state(r, backmux_boot_id_or_null(boot));
    if (view) {
        size_t n;
        FILE *mem = open_memstream(&s->details, &n);
        if (!mem) return errno;
        rc = backmux_write_process_json(mem, r, state, view != BM_INFO, view == BM_INSPECT_MASKED, store);
        if (fclose(mem) || rc) return EIO;
    }
    if (linked_self_id(store, s->store_id) != 0) {
        return EIO;
    }
    *fields = (struct bm_process_fields){
        .store = s->store_id, .id = r->id, .name = r->has_name ? r->name : "",
        .execution = r->execution_id, .recent = r->execution_results,
        .state = backmux_state_str(state), .type = backmux_record_execution_type(r), .details = s->details,
        .start_ns = r->start_unix_ns, .pid = r->pid, .broker_pid = r->has_broker ? r->broker_pid : 0,
        .watch_pid = backmux_record_watch_pid(r), .exit_code = r->has_exit_code ? r->exit_code : -1,
        .term_signal = r->has_term_signal ? r->term_signal : 0, .records_exit = backmux_call_records_exit(r),
        .auto_remove = r->auto_remove, .console = r->has_console, .acp = backmux_record_is_acp_broker(r),
        .multi = r->recipe.allow_multi,
    };
    return 0;
}

int bm_process_open(const char *directory, const char *token, int view, struct bm_process_snapshot **out,
                    struct bm_process_fields *fields) {
    struct backmux_store store;
    if (view < BM_OBSERVE || view > BM_INSPECT_MASKED) return EINVAL;
    if (!token || !fields || !out || process_store(directory, &store) != 0) return EINVAL;
    *out = NULL;
    struct bm_process_snapshot *s = calloc(1, sizeof(*s));
    if (!s) return ENOMEM;
    s->store = store;
    int rc = read_process(s, &s->store, token, view, fields);
    if (rc) bm_process_close(s);
    else *out = s;
    return rc;
}

struct bm_process_watch {
    struct backmux_record_watch watch;
    char directory[BACKMUX_PATH_MAX];
};

void bm_process_watch_close(struct bm_process_watch *w) {
    if (!w) return;
    backmux_record_watch_close(&w->watch);
    free(w);
}

int bm_process_watch_open(const char *directory, int pid, int wake, struct bm_process_watch **out) {
    struct backmux_store store;
    if (!out || wake < 0 || process_store(directory, &store)) return EINVAL;
    *out = NULL;
    struct bm_process_watch *w = calloc(1, sizeof(*w));
    if (!w) return ENOMEM;
    if (backmux_checked_snprintf(w->directory, sizeof(w->directory), "%s", store.record_dir) != 0) {
        free(w);
        return ENAMETOOLONG;
    }
    backmux_record_watch_init(&w->watch, w->directory);
    (void)backmux_record_watch_arm(&w->watch, pid);
    if (backmux_event_watch_add_fd(&w->watch.w, wake) < 0) {
        bm_process_watch_close(w);
        return EIO;
    }
    *out = w;
    return 0;
}

int bm_process_watch_wait(struct bm_process_watch *w, int timeout_ms) {
    if (!w) return EINVAL;
    unsigned result = backmux_record_watch_wait(&w->watch, timeout_ms);
    return result & BACKMUX_EVENT_ERROR ? EIO : 0;
}
