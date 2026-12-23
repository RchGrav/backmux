/* console/mux_export_dialog.c - Save Export dialog logic: field navigation,
 * validation, preference persistence, Folder Browser integration, and
 * spawning `backmux manager export`. */
#include "mux_export_dialog.h"
#include "mux_manager.h"
#include "backmux/app_features.h"
#include "backmux/store.h"
#include <math.h>
#include <stdlib.h>

static bool field_active(struct export_layout box, enum export_kind kind, enum export_field f) {
    if (f == EXF_BROWSE) return box.width - 4 > 18;
    if (f == EXF_FILENAME || f == EXF_DEST) return true;
    if (f == EXF_SAVE || f == EXF_CANCEL) return box.height >= 10;
    if (f == EXF_CRT) return kind <= EXPORT_VIDEO;
    return !box.compact && kind == EXPORT_HTML;
}

struct export_layout mux_export_dialog_layout(struct mux *m) {
    struct mux_manager *g = m->manager;
    enum export_kind kind = g->export_kind;
    int w = m->tcols > 68 ? 66 : m->tcols - 2;
    int full = kind == EXPORT_HTML ? 20 : kind == EXPORT_VIDEO ? 11 : 10;
    bool compact = m->arows < full || (kind == EXPORT_HTML && w < 52);
    int h = compact ? (m->arows > 10 ? 10 : m->arows) : full;
    struct export_layout box = {w, h, compact};
    if (!field_active(box, kind, g->export_dlg.focus)) g->export_dlg.focus = EXF_FILENAME;
    return box;
}

static enum export_field next_field(struct export_layout box, enum export_kind kind, enum export_field cur, int dir) {
    int f = (int)cur;
    for (int i = 0; i < EXF_COUNT; i++) {
        f = (f + dir + EXF_COUNT) % EXF_COUNT;
        if (field_active(box, kind, (enum export_field)f)) return (enum export_field)f;
    }
    return EXF_FILENAME;
}

static bool resolve_dest(const char *dest, char *out, size_t n) {
    if (!dest || !dest[0]) {
        if (getcwd(out, n)) return true;
        const char *home = backmux_console_home();
        return snprintf(out, n, "%s", home && home[0] ? home : "/") < (int)n;
    }
    return folder_browser_resolve_path(dest, NULL, out, n);
}

static uint32_t ctrl_bit(enum export_field f) {
    switch (f) {
    case EXF_CTRL_PLAYBACK: return BACKMUX_HTML_CTRL_PLAYBACK;
    case EXF_CTRL_SCRUB: return BACKMUX_HTML_CTRL_SCRUB;
    case EXF_CTRL_SPEED: return BACKMUX_HTML_CTRL_SPEED;
    case EXF_CTRL_JOG: return BACKMUX_HTML_CTRL_JOG;
    case EXF_CTRL_FONT: return BACKMUX_HTML_CTRL_FONT_SIZE;
    case EXF_CTRL_TIME: return BACKMUX_HTML_CTRL_TIME;
    case EXF_CTRL_CRT: return BACKMUX_HTML_CTRL_CRT;
    default: return 0;
    }
}

void mux_export_dialog_init(struct export_dialog *dlg, const char *home) {
    folder_browser_close(&dlg->browser);
    memset(dlg, 0, sizeof(*dlg));
    struct backmux_export_prefs prefs;
    backmux_export_prefs_load(home, &prefs);
    if (prefs.dest[0]) {
        snprintf(dlg->dest, sizeof(dlg->dest), "%s", prefs.dest);
    } else if (!getcwd(dlg->dest, sizeof(dlg->dest))) {
        snprintf(dlg->dest, sizeof(dlg->dest), "%s", home && home[0] ? home : "/");
    }
    dlg->dest_cursor = strlen(dlg->dest);
    backmux_export_speed_format(dlg->speed_text, sizeof(dlg->speed_text), prefs.speed);
    dlg->speed_cursor = strlen(dlg->speed_text);
    if (prefs.font_size == 0) snprintf(dlg->font_text, sizeof(dlg->font_text), "Fit");
    else snprintf(dlg->font_text, sizeof(dlg->font_text), "%u", (unsigned)prefs.font_size);
    dlg->font_cursor = strlen(dlg->font_text);
    dlg->crt = prefs.crt;
    dlg->autoplay = prefs.autoplay;
    dlg->loop = prefs.loop;
    dlg->controls = prefs.controls;
    dlg->classic = prefs.crt;
    dlg->pointer = dlg->filter = true;
    dlg->focus = EXF_FILENAME;
}

