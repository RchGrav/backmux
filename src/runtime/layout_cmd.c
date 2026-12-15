/* runtime/layout_cmd.c - backmux layout: the saved layouts
 * (~/.config/backmux/layouts/NAME), each one zone's panes by name. list,
 * rm, rename and default work on the files and the config. Save and load ask the
 * terminal (backmux_ask_terminal), which holds the map. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/platform.h"
#include "backmux/store.h"

static const char usage[] =
    "usage: backmux layout list | save <name> | load <name>[@<machine>]\n"
    "       backmux layout default <name> <1-9|off> | rm <name> | rename <name> <new-name>\n";

static int list_layouts(const char *dir, const char *home, FILE *table, bm_layout_emit emit, void *context) {
    DIR *d = opendir(dir);
    if (!d && errno != ENOENT) return errno;
    char defaults[9][ALIAS_MAX_LEN + 1] = {{0}};
    for (int z = 0; d && z < 9; z++)
        if (backmux_autoload_get(home, z + 1, defaults[z], sizeof(defaults[z])) != 0) defaults[z][0] = '\0';
    int rc = 0;
    fprintf(table, "%5s %9s %-20s %-8s %s\n", "PANES", "PROCESSES", "SAVED (UTC)", "AT START", "NAME");
    while (d) {
        errno = 0;
        struct dirent *e = readdir(d);
        if (!e) {
            rc = errno;
            break;
        }
        if (!backmux_valid_alias(e->d_name)) continue;
        char path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0) continue;
        struct stat st;
        int fd = backmux_open_owned_file_no_symlink(path, &st);
        if (fd < 0) continue;
        FILE *f = st.st_size <= MAX_LAYOUT_BYTES ? fdopen(fd, "r") : NULL;
        if (!f) {
            close(fd);
            continue;
        }
        bool seen[9][4] = {{false}}, occupied[9] = {false};
        unsigned windows = 0, panes = 0;
        char *line = NULL, when[32], zone[8] = "-";
        size_t capacity = 0;
        bool first = true, supported = false;
        while (getline(&line, &capacity, f) >= 0) {
            if (first) {
                supported = !strcmp(line, "# Backmux layout 7\n") || !strcmp(line, "# Backmux layout 7");
                first = false;
            }
            char place[4], name[ALIAS_MAX_LEN + 2];
            if (sscanf(line, "pane %3s %65s", place, name) != 2 || strlen(place) != 2 || place[0] < '1' ||
                place[0] > '9' || !strchr("ABCD", place[1]))
                continue;
            int w = place[0] - '1', q = place[1] - 'A';
            if (seen[w][q]) continue;
            seen[w][q] = true;
            if (!occupied[w]) occupied[w] = true, windows++;
            panes++;
        }
        bool readable = feof(f) && !ferror(f);
        free(line);
        fclose(f);
        struct tm saved;
        if (!readable) continue;
        bool dated = gmtime_r(&st.st_mtime, &saved) && strftime(when, sizeof(when), "%Y-%m-%d %H:%M:%S", &saved);
        unsigned z = 0;
        for (unsigned i = 0; i < 9; i++) {
            if (strcmp(defaults[i], e->d_name)) continue;
            z = i + 1;
            snprintf(zone, sizeof(zone), "zone %u", z);
            break;
        }
        if (emit) {
            struct bm_layout_row row = {e->d_name, dated ? when : NULL, windows, panes, z, supported};
            emit(context, &row);
        }
        fprintf(table, "%5u %9u %-20s %-8s %s\n", windows, panes, dated ? when : "Unavailable", zone, e->d_name);
    }
    if (d) closedir(d);
    return ferror(table) ? EIO : rc;
}

/* The record of process ID again, from the copy that layout NAME holds
 * ("record ID JSON", store/layout_records.c), written to the store with
 * its run marked lost: how that run ended is not known. 0 with the record
 * in r and its file in path; 1 when another process has its name. */
