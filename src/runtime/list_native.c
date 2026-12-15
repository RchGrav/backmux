#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/app.h"
#include "backmux/store.h"
#include "list_rows.h"

enum { ID, USER, TYPE, SHELL, COMMAND, PID, PORTS, SAVED, STATE, NAME, COLS };

struct display {
    const char *cells[COLS];
    char command[46], pid[24], state[96];
};

static void cells(const struct list_row *r, struct display *d, size_t limit) {
    d->cells[ID] = r->id;
    d->cells[USER] = r->owner[0] ? r->owner : "-";
    d->cells[TYPE] = r->type[0] ? r->type : "Unknown";
    d->cells[SHELL] = r->redacted ? "hidden" : r->shell[0] ? r->shell : "-";
    size_t len = strlen(r->current);
    if (len > limit) {
        size_t cut = limit - 3;
        while (cut && ((unsigned char)r->current[cut] & 0xc0) == 0x80) cut--;
        memcpy(d->command, r->current, cut);
        memcpy(d->command + cut, "...", 4);
    } else memcpy(d->command, r->current, len + 1);
    d->cells[COMMAND] = r->redacted ? "hidden" : d->command[0] ? d->command : "-";
    if (r->pid > 1) snprintf(d->pid, sizeof(d->pid), "%ld", (long)r->pid);
    else strcpy(d->pid, "-");
    d->cells[PID] = d->pid;
    d->cells[PORTS] = r->ports[0] ? r->ports : "-";
    d->cells[SAVED] = r->redacted ? "hidden" : r->saved ? "Yes" : "No";
    const char *state = !strcmp(r->state, "running") ? "Running" :
                        !strcmp(r->state, "lost") ? "Lost" :
                        !strcmp(r->state, "created") ? "Created" :
                        !strcmp(r->state, "failed") ? "Failed" : "Unknown";
    if (!strcmp(r->state, "exited")) {
        const char *end = r->status[7] == '(' ? strchr(r->status + 7, ')') : NULL;
        if (end) snprintf(d->state, sizeof(d->state), "%.*s", (int)(end - r->status + 1), r->status);
        else strcpy(d->state, "Exited (?)");
        state = d->state;
    }
    d->cells[STATE] = state;
    d->cells[NAME] = r->name[0] ? r->name : "-";
}

static void string_or_null(const char *p) {
    if (p && *p) {
        putchar('"');
        backmux_json_escape(stdout, p);
        putchar('"');
    } else fputs("null", stdout);
}

static struct bm_process_row project(const struct list_row *row) {
    return (struct bm_process_row){
        .id = row->full_id, .name = row->name, .type = row->type,
        .user = row->redacted ? NULL : row->owner,
        .shell = row->shell, .command = row->current, .state = row->state,
        .argv = row->redacted ? NULL : (const char *const *)row->argv,
        .argc = row->redacted ? 0 : row->argc, .pid = row->pid,
        .saved = !row->redacted && row->saved, .redacted = row->redacted,
    };
}

static void json_row(const struct list_row *row) {
    struct bm_process_row fields = project(row);
    const struct bm_process_row *r = &fields;
    fputs("{\"id\":", stdout);
    string_or_null(r->id);
    fputs(",\"name\":", stdout);
    string_or_null(r->name);
    fputs(",\"type\":", stdout);
    string_or_null(r->type);
    fputs(",\"user\":", stdout);
    string_or_null(r->user);
    fputs(",\"shell\":", stdout);
    string_or_null(r->shell);
    fputs(",\"command\":", stdout);
    string_or_null(r->command);
    fputs(",\"argv\":", stdout);
    if (r->redacted) fputs("null", stdout);
    else backmux_write_json_argv(stdout, r->argc, row->argv);
    fputs(",\"pid\":", stdout);
    if (r->pid > 1) printf("%ld", (long)r->pid);
    else fputs("null", stdout);
    fputs(",\"state\":", stdout);
    string_or_null(r->state);
    printf(",\"saved\":%s}", r->redacted ? "null" : r->saved ? "true" : "false");
}

static void print_cells(const char *const row[COLS], const size_t widths[COLS], int gap) {
    for (int i = 0; i < COLS - 1; i++) printf("%-*s", (int)widths[i] + gap, row[i]);
    puts(row[NAME]);
}

static int backmux_list_output(const struct list_rows *rows, bool json) {
    if (json) {
        fputs("[", stdout);
        for (size_t i = 0; i < rows->count; i++) {
            if (i) putchar(',');
            json_row(&rows->items[i]);
        }
        puts("]");
        return ferror(stdout) ? 3 : 0;
    }
    static const char *const heading[COLS] = {"BACKMUX ID", "USER", "TYPE", "SHELL", "COMMAND", "PID", "PORTS", "SAVED", "STATE", "NAME"};
    size_t widths[COLS];
    for (int i = 0; i < COLS; i++) widths[i] = strlen(heading[i]);
    for (size_t i = 0; i < rows->count; i++) {
        struct display d;
        cells(&rows->items[i], &d, 43);
        for (int c = 0; c < COLS; c++)
            if (strlen(d.cells[c]) > widths[c]) widths[c] = strlen(d.cells[c]);
    }
    int gap = 2;
    struct winsize ws;
    if (ioctl(STDOUT_FILENO, TIOCGWINSZ, &ws) == 0 && ws.ws_col) {
        size_t fixed = 0;
        for (int i = 0; i < COLS; i++) if (i != COMMAND) fixed += widths[i];
        size_t minimum = strlen(heading[COMMAND]);
        if (fixed + minimum + 2 * (COLS - 1) > ws.ws_col) gap = 1;
        fixed += gap * (COLS - 1);
        if (fixed + widths[COMMAND] > ws.ws_col)
            widths[COMMAND] = fixed + minimum <= ws.ws_col ? ws.ws_col - fixed : minimum;
    }
    print_cells(heading, widths, gap);
    for (size_t i = 0; i < rows->count; i++) {
        struct display d;
        cells(&rows->items[i], &d, widths[COMMAND]);
        print_cells(d.cells, widths, gap);
    }
    return ferror(stdout) ? 3 : 0;
}

int backmux_cmd_list(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                     const struct backmux_store *system_store, const char *name_filter,
                     enum backmux_list_scope scope, bool live_only, bool json) {
    struct list_rows rows = {0};
    int rc = backmux_collect_list(inv, user_store, system_store, name_filter, scope, live_only, json, &rows);
    if (!rc) rc = backmux_list_output(&rows, json);
    backmux_free_list_rows(&rows);
    return rc;
}

int bm_process_list(const char *directory, int scope, bool all, const char *name,
                    bm_process_filter filter, bm_process_emit emit, void *context) {
    if (!emit || scope < BACKMUX_LIST_SCOPE_DEFAULT || scope > BACKMUX_LIST_SCOPE_BOTH ||
        (name && !backmux_valid_alias(name))) return EINVAL;
    struct backmux_store user, system_store;
    if (backmux_init_user_store_dir(directory, &user) || backmux_init_system_store(&system_store)) return EIO;
    struct backmux_invocation inv = {.euid_root = geteuid() == 0};
    struct list_rows rows = {.filter = filter, .context = context};
    int rc = backmux_collect_list(&inv, &user, &system_store, name, scope, !all && !name, true, &rows);
    if (!rc) {
        for (size_t i = 0; i < rows.count; i++) {
            struct bm_process_row fields = project(&rows.items[i]);
            emit(context, &fields);
        }
    }
    backmux_free_list_rows(&rows);
    return rc ? EIO : 0;
}