void mux_export_dialog_enter_save(struct mux *m) {
    struct mux_manager *g = m->manager;
    g->input[0] = '\0';
    g->cursor = 0;
    g->export_dlg.focus = EXF_FILENAME;
    g->status[0] = '\0';
    g->export_step = EXPORT_FILENAME;
}

static void part_text(const struct mux_manager *manager, char from[32], char to[32]) {
    uint64_t a = manager->export_from / 1000000, b = manager->export_to / 1000000;
    if (b && b * 1000000 == manager->export_to) b--;
    if (a > b) a = b;
    snprintf(from, 32, "%" PRIu64 ".%03u", a / 1000, (unsigned)(a % 1000));
    snprintf(to, 32, "%" PRIu64 ".%03u", b / 1000, (unsigned)(b % 1000));
}

static bool parse_speed(const char *text, double *out) {
    if (!text || !*text) return false;
    char *end = NULL;
    double v = strtod(text, &end);
    if (!end || end == text || !backmux_export_speed_valid(v)) return false;
    while (*end == ' ' || *end == 'x' || *end == 'X') end++;
    if (*end && !strcmp(end, "\xc3\x97")) end += 2; /* UTF-8 multiplication sign */
    if (*end) return false;
    *out = v;
    return true;
}

static bool parse_font(const char *text, uint16_t *out) {
    if (!text || !*text) return false;
    if (!strcmp(text, "fit") || !strcmp(text, "Fit") || !strcmp(text, "FIT")) {
        *out = 0;
        return true;
    }
    char *end = NULL;
    unsigned long v = strtoul(text, &end, 10);
    if (!end || end == text || *end || v < 8 || v > 128) return false;
    *out = (uint16_t)v;
    return true;
}

static const char *file_part(const char *path) {
    const char *slash = strrchr(path, '/');
    return slash ? slash + 1 : path;
}

const char *mux_export_suffix(const struct mux *m) {
    const struct mux_manager *g = m->manager;
    const char *base = file_part(g->input);
    return strchr(base, '.') ? "" : export_choices[g->export_kind].filename;
}

