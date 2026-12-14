#include "backmux/config.h"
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

static int find_session(const struct backmux_session_item *items, size_t count, const char *name,
                        struct backmux_session_item *out) {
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
        printf("\",\"log_incomplete\":%s,\"lines_incomplete\":%s,\"screens_incomplete\":%s,"
               "\"log_good_bytes\":%" PRIu64 ",\"lines_good_ns\":%" PRIu64 ",\"screens_good_ns\":%" PRIu64,
               flag(c->log_gap), flag(c->line_gap), flag(c->screen_gap), c->log_end, c->line_ns, c->screen_ns);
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

static int update_history(const struct backmux_store *store, const char *id, bool recording, bool protect) {
    if (recording ? !backmux_recording_exists(store, id) :
        !backmux_media_exists(store, id, ".log") && !backmux_media_exists(store, id, ".output")) {
        errno = ENOENT;
        return -1;
    }
    struct backmux_history h;
    if (backmux_history_read(store, id, &h) != 0) return -1;
    if (recording) h.recording_protected = protect;
    else h.log_protected = protect;
    return backmux_history_write(store, id, &h);
}

static int update_record(const struct backmux_store *store, const char *id, bool unsave, bool protect) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return -1;
    if (unsave) r.saved = false;
    else { r.has_protected = true; r.protected = protect; }
    int rc = backmux_write_record_atomic(store->record_dir, &r, r.recipe.argc, r.recipe.argv, path, sizeof(path));
    if (rc == 0 && store->kind == STORE_SYSTEM_MANAGED) (void)backmux_write_public_index_atomic(store, &r, NULL);
    backmux_free_run_record(&r);
    return rc;
}

static int change_protection(const struct backmux_store *store, const char *id, const char *part, bool unsave, bool protect) {
    bool recording = part && !strcmp(part, "recording"), log = part && !strcmp(part, "log");
    if (!unsave && !recording && !log && (!part || strcmp(part, "session"))) return usage();
    int lock = backmux_store_lock(store->record_dir);
    if (lock < 0) return 1;
    int rc = recording || log ? update_history(store, id, recording, protect) : update_record(store, id, unsave, protect);
    int error = errno;
    backmux_store_unlock(lock);
    if (rc != 0) fprintf(stderr, "backmux: could not update %s protection: %s\n", part ? part : "session", strerror(error));
    return rc == 0 ? 0 : 1;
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
static int relaunch(const struct backmux_invocation *inv, const struct backmux_store *store, const char *id, const char *source,
                    bool launch) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], home[BACKMUX_PATH_MAX] = "";
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return backmux_report_not_found(id);
    if (backmux_valid_id(source)) {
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
    int rc = launch && r.recipe.allow_multi ? backmux_launch_copy(inv, store, &r, use)
                                            : backmux_start_retained_home(inv, store, &r, use, launch);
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
    char target_id[ID_STR_LEN], source_id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1];
    const char *target = argc > 1 && backmux_place_to_id(store, argv[1], target_id, sizeof(target_id), name, sizeof(name)) == 0
                         ? target_id : argc > 1 ? argv[1] : NULL;
    int rc = target ? find_session(items, count, target, &selection) : usage();
    struct backmux_session_item source;
    if (!rc && argc == 3 && (!strcmp(argv[0], "relaunch") || !strcmp(argv[0], "launch"))) {
        const char *origin = backmux_place_to_id(store, argv[2], source_id, sizeof(source_id), name, sizeof(name)) == 0
                             ? source_id : argv[2];
        rc = find_session(items, count, origin, &source);
    }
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
    if (argc == 3 && (!strcmp(verb, "protect") || !strcmp(verb, "unprotect")))
        return change_protection(store, selection.id, argv[2], false, !strcmp(verb, "protect"));
    if (argc == 2 && !strcmp(verb, "unsave")) {
        /* the layouts that show it keep a copy of its record again (store/layout_records.c) */
        int rc = change_protection(store, selection.id, NULL, true, false);
        char home_buf[BACKMUX_PATH_MAX];
        const char *home = backmux_inv_home(inv, home_buf, sizeof(home_buf));
        if (rc == 0) backmux_layouts_put_record(home, store->record_dir, selection.id);
        return rc;
    }
    if (argc == 2 && !strcmp(verb, "save")) return backmux_cmd_save_action(inv, user_store, system, scoped_id);
    if ((argc == 2 || argc == 3) && (!strcmp(verb, "relaunch") || !strcmp(verb, "launch")))
        return relaunch(inv, store, selection.id, argc == 3 ? source.id : getenv("BACKMUX_ID"), !strcmp(verb, "launch"));
    if (argc == 3 && !strcmp(verb, "unset") && !strcmp(argv[2], "home"))
        return change_home(store, selection.id, NULL);
    if (argc == 3 && !strcmp(verb, "set") && !strncmp(argv[2], "home=", 5))
        return change_home(store, selection.id, argv[2] + 5);
    if (argc >= 3 && (!strcmp(verb, "set") || !strcmp(verb, "unset")))
        return backmux_cmd_set_action(inv, user_store, system, argc - 1, argv + 1, !strcmp(verb, "unset"), scoped_id);
    return usage();
}
