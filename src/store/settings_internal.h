#pragma once
#include "backmux/store.h"

/* The visitor borrows a single file snapshot through both passes. */
int backmux_settings_scan(const char *home, const char *prefix, backmux_setting_fn fn,
                          backmux_setting_fn details, void *ctx);
int backmux_settings_visit(const char *text, const char *prefix, backmux_setting_fn fn, void *ctx);

/* The check borrows the previous text under the writer lock. It may reject
 * the change with -1 and errno. It must not start another settings write. */
struct settings_edit {
    int (*check)(const char *text, const void *context);
    const void *context;
    /* Replacement keys keep each edited entry in its original position. */
    const char *const *replacement;
};
int backmux_settings_edit(const char *home, const char *const *keys, const char *const *values,
                          size_t count, const struct settings_edit *edit);