static void trigger_save(struct mux *m, const struct backmux_session_item *item) {
    struct mux_manager *g = m->manager;
    struct export_dialog *dlg = &g->export_dlg;
    enum export_kind kind = g->export_kind;
    double speed = 1.0;
    uint16_t font = 0;
    if (kind == EXPORT_HTML) {
        if (!parse_speed(dlg->speed_text, &speed)) {
            if (mux_export_dialog_layout(m).compact)
                snprintf(g->status, sizeof(g->status), "Resize to 54x20 to edit speed.");
            else {
                dlg->focus = EXF_SPEED;
                snprintf(g->status, sizeof(g->status), "Use 0 or a speed from 0.0001 to 100 in either direction.");
            }
            return;
        }
        if (!parse_font(dlg->font_text, &font)) {
            if (mux_export_dialog_layout(m).compact)
                snprintf(g->status, sizeof(g->status), "Resize to 54x20 to edit font size.");
            else {
                dlg->focus = EXF_FONT;
                snprintf(g->status, sizeof(g->status), "Font size must be Fit or 8 to 128.");
            }
            return;
        }
    }
    if (backmux_has_control_chars(g->input) || backmux_has_control_chars(dlg->dest)) {
        snprintf(g->status, sizeof(g->status), "Filename and destination cannot contain control characters.");
        return;
    }
    const char *base = file_part(g->input);
    if (!*base || !strcmp(base, export_choices[kind].filename) || !strcmp(base, ".") || !strcmp(base, "..")) {
        dlg->focus = EXF_FILENAME;
        snprintf(g->status, sizeof(g->status), "Enter a filename.");
        return;
    }
    char name[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(name, sizeof(name), "%s%s", g->input, mux_export_suffix(m)) != 0) {
        snprintf(g->status, sizeof(g->status), "Filename is too long.");
        return;
    }
    char resolved_dest[BACKMUX_PATH_MAX] = "";
    char full_path[BACKMUX_PATH_MAX];
    if (g->input[0] == '/') {
        snprintf(full_path, sizeof(full_path), "%s", name);
    } else {
        if (!resolve_dest(dlg->dest, resolved_dest, sizeof(resolved_dest))) {
            snprintf(g->status, sizeof(g->status), "Invalid destination folder.");
            return;
        }
        size_t dl = strlen(resolved_dest);
        while (dl > 1 && resolved_dest[dl - 1] == '/') dl--;
        int rc = (dl == 1 && resolved_dest[0] == '/')
                     ? backmux_checked_snprintf(full_path, sizeof(full_path), "/%s", name)
                     : backmux_checked_snprintf(full_path, sizeof(full_path), "%.*s/%s", (int)dl, resolved_dest, name);
        if (rc != 0) {
            snprintf(g->status, sizeof(g->status), "Output path is too long.");
            return;
        }
    }
    /* Stage preferences on the running export job once started. */
    struct backmux_export_prefs prefs = {
        .speed = speed,
        .font_size = font,
        .controls = dlg->controls,
        .crt = dlg->crt,
        .autoplay = dlg->autoplay,
        .loop = dlg->loop,
    };
    if (resolved_dest[0]) snprintf(prefs.dest, sizeof(prefs.dest), "%s", resolved_dest);
    else if (dlg->dest[0] && resolve_dest(dlg->dest, resolved_dest, sizeof(resolved_dest)))
        snprintf(prefs.dest, sizeof(prefs.dest), "%s", resolved_dest);

    char run[32], from[32], to[32], id[ID_STR_LEN + ALIAS_MAX_LEN + 2];
    char speed_arg[32], font_arg[16], ctrl_arg[16];
    if (item->machine[0]) snprintf(id, sizeof(id), "%s@%s", item->id, item->machine);
    else snprintf(id, sizeof(id), "%s", item->id);
    snprintf(run, sizeof(run), "%" PRIu64, g->export_run);
    part_text(g, from, to);
    backmux_export_speed_format(speed_arg, sizeof(speed_arg), speed);
    if (font == 0) snprintf(font_arg, sizeof(font_arg), "fit");
    else snprintf(font_arg, sizeof(font_arg), "%u", (unsigned)font);
    snprintf(ctrl_arg, sizeof(ctrl_arg), "%u", (unsigned)(dlg->controls & BACKMUX_HTML_CTRL_ALL));

    char views[48];
    char *args[32 + 32 * 6] = {"manager"};
    size_t n = 1;
    if (m->store->kind == STORE_SYSTEM_MANAGED) args[n++] = "--system";
    args[n++] = "export";
    args[n++] = id;
    args[n++] = (char *)export_choices[kind].command;
    args[n++] = full_path;
    if (kind <= EXPORT_VIDEO) args[n++] = dlg->crt ? "--crt" : "--no-crt";
    if (kind == EXPORT_HTML) {
        snprintf(views, sizeof(views), "terminal%s%s%s", dlg->classic ? ",classic" : "",
                 dlg->studio ? ",studio" : "", dlg->wide ? ",wide" : "");
        if (dlg->lcd) strcat(views, ",lcd");
        if (!dlg->pointer) args[n++] = "--no-pointer";
        if (dlg->stream) args[n++] = "--stream";
        if (g->use_chapters) {
            for (int i = 0; i < g->chapter_count; i++) {
                struct export_chapter *ch = &g->chapters[i];
                if (ch->path[0]) {
                    args[n++] = "--screen";
                    args[n++] = ch->path;
                } else {
                    args[n++] = "--clip";
                    args[n++] = ch->id;
                    args[n++] = ch->run;
                    args[n++] = ch->from;
                    args[n++] = ch->to;
                }
                args[n++] = ch->name;
            }
        }
        args[n++] = "--views";
        args[n++] = views;
        if (!dlg->filter) args[n++] = "--no-filter";
        args[n++] = "--speed";
        args[n++] = speed_arg;
        args[n++] = "--font-size";
        args[n++] = font_arg;
        args[n++] = dlg->autoplay ? "--autoplay" : "--no-autoplay";
        args[n++] = dlg->loop ? "--loop" : "--no-loop";
        args[n++] = "--controls";
        args[n++] = ctrl_arg;
    }
    if (!g->use_chapters && g->export_run && kind <= EXPORT_VIDEO) args[n++] = run;
    if (!g->use_chapters && g->export_run && kind <= EXPORT_VIDEO && g->export_part) {
        args[n++] = from;
        args[n++] = to;
    }
    args[n++] = "--progress";
    args[n] = NULL;
    const char *error = mux_export_start(m, args);
    if (error) {
        snprintf(g->status, sizeof(g->status), "%s", error);
    } else {
        mux_export_set_prefs(m, &prefs, kind == EXPORT_HTML);
        snprintf(dlg->saved_path, sizeof(dlg->saved_path), "%s", full_path);
        g->export_step = EXPORT_SAVING;
    }
}

