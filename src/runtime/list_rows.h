#ifndef BACKMUX_LIST_ROWS_H
#define BACKMUX_LIST_ROWS_H
#include "backmux/app.h"
#include "backmux/runtime.h"

struct list_row {
    char id[ID_STR_LEN];
    char name[ALIAS_MAX_LEN + 1];
    char full_id[ID_STR_LEN];
    char type[12];
    char shell[64];
    char current[BACKMUX_PATH_MAX];
    char **argv;
    int argc;
    pid_t pid;
    bool saved;
    char owner[64];   /* set only for views that print the USER column */
    char state[16];
    char created[64];
    char status[96];
    char ports[BACKMUX_PATH_MAX];
    char cmd[BACKMUX_PATH_MAX];
    int64_t start_unix_ns;
    bool running;
    bool redacted;    /* a projected global row: COMMAND and owner are hidden */
};

struct list_rows {
    struct list_row *items;
    size_t count;
    bm_process_filter filter;
    void *context;
};

struct backmux_ps_options {
    bool all, quiet, full;
    const char *name, *format;
    const char **filters;
    size_t filter_count;
};

int backmux_collect_list(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, const char *name_filter,
                         enum backmux_list_scope scope, bool live_only, bool json, struct list_rows *rows);
void backmux_free_list_rows(struct list_rows *rows);
int backmux_ps_parse(int argc, char **argv, struct backmux_ps_options *opts);
int backmux_ps_output(const struct list_rows *rows, const struct backmux_ps_options *opts);
#endif
