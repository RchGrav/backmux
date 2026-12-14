#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/store.h"
#include "backmux/core.h"

/* store/remotes.c - the remote machines a person has configured: one
 * "remote.NAME COMMAND" line each in the settings file (settings.c), so the
 * list is plain text beside the other settings and rewritten atomically. A
 * machine's place in the list picks its color in the terminal, unless a
 * "color.NAME N" line sets one; an edit keeps the place. A linked machine
 * (backmux remote link) also has a "link.NAME on" line. */

#define REMOTE_PREFIX "remote."
#define LINK_PREFIX "link."
#define COLOR_PREFIX "color."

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
    int set = backmux_remote_color_get(g->home, rest);
    r->color = set >= 0 ? set : g->count % BACKMUX_REMOTE_COLORS;
    g->count++;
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
    if (argc == 0)
        return backmux_remote_link_put(home, name, false) != 0 || backmux_remote_color_put(home, name, -1) != 0
                   ? -1
                   : backmux_settings_put(home, key, NULL);
    if (!argv[0] || !argv[0][0]) return errno = ENOEXEC, -1;
    for (int i = 0; i < argc; i++)
        if (backmux_has_control_chars(argv[i])) return errno = EILSEQ, -1;
    struct backmux_remote found;
    int have = backmux_remote_find(home, name, &found);
    if (have < 0) return -1;
    struct backmux_remote list[BACKMUX_REMOTE_MAX];
    if (have == 1 && backmux_remotes_read(home, list, BACKMUX_REMOTE_MAX) >= BACKMUX_REMOTE_MAX) {
        errno = ENOSPC;
        return -1;
    }
    if (backmux_format_argv_human(value, sizeof(value), argc, argv) != 0) return errno = E2BIG, -1;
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

int backmux_remote_color_put(const char *home, const char *name, int color) {
    char key[sizeof(COLOR_PREFIX) + ALIAS_MAX_LEN], value[4];
    if (!backmux_valid_alias(name) || color < -1 || color >= BACKMUX_REMOTE_COLORS ||
        backmux_checked_snprintf(key, sizeof(key), COLOR_PREFIX "%s", name) != 0) {
        errno = EINVAL;
        return -1;
    }
    snprintf(value, sizeof(value), "%d", color);
    return backmux_settings_put(home, key, color < 0 ? NULL : value);
}

int backmux_remote_color_get(const char *home, const char *name) {
    char key[sizeof(COLOR_PREFIX) + ALIAS_MAX_LEN], color[8] = "";
    if (!backmux_valid_alias(name) || backmux_checked_snprintf(key, sizeof(key), COLOR_PREFIX "%s", name) != 0 ||
        backmux_settings_get(home, key, color, sizeof(color)) != 0)
        return -1;
    return color[0] >= '0' && color[0] < '0' + BACKMUX_REMOTE_COLORS && !color[1] ? color[0] - '0' : -1;
}

bool backmux_link_renamed(const struct backmux_store *store, const char *name, char *out, size_t n) {
    char now[ALIAS_MAX_LEN + 1];
    bool moved = false;
    snprintf(now, sizeof(now), "%s", name);
    for (int hop = 0; hop < 4; hop++) { /* renamed again since */
        char path[BACKMUX_PATH_MAX], text[ALIAS_MAX_LEN + 2];
        if (!backmux_valid_alias(now) ||
            backmux_checked_snprintf(path, sizeof(path), "%s/links/%s.renamed", store->base, now) != 0)
            break;
        int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) break;
        ssize_t k = read(fd, text, sizeof(text) - 1);
        close(fd);
        if (k <= 0) break;
        text[k] = '\0';
        text[strcspn(text, "\n")] = '\0';
        if (!backmux_valid_alias(text) || !strcmp(text, name)) break;
        snprintf(now, sizeof(now), "%.*s", ALIAS_MAX_LEN, text);
        moved = true;
    }
    if (moved) snprintf(out, n, "%s", now);
    return moved;
}

static const char *const color_names[BACKMUX_REMOTE_COLORS] = {"blue", "orange", "purple", "teal",
                                                                "red",  "green",  "pink",   "brown"};

const char *backmux_remote_color_name(int color) {
    return color >= 0 && color < BACKMUX_REMOTE_COLORS ? color_names[color] : "";
}

int backmux_remote_color_parse(const char *word) {
    for (int i = 0; i < BACKMUX_REMOTE_COLORS; i++)
        if (!strcmp(word, color_names[i])) return i;
    return -1;
}