static void toggle_field(struct export_dialog *dlg, enum export_field f) {
    if (f == EXF_LCD) dlg->lcd = !dlg->lcd;
    else if (f == EXF_POINTER) dlg->pointer = !dlg->pointer;
    else if (f == EXF_STREAM) dlg->stream = !dlg->stream;
    else if (f == EXF_CRT) {
        dlg->crt = !dlg->crt;
        if (dlg->crt && !dlg->classic && !dlg->studio && !dlg->wide && !dlg->lcd) dlg->classic = true;
    } else if (f == EXF_FILTER) dlg->filter = !dlg->filter;
    else if (f == EXF_CLASSIC || f == EXF_STUDIO || f == EXF_WIDE) {
        bool *view = f == EXF_CLASSIC ? &dlg->classic : f == EXF_STUDIO ? &dlg->studio : &dlg->wide;
        *view = !*view;
        if (!dlg->classic && !dlg->studio && !dlg->wide && !dlg->lcd) dlg->crt = false;
    } else if (f == EXF_AUTOPLAY) dlg->autoplay = !dlg->autoplay;
    else if (f == EXF_LOOP) dlg->loop = !dlg->loop;
    else {
        uint32_t bit = ctrl_bit(f);
        if (bit) dlg->controls ^= bit;
    }
}

