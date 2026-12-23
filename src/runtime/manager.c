#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/platform.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"

static int usage(void) {
    fputs("usage: backmux manager [list | show <target> | <operation> <target> ...]\n"
          "See backmux help manager.\n", stderr);
    return BACKMUX_EXIT_USAGE;
}

static int find_session(const struct backmux_store *store, const struct backmux_session_item *items,
                        size_t count, const char *token, struct backmux_session_item *out, bool report) {
    char id[ID_STR_LEN], label[ALIAS_MAX_LEN + 1];
    const char *name = backmux_place_to_id(store, token, id, sizeof(id), label, sizeof(label)) == 0 ? id : token;
    size_t matches = 0;
    bool prefix = backmux_valid_id_prefix(name);
    for (size_t i = 0; i < count; i++) {
        const struct backmux_session_item *item = &items[i];
        if (!strcmp(item->id, name)) { *out = *item; return 0; }
        if (!strcmp(item->name, name) || (prefix && !strncmp(item->id, name, strlen(name)))) {
            *out = *item;
            matches++;
        }
    }
    if (matches == 1) return 0;
    if (!report) return matches ? 6 : 5;
    if (!matches) return backmux_report_not_found(name);
    fprintf(stderr, "backmux: more than one session matches %s. Use a full ID.\n", name);
    return 6;
}

static const char *flag(bool set) { return set ? "true" : "false"; }

static void show_session(const struct backmux_session_item *item, bool json) {
    if (json) {
        printf("{\"id\":\"%s\",\"name\":\"", item->id);
        backmux_json_escape(stdout, item->name);
        const struct backmux_coverage *c = &item->coverage;
        printf("\",\"log_incomplete\":%s,\"runs_incomplete\":%s,\"screens_incomplete\":%s,"
               "\"log_good_bytes\":%" PRIu64 ",\"runs_good_ns\":%" PRIu64 ",\"screens_good_ns\":%" PRIu64,
               flag(c->log_gap), flag(c->run_gap), flag(c->screen_gap), c->log_end, c->run_ns, c->screen_ns);
        printf(",\"created_ns\":%" PRId64 ",\"has_record\":%s,\"saved\":%s,\"protected\":%s,"
               "\"log\":%s,\"log_protected\":%s,\"recording\":%s,\"recording_protected\":%s,"
               "\"log_bytes\":%" PRIu64 ",\"recording_bytes\":%" PRIu64 "}",
               item->created_ns, flag(item->has_record), flag(item->saved), flag(item->protected),
               flag(item->log), flag(item->log_protected), flag(item->recording), flag(item->recording_protected),
               item->log_bytes, item->recording_bytes);
        return;
    }
    char display[ID_DISPLAY_HEX_LEN + 1];
    printf("%-12s %-24s %-6s %-13s %-13s %s\n", backmux_run_id_display(item->id, display), item->name,
           item->saved ? "Yes" : "", !item->has_record ? "No record" : item->protected ? "Keep" : "Purge allowed",
           !item->log ? "" : item->log_protected ? "Keep" : "Purge allowed",
           !item->recording ? "" : item->recording_protected ? "Keep" : "Purge allowed");
    backmux_coverage_print(stdout, &item->coverage);
}

/* Manager lookup includes standalone logs and recordings. A host can
 * narrow the native store scope but a token cannot expand it. */
static int manager_store(const char *directory, bool system_allowed, struct backmux_invocation *inv,
                         struct backmux_store *store) {
    if (!directory || backmux_detect_invocation(inv, false) ||
        backmux_init_personal_store(inv, store) || strcmp(directory, store->base)) return 3;
    if (system_allowed && inv->euid_root && !inv->have_sudo_user && backmux_init_system_store(store)) return 3;
    return 0;
}