static int restore_record(const struct backmux_store *store, const char *dir, const char *name, const char *id,
                          struct backmux_run_record *r, char *path, size_t n) {
    char file[BACKMUX_PATH_MAX], *text = NULL, *save = NULL, want[ID_STR_LEN + 9];
    int rc = -1;
    snprintf(want, sizeof(want), "record %s ", id);
    if (!backmux_valid_alias(name) || backmux_checked_snprintf(file, sizeof(file), "%s/%s", dir, name) != 0 ||
        backmux_read_owned_file_capped(file, MAX_LAYOUT_BYTES, &text, NULL) != 0)
        return -1;
    for (char *line = strtok_r(text, "\n", &save); line && rc != 0; line = strtok_r(NULL, "\n", &save)) {
        if (strncmp(line, want, strlen(want)) || backmux_parse_record_json(line + strlen(want), r) != 0) continue;
        if (strcmp(r->id, id) != 0 || !backmux_valid_record(r)) {
            backmux_free_run_record(r);
            continue;
        }
        rc = 0;
    }
    free(text);
    if (rc != 0) return -1;
    if (r->has_name && backmux_run_name_exists(store, r->name, r->id)) {
        fprintf(stderr, "backmux: error: the name %s is taken by another process\n", r->name);
        backmux_free_run_record(r);
        return 1;
    }
    r->has_state = true;
    snprintf(r->state, sizeof(r->state), "lost");
    int lock = backmux_store_lock(store->record_dir);
    rc = backmux_write_record_atomic(store->record_dir, r, r->recipe.argc, r->recipe.argv, path, n);
    backmux_store_unlock(lock);
    if (rc != 0) backmux_free_run_record(r);
    return rc;
}

/* backmux layout _start ID [LAYOUT] (from a terminal loading a layout): an
 * unsaved process of the layout starts again under its ID. A shell starts
 * again as its shell, with nothing typed into it. With no record of it
 * (purge removed it), the record comes back first from LAYOUT's copy. */
static int start_again(const struct backmux_invocation *inv, const struct backmux_store *store, const char *home,
                       const char *dir, const char *id, const char *layout) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    bool restored = false;
    if (!backmux_valid_id(id)) return backmux_report_not_found(id);
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) {
        int rc = layout ? restore_record(store, dir, layout, id, &r, path, sizeof(path)) : -1;
        if (rc != 0) {
            if (rc < 0) fprintf(stderr, "backmux: error: no record of %s, and layout %s holds none\n", id,
                                layout ? layout : "-");
            return rc < 0 ? BACKMUX_EXIT_NO_TARGET : 1;
        }
        restored = true;
    }
    int rc = r.recipe.mode_tty && backmux_argv_is_hosting_shell(r.recipe.argc, r.recipe.argv)
                 ? backmux_start_retained_shell(inv, store, &r)
                 : backmux_start_retained_home(inv, store, &r, home, false, NULL);
    if (rc != 0 && restored) (void)unlink(path); /* as it was: no record */
    backmux_free_run_record(&r);
    return rc;
}

bool bm_layout_file(const char *path, bool require_readable) {
    struct stat st;
    if (!require_readable) {
        if (lstat(path, &st)) return false;
        if (!S_ISDIR(st.st_mode)) return true;
        errno = EISDIR;
        return false;
    }
    int fd = backmux_open_owned_file_no_symlink(path, &st);
    if (fd < 0) return false;
    close(fd);
    if (st.st_size <= MAX_LAYOUT_BYTES) return true;
    errno = EFBIG;
    return false;
}

static int edit_layout(const struct backmux_invocation *inv, const char *home, const char *name,
                       const char *replacement, int zone) {
    char message[512];
    int rc = bm_layout_edit(home, name, replacement, zone, message, sizeof(message));
    if (rc == 1) fprintf(stderr, "backmux: error: %s\n", message);
    else if (rc == 2) fprintf(stderr, "%s\n", message);
    else backmux_sig_note(inv, "%s\n", message);
    return rc == 1 ? 1 : 0;
}

static int layout_summary(const char *dir, const char *name, char **out) {
    if (!backmux_valid_alias(name)) return EINVAL;
    char path[BACKMUX_PATH_MAX], *body = NULL;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, name) != 0) return ENAMETOOLONG;
    if (backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &body, NULL) != 0) return errno;
    char *lines = body, *header = strsep(&lines, "\n");
    if (strcmp(header, "# Backmux layout 7")) {
        free(body);
        return EBADMSG;
    }
    /* Removing the header leaves room for a final newline. Embedded
     * process records can contain launch environment values. */
    char *line, *write_at = body;
    while ((line = strsep(&lines, "\n")) != NULL) {
        if (strncmp(line, "pane ", 5) && strncmp(line, "from ", 5) &&
            strncmp(line, "view ", 5) && strncmp(line, "wide ", 5) && strncmp(line, "split ", 6)) continue;
        size_t n = strlen(line);
        memmove(write_at, line, n);
        write_at += n;
        *write_at++ = '\n';
    }
    *write_at = '\0';
    *out = body;
    return 0;
}