void mux_export_dialog_key(struct mux *m, const struct backmux_session_item *item,
                           const unsigned char *key, size_t len) {
    struct mux_manager *g = m->manager;
    struct export_dialog *dlg = &g->export_dlg;
    if (dlg->browser.open) {
        enum folder_browser_action act = folder_browser_key(&dlg->browser, key, len);
        if (act == FB_SELECTED) {
            snprintf(dlg->dest, sizeof(dlg->dest), "%s", folder_browser_path(&dlg->browser));
            dlg->dest_cursor = strlen(dlg->dest);
            dlg->focus = EXF_DEST;
            folder_browser_close(&dlg->browser);
        } else if (act == FB_CANCELLED) {
            folder_browser_close(&dlg->browser);
        }
        return;
    }
    bool enter = len == 1 && (key[0] == '\r' || key[0] == '\n');
    bool esc = len == 1 && key[0] == 27;
    bool tab = len == 1 && key[0] == '\t';
    g->status[0] = '\0';
    bool shift_tab = len == 3 && !memcmp(key, "\033[Z", 3);
    int mod = 0;
    char arrow = mux_arrow_of(key, len, &mod, false);
    if (esc) {
        g->status[0] = '\0';
        g->export_step = g->use_chapters ? EXPORT_CHAPTERS : EXPORT_FORMAT;
        return;
    }
    struct export_layout box = mux_export_dialog_layout(m);
    if (tab || arrow == 'B') {
        dlg->focus = next_field(box, g->export_kind, dlg->focus, 1);
        return;
    }
    if (shift_tab || arrow == 'A') {
        dlg->focus = next_field(box, g->export_kind, dlg->focus, -1);
        return;
    }
    if (enter) {
        if (dlg->focus == EXF_BROWSE) {
            char dir[BACKMUX_PATH_MAX];
            folder_browser_open(&dlg->browser, resolve_dest(dlg->dest, dir, sizeof(dir)) ? dir : NULL);
        } else if (dlg->focus == EXF_CANCEL) { g->status[0] = '\0'; g->export_step = g->use_chapters ? EXPORT_CHAPTERS : EXPORT_FORMAT; }
        else trigger_save(m, item);
        return;
    }
    bool is_text = dlg->focus == EXF_FILENAME || dlg->focus == EXF_DEST ||
                   dlg->focus == EXF_SPEED || dlg->focus == EXF_FONT;
    if (!is_text) {
        if (len == 1 && key[0] == ' ') {
            if (dlg->focus == EXF_BROWSE) {
                char dir[BACKMUX_PATH_MAX];
                folder_browser_open(&dlg->browser, resolve_dest(dlg->dest, dir, sizeof(dir)) ? dir : NULL);
            } else if (dlg->focus == EXF_SAVE) trigger_save(m, item);
            else if (dlg->focus == EXF_CANCEL) { g->status[0] = '\0'; g->export_step = g->use_chapters ? EXPORT_CHAPTERS : EXPORT_FORMAT; }
            else toggle_field(dlg, dlg->focus);
        }
        return;
    }
    g->status[0] = '\0';
    if (dlg->focus == EXF_FILENAME)
        (void)mux_field_key(g->input, sizeof(g->input) - 1, &g->cursor, key, len, NULL);
    else if (dlg->focus == EXF_DEST)
        (void)mux_field_key(dlg->dest, sizeof(dlg->dest) - 1, &dlg->dest_cursor, key, len, NULL);
    else if (dlg->focus == EXF_SPEED)
        (void)mux_field_key(dlg->speed_text, sizeof(dlg->speed_text) - 1, &dlg->speed_cursor, key, len, NULL);
    else if (dlg->focus == EXF_FONT)
        (void)mux_field_key(dlg->font_text, sizeof(dlg->font_text) - 1, &dlg->font_cursor, key, len, NULL);
}

static bool hit(const struct folder_rect *r, int col, int row) {
    return r->w > 0 && r->h > 0 && row >= r->y && row < r->y + r->h && col >= r->x && col < r->x + r->w;
}

void mux_export_dialog_mouse(struct mux *m, int b, int col, int row, bool release) {
    struct mux_manager *g = m->manager;
    struct export_dialog *dlg = &g->export_dlg;
    if (dlg->browser.open) {
        enum folder_browser_action act = folder_browser_mouse(&dlg->browser, b, col, row, release);
        if (act == FB_SELECTED) {
            snprintf(dlg->dest, sizeof(dlg->dest), "%s", folder_browser_path(&dlg->browser));
            dlg->dest_cursor = strlen(dlg->dest);
            dlg->focus = EXF_DEST;
            folder_browser_close(&dlg->browser);
        } else if (act == FB_CANCELLED) {
            folder_browser_close(&dlg->browser);
        }
        m->dirty = true;
        return;
    }
    /* Button-1 press only: reject release, wheel (64), motion (32), other buttons. */
    if (release || (b & ~28) != 0) return;
    for (int i = 0; i < EXF_COUNT; i++) {
        enum export_field f = (enum export_field)i;
        if (!hit(&dlg->rects[f], col, row)) continue;
        m->dirty = true;
        if (f == EXF_FILENAME || f == EXF_DEST || f == EXF_SPEED || f == EXF_FONT) {
            dlg->focus = f;
        } else if (f == EXF_BROWSE) {
            char dir[BACKMUX_PATH_MAX];
            dlg->focus = f;
            folder_browser_open(&dlg->browser, resolve_dest(dlg->dest, dir, sizeof(dir)) ? dir : NULL);
        } else if (f == EXF_SAVE) {
            if (g->count) trigger_save(m, &g->items[g->selected]);
        } else if (f == EXF_CANCEL) {
            g->status[0] = '\0';
            g->export_step = g->use_chapters ? EXPORT_CHAPTERS : EXPORT_FORMAT;
        } else {
            toggle_field(dlg, f);
        }
        return;
    }
}