static void emit_row(const struct backmux_session_item *s, bm_inventory_emit emit, void *context) {
    const struct bm_inventory_row row = {
        .id = s->id, .name = s->name, .created_ns = s->created_ns,
        .log_bytes = s->log_bytes, .recording_bytes = s->recording_bytes,
        .log_good_bytes = s->coverage.log_end, .runs_good_ns = s->coverage.run_ns,
        .screens_good_ns = s->coverage.screen_ns, .has_record = s->has_record,
        .saved = s->saved, .keep_running = s->protected, .log = s->log, .log_protected = s->log_protected,
        .recording = s->recording, .recording_protected = s->recording_protected,
        .log_incomplete = s->coverage.log_gap, .runs_incomplete = s->coverage.run_gap,
        .screens_incomplete = s->coverage.screen_gap,
    };
    emit(context, &row);
}

int bm_record_inventory(const char *directory, bool system_allowed, const char *target,
                        bm_inventory_emit emit, void *context) {
    struct backmux_invocation inv;
    struct backmux_store store;
    int rc = manager_store(directory, system_allowed, &inv, &store);
    if (rc || !emit) return 3;
    struct backmux_session_item *items, selected;
    size_t count;
    if (backmux_session_list(&store, &items, &count)) return 4;
    if (target) {
        rc = find_session(&store, items, count, target, &selected, false);
        if (!rc) emit_row(&selected, emit, context);
    } else {
        for (size_t i = 0; i < count; i++) emit_row(&items[i], emit, context);
    }
    free(items);
    return rc;
}

int bm_select_recipe(const char *directory, bool system_allowed, const char *target, const char *source,
                     struct bm_record_selection *out) {
    struct backmux_invocation inv;
    struct backmux_store store;
    if (!out || !target || manager_store(directory, system_allowed, &inv, &store)) return 3;
    *out = (struct bm_record_selection){.system = store.kind == STORE_SYSTEM_MANAGED};
    if (bm_process_store_id(store.base, out->store, sizeof(out->store))) return 4;
    /* Native pane callers already selected full IDs. The worker loads the
     * current recipe. Avoid a media scan on each pane of a layout. */
    if (backmux_valid_id(target) && !backmux_resolve_record_id(store.record_dir, target, out->recipe, sizeof(out->recipe)) &&
        (!source || (backmux_valid_id(source) && !backmux_resolve_record_id(store.record_dir, source, out->source, sizeof(out->source))))) {
        return 0;
    }
    struct backmux_session_item *items, row;
    size_t count;
    if (backmux_session_list(&store, &items, &count)) return 4;
    int rc = find_session(&store, items, count, target, &row, false);
    if (!rc && !row.has_record) rc = 7;
    if (!rc) memcpy(out->recipe, row.id, sizeof(out->recipe));
    if (!rc && source) {
        rc = find_session(&store, items, count, source, &row, false);
        if (!rc && !row.has_record) rc = 7;
        if (!rc) memcpy(out->source, row.id, sizeof(out->source));
    }
    free(items);
    return rc;
}

static int update_history(const struct backmux_store *store, const char *id, int item, bool keep,
                          struct bm_retention *out) {
    bool recording = item == BM_RECORDING;
    if (recording ? !backmux_recording_exists(store, id) :
        !backmux_media_exists(store, id, ".log") && !backmux_media_exists(store, id, ".output")) {
        errno = ENOENT;
        return 7;
    }
    struct backmux_history h;
    if (backmux_history_read(store, id, &h)) return 4;
    bool *flag = recording ? &h.recording_protected : &h.log_protected;
    out->previous = *flag;
    *flag = keep;
    return backmux_history_write(store, id, &h) ? 1 : 0;
}

