#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "list_rows.h"

enum { ID, USER, TYPE, SHELL, COMMAND, PID, PORTS, SAVED, STATE, NAME, COLS };

struct display {
    const char *cells[COLS];
    char command[46], pid[24], state[96];
};

static void cells(const struct list_row *r, struct display *d) {
    d->cells[ID] = r->id;
    d->cells[USER] = r->owner[0] ? r->owner : "-";
    d->cells[TYPE] = r->type[0] ? r->type : "Unknown";
    d->cells[SHELL] = r->redacted ? "hidden" : r->shell[0] ? r->shell : "-";
    size_t len = strlen(r->current);
    if (len > 40) snprintf(d->command, sizeof(d->command), "%.40s...", r->current);
    else memcpy(d->command, r->current, len + 1);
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

static void json_row(const struct list_row *r) {
    fputs("{\"id\":", stdout);
    string_or_null(r->full_id);
    fputs(",\"name\":", stdout);
    string_or_null(r->name);
    fputs(",\"type\":", stdout);
    string_or_null(r->type);
    fputs(",\"user\":", stdout);
    string_or_null(r->redacted ? NULL : r->owner);
    fputs(",\"shell\":", stdout);
    string_or_null(r->shell);
    fputs(",\"command\":", stdout);
    string_or_null(r->current);
    fputs(",\"argv\":", stdout);
    if (r->redacted) fputs("null", stdout);
    else backmux_write_json_argv(stdout, r->argc, r->argv);
    fputs(",\"pid\":", stdout);
    if (r->pid > 1) printf("%ld", (long)r->pid);
    else fputs("null", stdout);
    fputs(",\"state\":", stdout);
    string_or_null(r->state);
    printf(",\"saved\":%s}", r->redacted ? "null" : r->saved ? "true" : "false");
}

static void print_cells(const char *const row[COLS], const size_t widths[COLS]) {
    for (int i = 0; i < COLS - 1; i++) printf("%-*s  ", (int)widths[i], row[i]);
    puts(row[NAME]);
}

int backmux_list_output(const struct list_rows *rows, bool json) {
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
        cells(&rows->items[i], &d);
        for (int c = 0; c < COLS; c++)
            if (strlen(d.cells[c]) > widths[c]) widths[c] = strlen(d.cells[c]);
    }
    print_cells(heading, widths);
    for (size_t i = 0; i < rows->count; i++) {
        struct display d;
        cells(&rows->items[i], &d);
        print_cells(d.cells, widths);
    }
    return ferror(stdout) ? 3 : 0;
}
