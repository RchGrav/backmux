#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/store.h"
#include "backmux/core.h"

/* store/remotes.c - the remote machines a person has configured: one
 * "remote.NAME COMMAND" line each in the settings file (settings.c), so the
 * list is plain text beside the other settings and rewritten atomically. A
 * machine's place in the list picks its color in the workspace; an edit
 * keeps the place. A linked machine (backmux remote link) also has a
 * "link.NAME on" line. */

#define REMOTE_PREFIX "remote."
#define LINK_PREFIX "link."

struct gather {
    const char *home;
    struct backmux_remote *list;
    int max, count;
};

static int gather_one(const char *rest, const char *value, void *ctx) {
    struct gather *g = ctx;
    if (g->count >= g->max || !backmux_valid_alias(rest)) return 0;
    struct backmux_remote *r = &g->list[g->count];
    if (backmux_checked_snprintf(r->name, sizeof(r->name), "%s", rest) != 0 ||
        backmux_checked_snprintf(r->command, sizeof(r->command), "%s", value) != 0)
        return 0;
    char key[sizeof(LINK_PREFIX) + ALIAS_MAX_LEN], on[8] = "";
    r->linked = backmux_checked_snprintf(key, sizeof(key), LINK_PREFIX "%s", rest) == 0 &&
                backmux_settings_get(g->home, key, on, sizeof(on)) == 0 && !strcmp(on, "on");
    r->color = g->count++;
    return 0;
}

int backmux_remotes_read(const char *home, struct backmux_remote *list, int max) {
    struct gather g = {home, list, max, 0};
    if (backmux_settings_each(home, REMOTE_PREFIX, gather_one, &g) != 0) return -1;
    return g.count;
}

int backmux_remote_find(const char *home, const char *name, struct backmux_remote *out) {
    struct backmux_remote list[BACKMUX_REMOTE_MAX];
    int n = backmux_remotes_read(home, list, BACKMUX_REMOTE_MAX);
    if (n < 0) return -1;
    for (int i = 0; i < n; i++)
        if (!strcmp(list[i].name, name)) {
            *out = list[i];
            return 0;
        }
    return 1;
}

int backmux_remote_put(const char *home, const char *name, int argc, char **argv) {
    char key[sizeof(REMOTE_PREFIX) + ALIAS_MAX_LEN], value[BACKMUX_PATH_MAX];
    if (!backmux_valid_alias(name) || backmux_checked_snprintf(key, sizeof(key), REMOTE_PREFIX "%s", name) != 0) {
        errno = EINVAL;
        return -1;
    }
    if (argc == 0) return backmux_remote_link_put(home, name, false) != 0 ? -1 : backmux_settings_put(home, key, NULL);
    struct backmux_remote found;
    int have = backmux_remote_find(home, name, &found);
    if (have < 0) return -1;
    struct backmux_remote list[BACKMUX_REMOTE_MAX];
    if (have == 1 && backmux_remotes_read(home, list, BACKMUX_REMOTE_MAX) >= BACKMUX_REMOTE_MAX) {
        errno = ENOSPC;
        return -1;
    }
    if (backmux_format_argv_human(value, sizeof(value), argc, argv) != 0) return -1;
    return backmux_settings_put(home, key, value);
}

int backmux_remote_link_put(const char *home, const char *name, bool on) {
    char key[sizeof(LINK_PREFIX) + ALIAS_MAX_LEN];
    if (!backmux_valid_alias(name) || backmux_checked_snprintf(key, sizeof(key), LINK_PREFIX "%s", name) != 0) {
        errno = EINVAL;
        return -1;
    }
    return backmux_settings_put(home, key, on ? "on" : NULL);
}