int bm_layout_paths(const char *explicit_home, char *home, char *dir) {
    if (explicit_home) return backmux_layouts_dir(explicit_home, dir, BACKMUX_PATH_MAX);
    struct backmux_invocation inv;
    return backmux_detect_invocation(&inv, false) || backmux_resolve_home(&inv, home, BACKMUX_PATH_MAX) ||
           backmux_layouts_dir(home, dir, BACKMUX_PATH_MAX) ? EIO : 0;
}

int bm_layout_read(const char *name, char **out) {
    char home[BACKMUX_PATH_MAX], dir[BACKMUX_PATH_MAX];
    if (!out || bm_layout_paths(NULL, home, dir)) return EIO;
    return layout_summary(dir, name, out);
}

int bm_layout_list(bm_layout_emit emit, void *context, char **table) {
    char home[BACKMUX_PATH_MAX], dir[BACKMUX_PATH_MAX];
    if (!table || !emit || bm_layout_paths(NULL, home, dir)) return EIO;
    size_t length = 0;
    FILE *mem = open_memstream(table, &length);
    if (!mem) return errno;
    int rc = list_layouts(dir, home, mem, emit, context);
    if (fclose(mem)) rc = EIO;
    if (rc) {
        free(*table);
        *table = NULL;
    }
    return rc;
}

int backmux_cmd_layout_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc, char **argv) {
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_inv_home(inv, home_buf, sizeof(home_buf));
    char dir[BACKMUX_PATH_MAX];
    if (argc < 1 || !home || backmux_layouts_dir(home, dir, sizeof(dir)) != 0) {
        fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    const char *verb = argv[0], *name = argc > 1 ? argv[1] : NULL;
    if (argc == 2 && !strcmp(verb, "_show")) {
        char *body = NULL;
        int rc = layout_summary(dir, name, &body);
        if (rc) {
            fprintf(stderr, "backmux: cannot read layout %s: %s\n", name, strerror(rc));
            return rc == ENOENT ? 5 : 1;
        }
        fputs(body, stdout);
        free(body);
        return ferror(stdout) ? 1 : 0;
    }
    if ((argc == 2 || argc == 3) && !strcmp(verb, "_start"))
        return start_again(inv, user_store, home, dir, name, argc == 3 ? argv[2] : NULL);
    if (argc == 3 && !strcmp(verb, "rename")) return edit_layout(inv, home, name, argv[2], -1);
    if (argc == 3 && !strcmp(verb, "default")) {
        const char *value = argv[2];
        if (!strcmp(value, "off")) return edit_layout(inv, home, name, NULL, 0);
        if (value[0] >= '1' && value[0] <= '9' && !value[1])
            return edit_layout(inv, home, name, NULL, value[0] - '0');
        fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    if (!strcmp(verb, "list") && !name) {
        int rc = list_layouts(dir, home, stdout, NULL, NULL);
        if (rc) fprintf(stderr, "backmux: cannot list saved layouts: %s\n", strerror(rc));
        return rc ? 1 : 0;
    }
    /* a linked machine's layout (docs/linked-workspaces.md, section 8, rule 11) */
    bool linked = name && argc == 2 && !strcmp(verb, "load") && backmux_valid_at_machine(name);
    if (!name || !(backmux_valid_alias(name) || linked) || argc > 2) {
        fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    if (!strcmp(verb, "rm")) return edit_layout(inv, home, name, NULL, -1);
    if (strcmp(verb, "save") && strcmp(verb, "load")) {
        fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    char body[160], answer[4120];
    snprintf(body, sizeof(body), "layout %s %s\n", verb, name);
    /* a load may start ended processes again: give it time */
    if (backmux_ask_terminal(user_store, body, 15000, "layout", answer, sizeof(answer)) != 0) return 1;
    if (!strncmp(answer, "ok", 2)) {
        if (!inv->quiet && answer[2] == ' ') puts(answer + 3);
        return 0;
    }
    fprintf(stderr, "backmux: %s\n", !strncmp(answer, "error ", 6) ? answer + 6 : answer);
    return 1;
}