static int update_record(const struct backmux_invocation *inv, const struct backmux_store *store,
                         const char *id, int item, bool keep, struct bm_retention *out) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path))) return errno == ENOENT ? 7 : 4;
    if (item == BM_RECIPE) {
        out->previous = r.saved;
        r.saved = false;
    } else {
        out->previous = backmux_process_keep_running(&r);
        r.has_protected = true;
        r.protected = keep;
    }
    int rc = 0;
    if (!r.recipe.argv || !r.recipe.argc) {
        errno = EINVAL;
        rc = 4;
    } else if (backmux_write_record_atomic(store->record_dir, &r, r.recipe.argc, r.recipe.argv, NULL, 0)) {
        rc = 1;
    } else {
        if (out->system_store) out->index_write_failed = backmux_write_public_index_atomic(store, &r, NULL) != 0;
        if (item == BM_RECIPE) {
            char buf[BACKMUX_PATH_MAX];
            const char *home = backmux_inv_home(inv, buf, sizeof(buf));
            out->layout_write_failures = backmux_layouts_put_record(home, store->record_dir, id);
        }
    }
    backmux_free_run_record(&r);
    return rc;
}

static int retain(const struct backmux_invocation *inv, const struct backmux_store *store, const char *id,
                  int item, bool keep, struct bm_retention *out) {
    int lock = backmux_store_lock(store->record_dir);
    if (lock < 0) return 4;
    out->system_store = store->kind == STORE_SYSTEM_MANAGED;
    int rc = item == BM_RECORDING || item == BM_LOG ? update_history(store, id, item, keep, out)
                                                    : update_record(inv, store, id, item, keep, out);
    int error = errno;
    backmux_store_unlock(lock);
    errno = error;
    return rc;
}

static int change_protection(const struct backmux_invocation *inv, const struct backmux_store *store,
                             const char *id, int item, bool keep, const char *part) {
    struct bm_retention result = {0};
    if (retain(inv, store, id, item, keep, &result)) {
        fprintf(stderr, "backmux: could not update %s protection: %s\n", part, strerror(errno));
        return 1;
    }
    if (result.index_write_failed) backmux_sig_note(inv, "backmux: could not update the public process index.\n");
    if (result.layout_write_failures)
        backmux_sig_note(inv, "backmux: record unsaved. Retry unsave before purge to update the layouts.\n");
    return 0;
}

int bm_record_retention(const char *directory, bool system_allowed, const char *target, int item, bool keep,
                        bm_record_admit admit, void *context, struct bm_retention *out) {
    if (!out || !target || item < BM_RECIPE || item > BM_RECORDING || (item == BM_RECIPE && keep)) return 9;
    struct backmux_invocation inv;
    struct backmux_store store;
    int rc = manager_store(directory, system_allowed, &inv, &store);
    if (rc) return rc;
    *out = (struct bm_retention){0};
    /* The grid already holds full IDs. Avoid a complete media inventory
     * for every tagged row. The locked update checks the item itself. */
    if (backmux_valid_id(target)) {
        memcpy(out->process, target, sizeof(out->process));
    } else {
        struct backmux_session_item *items, selected;
        size_t count;
        if (backmux_session_list(&store, &items, &count)) return 4;
        rc = find_session(&store, items, count, target, &selected, false);
        free(items);
        if (rc) return rc;
        memcpy(out->process, selected.id, sizeof(out->process));
    }
    if (bm_process_store_id(store.base, out->store, sizeof(out->store))) return 4;
    if (admit && !admit(context)) return 10;
    rc = retain(&inv, &store, out->process, item, keep, out);
    if (rc == 7 && backmux_valid_id(target)) {
        /* A missing component and an absent inventory row have distinct
         * recovery paths. Only the failed fast path needs this scan. */
        struct backmux_session_item *items, selected;
        size_t count;
        if (backmux_session_list(&store, &items, &count)) return 4;
        int found = find_session(&store, items, count, target, &selected, false);
        free(items);
        if (found) return found;
    }
    return rc;
}

