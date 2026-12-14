#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/help_text.h"
#include "backmux/app.h"

/* Help text is compiled from src/cli/help into the table declared in
 * backmux/help_text.h; runtime lookup does not read documentation files. */

static const struct backmux_help_page *find_page(const char *name) {
    for (const struct backmux_help_page *p = backmux_help_pages; name && p->name; p++)
        if (!strcmp(p->name, name)) return p;
    return NULL;
}

bool backmux_help_exists(const char *name) {
    return find_page(name) != NULL;
}

const char *const *backmux_help_lines(const char *name) {
    const struct backmux_help_page *p = find_page(name);
    return p ? p->lines : NULL;
}

int backmux_help_print_view(const char *name, const struct backmux_help_view *view) {
    const char *const *lines = backmux_help_lines(name);
    if (!lines) return -1;
    fflush(stdout); /* The overview can start with a version line from stdio. */
    bm_print_help(lines, view);
    return 0;
}

int backmux_help_print(const char *name) {
    return backmux_help_print_view(name, NULL);
}
