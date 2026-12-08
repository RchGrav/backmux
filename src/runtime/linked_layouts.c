#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "remote_internal.h"

#include <dirent.h>

/* runtime/linked_layouts.c - this machine's layouts in the link's list
 * (docs/linked-workspaces.md, section 8, rule 11): "y NAME LINE" for each
 * view, wide and pane line of each layout (~/.config/backmux/layouts/NAME,
 * format 5), in name order. The other machine's Record Manager lists them,
 * and a load there takes the running processes the layout names
 * (console/mux_layouts.c). A "from" line names a third machine's process,
 * and a "record" line is for starting a process here, so neither is sent. */

#define LAYOUTS_LISTED 64

static int by_name(const void *a, const void *b) {
    return strcmp((const char *)a, (const char *)b);
}

/* The lines of one layout into out; false when they do not all fit. */
static bool add_layout(const char *dir, const char *name, char *out, size_t cap, size_t *used) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, name) != 0 ||
        backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &text, NULL) != 0)
        return true;
    size_t start = *used;
    char *save = NULL, *line = strtok_r(text, "\n", &save);
    bool fits = true;
    if (line && !strcmp(line, "# Backmux layout 5")) {
        while (fits && (line = strtok_r(NULL, "\n", &save))) {
            if (strncmp(line, "view ", 5) && strncmp(line, "wide ", 5) && strncmp(line, "pane ", 5) &&
                strncmp(line, "columns ", 8) && strncmp(line, "rows ", 5))
                continue;
            int w = snprintf(out + *used, cap - *used, "y %s %s\n", name, line);
            fits = w > 0 && (size_t)w < cap - *used;
            if (fits) *used += (size_t)w;
        }
    }
    free(text);
    if (!fits) *used = start, out[start] = '\0'; /* a layout is sent whole or not at all */
    return fits;
}

size_t linked_layouts_list(const char *home, char *out, size_t cap) {
    char dir[BACKMUX_PATH_MAX], names[LAYOUTS_LISTED][ALIAS_MAX_LEN + 1];
    int n = 0;
    if (!home || !cap || backmux_layouts_dir(home, dir, sizeof(dir)) != 0) return 0;
    DIR *d = opendir(dir);
    for (struct dirent *e; d && n < LAYOUTS_LISTED && (e = readdir(d));)
        if (backmux_valid_alias(e->d_name)) snprintf(names[n++], ALIAS_MAX_LEN + 1, "%.*s", ALIAS_MAX_LEN, e->d_name);
    if (d) closedir(d);
    qsort(names, (size_t)n, sizeof(names[0]), by_name); /* the same order each time: an unchanged list is not sent */
    size_t used = 0;
    for (int i = 0; i < n && add_layout(dir, names[i], out, cap, &used); i++) continue;
    return used;
}
