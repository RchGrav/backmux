#include "backmux/config.h"
#include "backmux/types.h"
#include "settings_internal.h"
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
    struct backmux_remote *list;
    int max, count;
};

static int gather_one(const char *rest, const char *value, void *ctx) {
    struct gather *g = ctx;
    if (g->count >= g->max || !backmux_valid_alias(rest)) return 0;
    /* Keep the command that backmux_remote_find would launch for duplicate names. */
    for (int i = 0; i < g->count; i++)
        if (!strcmp(g->list[i].name, rest)) return 0;
    struct backmux_remote *r = &g->list[g->count];
    if (backmux_checked_snprintf(r->name, sizeof(r->name), "%s", rest) != 0 ||
        backmux_checked_snprintf(r->command, sizeof(r->command), "%s", value) != 0)
        return 0;
    r->linked = false;
    r->color = g->count % BACKMUX_REMOTE_COLORS;
    g->count++;
    return 0;
}

static int gather_details(const char *key, const char *value, void *ctx) {
    struct gather *g = ctx;
    bool link = !strncmp(key, LINK_PREFIX, sizeof(LINK_PREFIX) - 1);
    if (!link && strncmp(key, COLOR_PREFIX, sizeof(COLOR_PREFIX) - 1)) return 0;
    const char *name = key + (link ? sizeof(LINK_PREFIX) : sizeof(COLOR_PREFIX)) - 1;
    for (int i = 0; i < g->count; i++) {
        struct backmux_remote *r = &g->list[i];
        if (strcmp(r->name, name)) continue;
        if (link) r->linked = !strcmp(value, "on");
        else r->color = value[0] >= '0' && value[0] < '0' + BACKMUX_REMOTE_COLORS && !value[1]
                            ? value[0] - '0' : i % BACKMUX_REMOTE_COLORS;
        break;
    }
    return 0;
}