static int change_home(const struct backmux_store *store, const char *id, const char *value) {
    char resolved[BACKMUX_PATH_MAX], record[BACKMUX_PATH_MAX];
    struct stat st;
    if (value && (!realpath(value, resolved) || stat(resolved, &st) != 0 || !S_ISDIR(st.st_mode))) {
        fprintf(stderr, "backmux: home requires an existing directory\n");
        return BACKMUX_EXIT_USAGE;
    }
    int lock = backmux_store_lock(store->record_dir);
    if (lock < 0) return 1;
    struct backmux_run_record r;
    int rc = backmux_load_record_by_id(store->record_dir, id, &r, record, sizeof(record));
    if (rc == 0) {
        int next = 0;
        for (int i = 0; i < r.recipe.envc; i++) {
            char *entry = r.recipe.env[i];
            if (!strncmp(entry, "HOME=", 5)) free(entry);
            else r.recipe.env[next++] = entry;
        }
        r.recipe.envc = next;
        r.dynamic_home = !value;
        if (value) {
            char **env = realloc(r.recipe.env, ((size_t)next + 2) * sizeof(*env));
            if (!env) rc = -1;
            else {
                r.recipe.env = env;
                char *assignment = NULL;
                if (asprintf(&assignment, "HOME=%s", resolved) < 0) rc = -1;
                else r.recipe.env[r.recipe.envc++] = assignment;
                r.recipe.env[r.recipe.envc] = NULL;
            }
        }
        if (!rc) rc = backmux_write_record_atomic(store->record_dir, &r, r.recipe.argc, r.recipe.argv, record, sizeof(record));
        backmux_free_run_record(&r);
    }
    int error = errno;
    backmux_store_unlock(lock);
    if (rc != 0) fprintf(stderr, "backmux: could not update the session home: %s\n", strerror(error));
    return rc == 0 ? 0 : 1;
}

/* relaunch: the process again under its ID, in its own folder (layout
 * restore). launch (the Record Manager): in the caller's folder unless the
 * record pins one, and with multi=on a new process from the launch recipe. */
int backmux_manager_launch(const struct backmux_invocation *inv, const struct backmux_store *store,
                           const char *id, const char *source, bool launch, const struct backmux_publication *publication) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], home[BACKMUX_PATH_MAX] = "";
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return backmux_report_not_found(id);
    if (r.dynamic_home && backmux_valid_id(source)) {
        struct backmux_run_record origin;
        if (backmux_load_record_by_id(store->record_dir, source, &origin, path, sizeof(path)) == 0) {
            snprintf(home, sizeof(home), "%s", origin.effective_home);
            if (!home[0]) {
                for (int i = 0; i < origin.recipe.envc; i++)
                    if (!strncmp(origin.recipe.env[i], "HOME=/", 6))
                        snprintf(home, sizeof(home), "%s", origin.recipe.env[i] + 5);
            }
            backmux_free_run_record(&origin);
        }
    }
    char home_buf[BACKMUX_PATH_MAX];
    const char *use = home[0] ? home : backmux_home_dir(home_buf, sizeof(home_buf));
    int rc = launch && r.recipe.allow_multi ? backmux_launch_copy(inv, store, &r, use, publication)
                                            : backmux_start_retained_home(inv, store, &r, use, launch, publication);
    backmux_free_run_record(&r);
    return rc;
}

