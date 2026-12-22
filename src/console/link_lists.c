/* console/link_lists.c - the process lists of linked machines (link_lists.h). */
#include "link_lists.h"
#include "backmux/platform.h"

#include <dirent.h>
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* One machine's list while the link that keeps it ("pid PID", its first
 * line) runs: its text, which the caller frees. NULL: none, or an old one. */
static char *read_list(const char *path) {
    char *text = NULL;
    int keeper = 0;
    if (backmux_read_owned_file_no_symlink(path, &text) != 0) return NULL;
    if (sscanf(text, "pid %d", &keeper) != 1 || keeper <= 1 || (kill(keeper, 0) != 0 && errno == ESRCH)) {
        free(text);
        return NULL;
    }
    return text;
}

struct rows_walk {
    bool (*fn)(const struct link_row *, void *);
    void *ctx;
};

/* Each "p" line of one machine's list. fn returns true to stop. */
static bool each_listed(const char *path, const char *machine, void *v) {
    const struct rows_walk *walk = v;
    bool (*fn)(const struct link_row *, void *) = walk->fn;
    void *ctx = walk->ctx;
    char *text = read_list(path);
    if (!text) return false;
    bool stop = false;
    char *save = NULL, size_id[ID_STR_LEN] = "";
    unsigned long long bytes = 0;
    for (char *line = strtok_r(text, "\n", &save); line && !stop; line = strtok_r(NULL, "\n", &save)) {
        if (!strncmp(line, "b ", 2)) {
            char extra;
            if (sscanf(line, "b %12s %llu%c", size_id, &bytes, &extra) != 2) size_id[0] = 0;
            continue;
        }
        if (strncmp(line, "p ", 2) != 0) continue; /* "pid", "machine", "y" */
        struct link_row row = {0};
        char kind[8];
        int used = 0, saved = 0;
        if (sscanf(line, "p %12s %7s %d %64s %31s %n", row.id, kind, &saved, row.name, row.agent, &used) < 5 ||
            !backmux_valid_id(row.id))
            continue;
        row.kind = !strcmp(kind, "acp") ? LINK_ACP : !strcmp(kind, "tty") ? LINK_TERMINAL : !strcmp(kind, "run") ? LINK_RUNNING : LINK_ENDED;
        row.recording_bytes = !strcmp(size_id, row.id) ? (uint64_t)bytes : UINT64_MAX;
        size_id[0] = 0;
        row.saved = saved == 1;
        if (!strcmp(row.name, "-")) row.name[0] = '\0';
        if (!strcmp(row.agent, "-")) row.agent[0] = '\0';
        snprintf(row.machine, sizeof(row.machine), "%s", machine);
        snprintf(row.command, sizeof(row.command), "%s", used > 0 ? line + used : "");
        stop = fn(&row, ctx);
    }
    free(text);
    return stop;
}

/* A list's store ID ("machine ID", its second line); "" when it has none. */
static void list_machine_id(const char *path, char *out, size_t n) {
    char *text = NULL, *at;
    out[0] = '\0';
    if (backmux_read_owned_file_no_symlink(path, &text) != 0) return;
    if ((at = strstr(text, "\nmachine "))) snprintf(out, n, "%.*s", (int)strcspn(at + 9, "\n"), at + 9);
    free(text);
}

#define MAX_LISTS 64

/* Each machine's list, once for each machine: fn(path, machine, ctx)
 * returns true to stop. Two lists of one store (a machine that this one
 * links, and that links this one) are one machine, by its name here. */
static void each_list(const struct backmux_store *store, const char *home, bool (*fn)(const char *, const char *, void *),
                      void *ctx) {
    char dir[BACKMUX_PATH_MAX], self[32] = "", path[BACKMUX_PATH_MAX], *text = NULL;
    if (!store || backmux_checked_snprintf(dir, sizeof(dir), "%s/links", store->base) != 0) return;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/self", dir) == 0 && backmux_read_owned_file_no_symlink(path, &text) == 0) {
        snprintf(self, sizeof(self), "%.*s", (int)strcspn(text, "\n"), text);
        free(text);
    }
    struct {
        char machine[ALIAS_MAX_LEN + 1], id[32];
        bool remote;
    } lists[MAX_LISTS];
    memset(lists, 0, sizeof(lists));
    int count = 0;
    struct backmux_remote r;
    DIR *d = opendir(dir);
    struct dirent *e;
    while (d && count < MAX_LISTS && (e = readdir(d))) {
        size_t n = strlen(e->d_name);
        if (n <= 5 || strcmp(e->d_name + n - 5, ".list") != 0) continue;
        snprintf(lists[count].machine, sizeof(lists[count].machine), "%.*s", (int)(n - 5), e->d_name);
        if (!backmux_valid_alias(lists[count].machine) ||
            backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0)
            continue;
        list_machine_id(path, lists[count].id, sizeof(lists[count].id));
        lists[count].remote = home && backmux_remote_find(home, lists[count].machine, &r) == 0;
        if (!self[0] || strcmp(lists[count].id, self) != 0) count++;
    }
    if (d) closedir(d);
    bool stop = false;
    for (int i = 0; i < count && !stop; i++) {
        bool twice = false;
        for (int j = 0; j < count && !twice; j++)
            twice = j != i && lists[i].id[0] && !strcmp(lists[i].id, lists[j].id) &&
                    (lists[j].remote > lists[i].remote || (j < i && lists[j].remote == lists[i].remote));
        if (twice || backmux_checked_snprintf(path, sizeof(path), "%s/%s.list", dir, lists[i].machine) != 0) continue;
        stop = fn(path, lists[i].machine, ctx);
    }
}

