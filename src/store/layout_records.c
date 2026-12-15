#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/store.h"
#include "backmux/core.h"
#include "store_internal.h"

#include <dirent.h>

/* store/layout_records.c - the process records that layouts hold
 * (~/.config/backmux/layouts/NAME, format 7; console/mux_layouts.c).
 *
 * Saving a layout saves every pane's launch record, so a pane is "pane
 * PLACE NAME ID" alone: purge never removes a saved record. A process that
 * is not saved (its save failed, or unsaved since) also has its whole
 * record, launch recipe and ID, as "record ID JSON" on one line, so a load
 * can start it again under its ID after purge removes its record
 * (runtime/layout_cmd.c). backmux save
 * takes the record line out of every layout (drop); backmux manager
 * unsave puts it back (put). backmux rm and delete take the process out of
 * every layout, its pane lines and its record line (forget). */

#define LAYOUT_HEAD "# Backmux layout 7\n"

char *backmux_record_json_line(const char *record_dir, const char *id) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (!backmux_valid_id(id) || backmux_checked_snprintf(path, sizeof(path), "%s/%s.json", record_dir, id) != 0 ||
        backmux_read_owned_file_capped(path, MAX_RECORD_BYTES, &text, NULL) != 0)
        return NULL;
    size_t k = 0;
    for (size_t i = 0; text[i]; i++)
        if (text[i] != '\n' && text[i] != '\r') text[k++] = text[i]; /* a JSON string escapes its newlines */
    text[k] = '\0';
    return text;
}

struct text {
    const char *at;
    size_t len;
};

static int emit_text(FILE *f, void *ctx) {
    const struct text *t = ctx;
    return fwrite(t->at, 1, t->len, f) == t->len ? 0 : -1;
}

/* Each layout of format 7 through change(), which says whether it changed
 * the text (and may replace it); a changed layout is written again. */
static int each_layout(const char *home, bool (*change)(char **text, const char *name, void *ctx),
                        void *ctx, void (*written)(void *, const char *, bool)) {
    char dir[BACKMUX_PATH_MAX];
    if (!home || backmux_layouts_dir(home, dir, sizeof(dir)) != 0) return 0;
    int failures = 0;
    struct dirent **ents = NULL;
    int n = scandir(dir, &ents, NULL, alphasort);
    for (int i = 0; i < n; i++) {
        char path[BACKMUX_PATH_MAX], *text = NULL;
        const char *name = ents[i]->d_name;
        if (backmux_valid_alias(name) && backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, name) == 0 &&
            backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &text, NULL) == 0) {
            if (!strncmp(text, LAYOUT_HEAD, strlen(LAYOUT_HEAD)) && change(&text, name, ctx)) {
                struct text t = {text, strlen(text)};
                int rc = backmux_atomic_write_json(dir, name, 0600, false, emit_text, &t, NULL, 0);
                if (rc) failures++;
                if (written) written(ctx, name, rc == 0);
            }
            free(text);
        }
        free(ents[i]);
    }
    free(ents);
    return failures;
}

/* The lines of text, each without its newline, to fn; stops when fn says. */
static void each_line(const char *text, bool (*fn)(const char *line, size_t n, void *ctx), void *ctx) {
    for (const char *line = text; *line;) {
        const char *nl = strchr(line, '\n');
        size_t n = nl ? (size_t)(nl - line) : strlen(line);
        if (!fn(line, n, ctx)) return;
        line += nl ? n + 1 : n;
    }
}

static bool is_record_of(const char *line, size_t n, const char *id) {
    size_t idn = strlen(id);
    return n > 8 + idn && !strncmp(line, "record ", 7) && !strncmp(line + 7, id, idn) && line[7 + idn] == ' ';
}

static bool is_pane_of(const char *line, size_t n, const char *id) {
    char copy[160], place[4], name[ALIAS_MAX_LEN + 2], pid[ID_STR_LEN + 2];
    if (n >= sizeof(copy) || strncmp(line, "pane ", 5) != 0) return false;
    memcpy(copy, line, n), copy[n] = '\0';
    return sscanf(copy, "pane %3s %65s %13s", place, name, pid) == 3 && !strcmp(pid, id);
}

/* The lines of text that go (the process's record line; with panes, its
 * pane lines too) taken out; true when any went. */
static bool take_out(char **text, const char *id, bool panes) {
    char *out = *text;
    bool changed = false;
    for (char *line = *text; *line;) {
        char *nl = strchr(line, '\n');
        size_t n = nl ? (size_t)(nl - line) + 1 : strlen(line), len = n - (nl ? 1 : 0);
        if (is_record_of(line, len, id) || (panes && is_pane_of(line, len, id))) changed = true;
        else memmove(out, line, n), out += n;
        line += n;
    }
    *out = '\0';
    return changed;
}

static bool drop(char **text, const char *name, void *ctx) {
    (void)name;
    return take_out(text, ctx, false);
}

int backmux_layouts_drop_record(const char *home, const char *id) {
    return backmux_valid_id(id) ? each_layout(home, drop, (void *)id, NULL) : 0;
}

struct forget {
    const char *id;
    char *names;
    size_t cap, used;
    int count;
};

static bool forget(char **text, const char *name, void *ctx) {
    struct forget *f = ctx;
    (void)name;
    return take_out(text, f->id, true);
}

static void forgotten(void *ctx, const char *name, bool success) {
    struct forget *f = ctx;
    if (!success) return;
    f->count++;
    if (f->used < f->cap) {
        int w = snprintf(f->names + f->used, f->cap - f->used, "%s%s", f->used ? ", " : "", name);
        f->used += w > 0 ? (size_t)w : 0;
    }
}

int backmux_layouts_forget(const char *home, const char *id, char *names, size_t cap, int *failures) {
    struct forget f = {.id = id, .names = names, .cap = cap};
    if (cap) names[0] = '\0';
    *failures = backmux_valid_id(id) ? each_layout(home, forget, &f, forgotten) : 0;
    if (cap && f.used >= cap) names[cap - 1] = '\0';
    return f.count;
}

struct put {
    const char *id, *json;
    bool pane, record;
};

static bool look(const char *line, size_t n, void *ctx) {
    struct put *p = ctx;
    char copy[160], place[4], name[ALIAS_MAX_LEN + 2], id[ID_STR_LEN + 2];
    if (is_record_of(line, n, p->id)) p->record = true;
    if (n < sizeof(copy) && !strncmp(line, "pane ", 5)) {
        memcpy(copy, line, n), copy[n] = '\0';
        if (sscanf(copy, "pane %3s %65s %13s", place, name, id) == 3 && !strcmp(id, p->id)) p->pane = true;
    }
    return !p->record;
}

static bool put(char **text, const char *name, void *ctx) {
    (void)name;
    struct put *p = ctx;
    p->pane = p->record = false;
    each_line(*text, look, p);
    if (!p->pane || p->record) return false;
    size_t len = strlen(*text), more = strlen(p->id) + strlen(p->json) + 16;
    char *grown = realloc(*text, len + more);
    if (!grown) return false;
    snprintf(grown + len, more, "%srecord %s %s\n", len && grown[len - 1] != '\n' ? "\n" : "", p->id, p->json);
    *text = grown;
    return true;
}

void backmux_layouts_put_record(const char *home, const char *record_dir, const char *id) {
    struct put p = {id, backmux_record_json_line(record_dir, id), false, false};
    if (p.json) each_layout(home, put, &p, NULL);
    free((char *)p.json);
}
