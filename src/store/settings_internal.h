#pragma once
#include "backmux/store.h"

/* The visitor borrows a single file snapshot through both passes. */
int backmux_settings_scan(const char *home, const char *prefix, backmux_setting_fn fn,
                          backmux_setting_fn details, void *ctx);
int backmux_settings_visit(const char *text, const char *prefix, backmux_setting_fn fn, void *ctx);

/* The check borrows the previous text under the writer lock. It may reject
 * the change with -1 and errno. It must not start another settings write. */
typedef int (*settings_check)(const char *text, const char *key);
int backmux_settings_put_checked(const char *home, const char *key, const char *value, settings_check check);