int backmux_remotes_read(const char *home, struct backmux_remote *list, int max) {
    struct gather g = {list, max, 0};
    if (backmux_settings_scan(home, REMOTE_PREFIX, gather_one, gather_details, &g) != 0) return -1;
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

static int check_capacity(const char *text, const void *ctx) {
    const char *key = ctx;
    struct backmux_remote list[BACKMUX_REMOTE_MAX];
    struct gather g = {list, BACKMUX_REMOTE_MAX, 0};
    if (backmux_settings_visit(text, REMOTE_PREFIX, gather_one, &g)) return -1;
    if (g.count < BACKMUX_REMOTE_MAX) return 0;
    for (int i = 0; i < g.count; i++)
        if (!strcmp(list[i].name, key + sizeof(REMOTE_PREFIX) - 1)) return 0;
    errno = ENOSPC;
    return -1;
}

int backmux_remote_put(const char *home, const char *name, int argc, char **argv) {
    char key[sizeof(REMOTE_PREFIX) + ALIAS_MAX_LEN], value[BACKMUX_PATH_MAX];
    if (!backmux_valid_alias(name) || backmux_checked_snprintf(key, sizeof(key), REMOTE_PREFIX "%s", name) != 0) {
        errno = EINVAL;
        return -1;
    }
    if (argc == 0) {
        char link[sizeof(LINK_PREFIX) + ALIAS_MAX_LEN], color[sizeof(COLOR_PREFIX) + ALIAS_MAX_LEN];
        snprintf(link, sizeof(link), LINK_PREFIX "%s", name);
        snprintf(color, sizeof(color), COLOR_PREFIX "%s", name);
        const char *keys[] = {key, link, color}, *values[] = {NULL, NULL, NULL};
        return backmux_settings_put_many(home, keys, values, 3);
    }
    if (!argv[0] || !argv[0][0]) return errno = ENOEXEC, -1;
    for (int i = 0; i < argc; i++)
        if (backmux_has_control_chars(argv[i])) return errno = EILSEQ, -1;
    if (backmux_format_argv_human(value, sizeof(value), argc, argv) != 0) return errno = E2BIG, -1;
    const char *keys[] = {key}, *values[] = {value};
    const struct settings_edit edit = {.check = check_capacity, .context = key};
    return backmux_settings_edit(home, keys, values, 1, &edit);
}

struct machine_check {
    const struct backmux_remote *source;
    const char *destination;
};

static int check_machine(const char *text, const void *ctx) {
    const struct machine_check *check = ctx;
    const struct backmux_remote *source = check->source, *found = NULL;
    struct backmux_remote list[BACKMUX_REMOTE_MAX];
    struct gather g = {list, BACKMUX_REMOTE_MAX, 0};
    if (backmux_settings_visit(text, REMOTE_PREFIX, gather_one, &g) ||
        backmux_settings_visit(text, "", gather_details, &g)) return -1;
    for (int i = 0; i < g.count; i++) {
        if (check->destination && !strcmp(list[i].name, check->destination)) return errno = EEXIST, -1;
        if (!strcmp(list[i].name, source->name)) found = &list[i];
    }
    if (!found || strcmp(found->command, source->command) || found->color != source->color ||
        found->linked != source->linked) return errno = ESTALE, -1;
    return 0;
}

/* Keep the command in place. Default colors depend on the order of the
 * machine entries. Remove stale color and link settings for the new name. */
int backmux_remote_move(const char *home, const struct backmux_remote *source, const char *name) {
    if (!backmux_valid_alias(source->name) || !backmux_valid_alias(name) || !strcmp(source->name, name))
        return errno = EINVAL, -1;
    char keys[6][sizeof(REMOTE_PREFIX) + ALIAS_MAX_LEN], color[4];
    const char *prefix[] = {REMOTE_PREFIX, LINK_PREFIX, COLOR_PREFIX};
    for (int i = 0; i < 3; i++) {
        snprintf(keys[i], sizeof(keys[i]), "%s%s", prefix[i], source->name);
        snprintf(keys[i + 3], sizeof(keys[i]), "%s%s", prefix[i], name);
    }
    snprintf(color, sizeof(color), "%d", source->color);
    const char *match[] = {keys[0], keys[1], keys[2], keys[3], keys[4], keys[5]};
    const char *output[] = {keys[3], keys[4], keys[5], keys[3], keys[4], keys[5]};
    const char *values[] = {source->command, source->linked ? "on" : NULL, color, NULL, NULL, NULL};
    struct machine_check check = {.source = source, .destination = name};
    const struct settings_edit edit = {.check = check_machine, .context = &check, .replacement = output};
    return backmux_settings_edit(home, match, values, 6, &edit);
}

/* Check the probed command again under the settings lock. */
int backmux_remote_enable(const char *home, const struct backmux_remote *source) {
    char key[sizeof(LINK_PREFIX) + ALIAS_MAX_LEN];
    if (!backmux_valid_alias(source->name) ||
        backmux_checked_snprintf(key, sizeof(key), LINK_PREFIX "%s", source->name) != 0)
        return errno = EINVAL, -1;
    struct machine_check check = {.source = source};
    const struct settings_edit edit = {.check = check_machine, .context = &check};
    return backmux_settings_edit(home, (const char *[]){key}, (const char *[]){"on"}, 1, &edit);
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

/* The link's own state, as linked_machines.c keeps it: linked, connecting, or
 * unreachable: WHY. */
void backmux_link_status(const struct backmux_store *store, const char *name, char *out, size_t n) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    out[0] = '\0';
    if (!backmux_valid_alias(name) ||
        backmux_checked_snprintf(path, sizeof(path), "%s/links/%s.status", store->base, name) != 0 ||
        backmux_read_owned_file_no_symlink(path, &text) != 0)
        return;
    snprintf(out, n, "%.*s", (int)strcspn(text, "\n"), text);
    free(text);
}