int backmux_cmd_manager_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                            const struct backmux_store *system, int argc, char **argv, bool json) {
    bool system_scope = inv->requested_system || (inv->euid_root && !inv->have_sudo_user);
    const struct backmux_store *store = system_scope ? system : user_store;
    if (!argc && !json && isatty(STDIN_FILENO) && isatty(STDOUT_FILENO)) return backmux_open_record_manager(store) == 0 ? 0 : 1;
    struct backmux_session_item *items = NULL, selection;
    size_t count = 0;
    if (backmux_session_list(store, &items, &count) != 0) {
        fprintf(stderr, "backmux: could not read sessions: %s\n", strerror(errno));
        return 1;
    }
    if (!argc || (argc == 1 && !strcmp(argv[0], "list"))) {
        if (json) fputs("[", stdout);
        else printf("%-12s %-24s %-6s %-13s %-13s %s\n", "ID", "NAME", "SAVED", "PROCESS", "LOG", "RECORDING");
        for (size_t i = 0; i < count; i++) {
            if (json && i) fputc(',', stdout);
            show_session(&items[i], json);
        }
        if (json) puts("]");
        free(items);
        return ferror(stdout) ? 1 : 0;
    }
    if (argc > 1 && (!strcmp(argv[0], "runs") || !strcmp(argv[0], "export"))) {
        bool has_remote = strchr(argv[1], '@') != NULL;
        for (int i = 2; !has_remote && i < argc; i++)
            if (!strcmp(argv[i], "--clip") && i + 1 < argc && strchr(argv[i + 1], '@')) has_remote = true;
        if (has_remote) {
            free(items);
            char home_buf[BACKMUX_PATH_MAX];
            const char *home = backmux_inv_home(inv, home_buf, sizeof(home_buf));
            return bm_manager_remote_recording(store->base, home, argv[1], argc, (const char *const *)argv, json);
        }
    }
    int rc = argc > 1 ? find_session(store, items, count, argv[1], &selection, true) : usage();
    struct backmux_session_item source;
    if (!rc && argc == 3 && (!strcmp(argv[0], "relaunch") || !strcmp(argv[0], "launch")))
        rc = find_session(store, items, count, argv[2], &source, true);
    free(items);
    if (rc) return rc;
    char scoped_id[ID_STR_LEN + sizeof("system:")];
    snprintf(scoped_id, sizeof(scoped_id), "%s:%s", system_scope ? "system" : "user", selection.id);
    const char *verb = argv[0];
    if (!strcmp(verb, "runs") || !strcmp(verb, "export") || !strcmp(verb, "play")) {
        char home_buf[BACKMUX_PATH_MAX];
        const char *home = backmux_inv_home(inv, home_buf, sizeof(home_buf));
        return backmux_manager_recording(&selection, store, home, argc, argv, json);
    }
    if (argc == 2 && !strcmp(verb, "show")) {
        show_session(&selection, json);
        if (json) putchar('\n');
        if (!json && selection.has_record) return backmux_cmd_info_action(inv, user_store, system, scoped_id, false);
        return ferror(stdout) ? 1 : 0;
    }
    if (argc == 3 && (!strcmp(verb, "protect") || !strcmp(verb, "unprotect"))) {
        int item = !strcmp(argv[2], "session") ? BM_KEEP_RUNNING : !strcmp(argv[2], "log") ? BM_LOG :
                   !strcmp(argv[2], "recording") ? BM_RECORDING : -1;
        if (item < 0) return usage();
        return change_protection(inv, store, selection.id, item, !strcmp(verb, "protect"), argv[2]);
    }
    if (argc == 2 && !strcmp(verb, "unsave"))
        return change_protection(inv, store, selection.id, BM_RECIPE, false, "session");
    if (argc == 2 && !strcmp(verb, "save")) return backmux_cmd_save_action(inv, user_store, system, scoped_id);
    if ((argc == 2 || argc == 3) && (!strcmp(verb, "relaunch") || !strcmp(verb, "launch")))
        return backmux_manager_launch(inv, store, selection.id, argc == 3 ? source.id : getenv("BACKMUX_ID"),
                                      !strcmp(verb, "launch"), NULL);
    if (argc == 3 && !strcmp(verb, "unset") && !strcmp(argv[2], "home"))
        return change_home(store, selection.id, NULL);
    if (argc == 3 && !strcmp(verb, "set") && !strncmp(argv[2], "home=", 5))
        return change_home(store, selection.id, argv[2] + 5);
    if (argc >= 3 && (!strcmp(verb, "set") || !strcmp(verb, "unset")))
        return backmux_cmd_set_action(inv, user_store, system, argc - 1, argv + 1, !strcmp(verb, "unset"), scoped_id);
    return usage();
}
