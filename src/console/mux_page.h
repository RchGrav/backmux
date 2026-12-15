/* console/mux_page.h - the Record Manager's editor pages (docs/editor-pages.md):
 * one page edits one record - a process record, a remote machine, or a
 * layout - in place of the grid. Each field is checked as it is typed,
 * reading only this machine, and a page with a field that fails its check
 * is not saved. The layout editor shares the CLI handler. A refusal
 * appears under the affected field.
 *
 * mux_manager_form.c draws a page and takes its keys; each kind of record
 * gives its fields, checks and save (mux_form_process.c, mux_form_remote.c,
 * mux_form_layout.c). */
#ifndef BACKMUX_MUX_PAGE_H
#define BACKMUX_MUX_PAGE_H

#include "mux_manager.h"
#include "backmux/app.h"

enum page_field_kind {
    PAGE_TEXT,   /* typed: a text field (mux_field.h) */
    PAGE_CHOICE, /* Space steps through its values */
    PAGE_FIXED,  /* shown, never changed here; the cursor passes it */
};

struct page_def {
    const char *what; /* the title's record type: "process record" */
    int (*count)(const struct mux_manager *g);
    const char *(*label)(const struct mux_manager *g, int field);
    enum page_field_kind (*kind)(const struct mux_manager *g, int field);
    /* empty: what an empty field means ("Active pane"), else NULL */
    const char *(*empty)(int field);
    void (*next)(struct mux *m, int field, char *value); /* a choice's next value */
    /* false, with why, when the field's value would be refused */
    bool (*check)(struct mux *m, int field, char *why, size_t n);
    /* a line about the field, or NULL */
    const char *(*hint)(struct mux *m, int field, char *buf, size_t n);
    /* applies the changed fields; false with form_why set on
     * the field refused, or status */
    bool (*save)(struct mux *m);
};

extern const struct page_def mux_page_process, mux_page_remote, mux_page_layout;

/* Opens the page filled in: form_value and form_count set by the caller;
 * the cursor on the first field that can be changed. */
void mux_page_opened(struct mux *m, enum manager_page page);
/* Puts why a check fails in why; false, for a check to return. */
bool mux_page_refuse(char *why, size_t n, const char *fmt, ...) __attribute__((format(printf, 3, 4)));
/* Whether value passes the name rule of processes, layouts, and machines
 * (backmux_valid_alias); else false, with why. */
bool mux_page_name_ok(const char *value, char *why, size_t n);
/* Runs backmux ARGS for field: false, with its refusal under the field. */
bool mux_page_run(struct mux *m, int field, char *const args[]);
bool mux_page_failure(struct mux *m, int field);
bool mux_machine_edit(struct mux *m, enum bm_machine_action action, const char *name, int argc, char **argv);
/* The remote machine page (Remotes: e on a machine, n for a new one) and
 * the layout page (Layouts: e to edit, a to set or clear the default). */
void mux_form_remote_open(struct mux *m, bool new_machine);
void mux_form_layout_open(struct mux *m, bool change_default);

#endif