/* Keep the list across visits to Clip Selection, independent of the current row. */
void mux_chapters_open(struct mux *m, unsigned char action) {
    struct mux_manager *g = m->manager;
    if (!bm_has_feature(BM_FEAT_PLAYER)) {
        snprintf(g->status, sizeof(g->status), "HTML chapter export is not enabled in this build.");
        return;
    }
    g->status[0] = 0;
    g->editing_title = false;
    g->export_step = EXPORT_CHAPTERS;
    g->export_kind = EXPORT_HTML;
    if (action == 'l') return;
    if (g->chapter_count >= 32) {
        snprintf(g->status, sizeof(g->status), "Remove a chapter before adding another.");
        return;
    }
    struct export_chapter *c = &g->chapters[g->chapter_count];
    memset(c, 0, sizeof(*c));
    if (action == 'c') {
        char path[BACKMUX_PATH_MAX];
        FILE *file = backmux_checked_snprintf(path, sizeof(path), "%s/compositor-latest.path", m->store->base)
                         ? NULL : fopen(path, "r");
        bool found = file && fgets(c->path, sizeof(c->path), file);
        if (file) fclose(file);
        c->path[strcspn(c->path, "\r\n")] = 0;
        if (!found || !c->path[0] || access(c->path, R_OK)) {
            snprintf(g->status, sizeof(g->status), "No mux recording. Use the prefix and R to record.");
            return;
        }
    } else {
        g->export_part = recording_player_range_part(g->player, &g->export_from, &g->export_to);
        const struct backmux_session_item *sel = &g->items[g->selected];
        if (sel->machine[0]) snprintf(c->id, sizeof(c->id), "%s@%s", sel->id, sel->machine);
        else snprintf(c->id, sizeof(c->id), "%s", sel->id);
        snprintf(c->run, sizeof(c->run), "%" PRIu64, recording_player_run(g->player));
        if (g->export_part) part_text(g, c->from, c->to);
    }
    g->chapter = g->chapter_count++;
}

bool mux_chapters_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *g = m->manager;
    int i = g->chapter, n = g->chapter_count;
    struct export_chapter *list = g->chapters;
    bool enter = len == 1 && (key[0] == '\r' || key[0] == '\n');
    bool esc = len == 1 && key[0] == 27;
    if (g->editing_title) {
        if (enter || esc) {
            if (enter) memcpy(list[i].name, g->input, strlen(g->input)+1);
            g->editing_title = false;
        } else mux_field_key(g->input, sizeof(list[i].name)-1, &g->cursor, key, len, NULL);
        return false;
    }
    int mod;
    char arrow = mux_arrow_of(key, len, &mod, false);
    if (esc) {
        g->use_chapters = false;
        g->export_step = EXPORT_RANGE;
    } else if (len == 1 && key[0] == 'a') return true;
    else if (len == 1 && key[0] == 'c') mux_chapters_open(m, 'c');
    else if (!n) return false;
    else if (arrow == 'A' && i) g->chapter--;
    else if (arrow == 'B' && i+1 < n) g->chapter++;
    else if (len == 1 && (key[0] == '+' || key[0] == '-')) {
        int j = i + (key[0] == '+' ? 1 : -1);
        if (j >= 0 && j < n) {
            struct export_chapter tmp = list[i];
            list[i] = list[j];
            list[j] = tmp;
            g->chapter = j;
        }
    } else if (len == 4 && !memcmp(key, "\033[3~", 4)) {
        memmove(list+i, list+i+1, (size_t)(n-i-1)*sizeof(*list));
        if (--g->chapter_count == i && i) g->chapter--;
    } else if (len == 1 && key[0] == 'r') {
        g->editing_title = true;
        snprintf(g->input, sizeof(g->input), "%s", list[i].name);
        g->cursor = strlen(g->input);
    } else if (enter) {
        g->use_chapters = true;
        mux_export_dialog_enter_save(m);
    }
    return false;
}