void link_lists_each(const struct backmux_store *store, const char *home, bool (*fn)(const struct link_row *, void *),
                     void *ctx) {
    struct rows_walk walk = {fn, ctx};
    each_list(store, home, each_listed, &walk);
}

/* ---- the layouts of linked machines ("y NAME LINE") ---------------------- */

struct layouts_walk {
    bool (*fn)(const char *, const char *, void *);
    void *ctx;
};

static bool layouts_of(const char *path, const char *machine, void *v) {
    const struct layouts_walk *walk = v;
    char *text = read_list(path), last[ALIAS_MAX_LEN + 1] = "", *save = NULL;
    bool stop = false;
    for (char *line = text ? strtok_r(text, "\n", &save) : NULL; line && !stop; line = strtok_r(NULL, "\n", &save)) {
        char name[ALIAS_MAX_LEN + 1];
        if (strncmp(line, "y ", 2) != 0 || sscanf(line, "y %64s", name) != 1 || !backmux_valid_alias(name) || !strcmp(name, last))
            continue;
        memcpy(last, name, sizeof(name));
        stop = walk->fn(machine, name, walk->ctx);
    }
    free(text);
    return stop;
}

void link_lists_layouts(const struct backmux_store *store, const char *home,
                        bool (*fn)(const char *machine, const char *name, void *), void *ctx) {
    struct layouts_walk walk = {fn, ctx};
    each_list(store, home, layouts_of, &walk);
}

struct layout_text {
    const char *machine, *name;
    FILE *out;
    bool found;
};

static bool layout_of(const char *path, const char *machine, void *v) {
    struct layout_text *t = v;
    if (strcmp(machine, t->machine) != 0) return false;
    char *text = read_list(path), *save = NULL;
    size_t n = strlen(t->name);
    for (char *line = text ? strtok_r(text, "\n", &save) : NULL; line; line = strtok_r(NULL, "\n", &save))
        if (!strncmp(line, "y ", 2) && !strncmp(line + 2, t->name, n) && line[2 + n] == ' ') {
            fprintf(t->out, "%s\n", line + 3 + n);
            t->found = true;
        }
    free(text);
    return true;
}

int link_lists_layout(const struct backmux_store *store, const char *home, const char *machine, const char *name,
                      char **text) {
    size_t len = 0;
    *text = NULL;
    struct layout_text t = {machine, name, open_memstream(text, &len), false};
    if (!t.out) return -1;
    fputs("# Backmux layout 7\n", t.out);
    each_list(store, home, layout_of, &t);
    if (fclose(t.out) != 0 || !t.found) {
        free(*text);
        *text = NULL;
        return -1;
    }
    return 0;
}

struct wanted {
    char name[ALIAS_MAX_LEN + 1], machine[ALIAS_MAX_LEN + 1];
    bool listed, running;
};

static bool wanted_row(const struct link_row *row, void *v) {
    struct wanted *w = v;
    if (strcmp(row->machine, w->machine) != 0) return false;
    w->listed = true;
    w->running = row->kind != LINK_ENDED && (!strcmp(row->name, w->name) || !strcmp(row->id, w->name));
    return w->running;
}

bool link_lists_running(const struct backmux_store *store, const char *home, const char *target, bool *listed) {
    const char *at = strchr(target, '@');
    struct wanted w = {.listed = false};
    *listed = false;
    if (!at || (size_t)(at - target) >= sizeof(w.name)) return false;
    snprintf(w.name, sizeof(w.name), "%.*s", (int)(at - target), target);
    snprintf(w.machine, sizeof(w.machine), "%s", at + 1);
    link_lists_each(store, home, wanted_row, &w);
    *listed = w.listed;
    return w.running;
}

bool link_lists_known_as(const struct backmux_store *store, const char *machine, char *out, size_t n) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (!store || !backmux_valid_alias(machine) ||
        backmux_checked_snprintf(path, sizeof(path), "%s/links/%s.as", store->base, machine) != 0 ||
        backmux_read_owned_file_no_symlink(path, &text) != 0)
        return false;
    text[strcspn(text, "\n")] = '\0';
    bool ok = backmux_valid_alias(text);
    if (ok) snprintf(out, n, "%s", text);
    free(text);
    return ok;
}

bool link_lists_machine_name(const struct backmux_store *store, const char *home, const char *id, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], found_id[32];
    bool found = false, found_remote = false;
    struct backmux_remote r;
    if (!store || backmux_checked_snprintf(dir, sizeof(dir), "%s/links", store->base) != 0) return false;
    DIR *d = opendir(dir);
    for (struct dirent *e; d && (e = readdir(d));) {
        size_t len = strlen(e->d_name);
        char machine[ALIAS_MAX_LEN + 1];
        if (len <= 5 || len - 5 > ALIAS_MAX_LEN || strcmp(e->d_name + len - 5, ".list") != 0) continue;
        snprintf(machine, sizeof(machine), "%.*s", (int)(len - 5), e->d_name);
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0) continue;
        list_machine_id(path, found_id, sizeof(found_id));
        bool remote = home && backmux_remote_find(home, machine, &r) == 0;
        if (strcmp(found_id, id) != 0 || !backmux_valid_alias(machine) || (found && (found_remote || !remote))) continue;
        snprintf(out, n, "%s", machine);
        found = true, found_remote = remote;
    }
    if (d) closedir(d);
    return found;
}
