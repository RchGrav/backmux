/* Save pane positions with saved-session references or inline recipes. */
#include "mux.h"

static int layouts_dir(char *out, size_t n) {
    const char *home = backmux_console_home() ? backmux_console_home() : getenv("HOME");
    char cfg[BACKMUX_PATH_MAX];
    if (!home || backmux_settings_path(home, cfg, sizeof(cfg)) != 0) return -1;
    char *slash = strrchr(cfg, '/');
    if (!slash) return -1;
    *slash = '\0';
    return backmux_checked_snprintf(out, n, "%s/layouts", cfg);
}

static int layout_path(const char *name, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    if (!backmux_valid_alias(name) || layouts_dir(dir, sizeof(dir)) != 0) return -1;
    return backmux_checked_snprintf(out, n, "%s/%s", dir, name);
}

/* The slot: ~/.config/backmux/slot, the one layout backmux opens with. Only
 * the prefix then s (mux_slot_save) and "make it the default" write it.
 * Why a slot and not a name marked as the default: nobody should have to
 * name and create a layout before their arrangement is kept; what is on
 * screen when they press s is what they start with. */
static int slot_path(char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    if (layouts_dir(dir, sizeof(dir)) != 0) return -1;
    char *slash = strrchr(dir, '/');
    if (!slash) return -1;
    *slash = '\0';
    return backmux_mkdir_p_mode(dir, 0700) != 0 ? -1 : backmux_checked_snprintf(out, n, "%s/slot", dir);
}

static bool save_file(struct mux *m, const char *path, const char **why);
static bool load_file(struct mux *m, const char *path, const char *label, struct pane *keep, const char **why);

/* Save the screen as NAME. The slot (what backmux shell opens with) is not
 * touched. */
bool mux_layout_save(struct mux *m, const char *name, const char **why) {
    char path[BACKMUX_PATH_MAX], dir[BACKMUX_PATH_MAX];
    if (!backmux_valid_alias(name)) {
        *why = "a layout's name is letters, digits, - and _";
        return false;
    }
    if (layout_path(name, path, sizeof(path)) != 0 || layouts_dir(dir, sizeof(dir)) != 0 ||
        backmux_mkdir_p_mode(dir, 0700) != 0) {
        *why = "cannot reach ~/.config/backmux/layouts";
        return false;
    }
    if (!save_file(m, path, why)) return false;
    snprintf(m->layout_name, sizeof(m->layout_name), "%s", name);
    m->layout_changed = false;
    mux_relayout(m);
    return true;
}

/* Save the screen into the slot: it is now what backmux opens with. */
bool mux_slot_save(struct mux *m, const char **why) {
    char path[BACKMUX_PATH_MAX];
    if (slot_path(path, sizeof(path)) != 0) {
        *why = "cannot reach ~/.config/backmux";
        return false;
    }
    if (!save_file(m, path, why)) return false;
    mux_relayout(m);
    return true;
}

/* Open with the slot; false when there is none (or nothing in it is here). */
bool mux_slot_load(struct mux *m, struct pane *keep, const char **why) {
    char path[BACKMUX_PATH_MAX];
    if (slot_path(path, sizeof(path)) != 0 || !backmux_path_exists(path)) return false;
    return load_file(m, path, "the saved layout", keep, why);
}

static bool write_pane(FILE *file, const struct mux *m, const struct pane *p, int index) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], place[4];
    mux_place_address(index, place);
    if (backmux_load_record_by_id(m->store->record_dir, p->id, &r, path, sizeof(path)) != 0) return false;
    bool written;
    if (r.saved) {
        written = fprintf(file, "session %s %s %s\n", place, r.id, p->name) >= 0;
    } else {
        char *recipe = backmux_render_layout_recipe(&r);
        written = recipe && fprintf(file, "recipe %s %s\n", place, recipe) >= 0;
        free(recipe);
    }
    backmux_free_run_record(&r);
    return written;
}

static bool save_file(struct mux *m, const char *path, const char **why) {
    bool save_view = m->sort || m->arr != ARR_BASE;
    struct pane *const *panes = save_view ? m->shown : m->base;
    for (int i = 0; i < MUX_SLOTS; i++)
        if (panes[i] && backmux_refresh_terminal(m->store->record_dir, panes[i]->id) != 0) {
            *why = "a member's terminal state could not be written";
            return false;
        }

    char *text = NULL;
    size_t size = 0;
    FILE *file = open_memstream(&text, &size);
    if (!file) {
        *why = "could not prepare the layout";
        return false;
    }
    fprintf(file, "# Backmux layout 3\nview %d %d\n", m->vx, m->vy);
    /* the windows set to H (zone * 9 + window); every other window is V */
    const char *lead = "wide";
    for (int w = 0; w < MUX_WINDOWS; w++)
        if (m->wide[w] && mux_window_residents(panes, w)) {
            fprintf(file, "%s %d", lead, w);
            lead = "";
        }
    if (!*lead) fprintf(file, "\n");

    int lock = backmux_store_lock(m->store->record_dir);
    bool written = lock >= 0;
    for (int rank = 0; rank < MUX_SLOTS && written; rank++) {
        int slot = mux_rank_slot(rank);
        if (panes[slot]) written = write_pane(file, m, panes[slot], slot);
    }
    if (fclose(file) != 0) written = false;
    written = written && size <= MAX_LAYOUT_BYTES && mux_write_small(path, text, size);
    free(text);
    backmux_store_unlock(lock);
    if (!written) {
        *why = "could not capture every pane and write the layout";
        return false;
    }
    if (save_view) {
        memcpy(m->base, m->shown, sizeof(m->base));
        m->sort = false;
        m->arr = ARR_BASE;
    }
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i]) m->base[i]->saved = i;
    return true;
}

/* Load NAME onto the screen. The slot (what backmux shell opens with) is
 * not touched. */
bool mux_layout_load(struct mux *m, const char *name, struct pane *keep, const char **why) {
    char path[BACKMUX_PATH_MAX];
    if (layout_path(name, path, sizeof(path)) != 0) {
        *why = "no such layout";
        return false;
    }
    if (!load_file(m, path, name, keep, why)) return false;
    snprintf(m->layout_name, sizeof(m->layout_name), "%s", name);
    m->layout_changed = false;
    m->dirty = true;
    return true;
}

static void member_failed(char *failures, size_t cap, const char *name, const char *reason) {
    size_t used = strlen(failures);
    if (used < cap)
        snprintf(failures + used, cap - used, "%s%.64s (%s)", used ? ", " : "", name, reason);
}

static bool replace_layout(struct mux *m, const char *path, const char *original, const char *text, size_t size) {
    int lock = backmux_store_lock(m->store->record_dir);
    if (lock < 0) return false;
    char *current = NULL;
    bool written = backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &current, NULL) == 0 &&
                   !strcmp(current, original) && mux_write_small(path, text, size);
    free(current);
    backmux_store_unlock(lock);
    return written;
}

/* Keep the legacy data when it contains a launch recipe. A saved session
 * removed from the process store must not come back from an old copy. */
static bool legacy_recipe(struct mux *m, const char *id, const struct backmux_run_record *live,
                          char **recipe, bool *gone) {
    struct backmux_run_record stored;
    if (backmux_load_layout_member(m->store, id, &stored) == 0) {
        *gone = stored.saved;
        if (!*gone) *recipe = backmux_render_layout_recipe(&stored);
        backmux_free_run_record(&stored);
    } else if (live) {
        *recipe = backmux_render_layout_recipe(live);
    }
    return *recipe || *gone;
}

static bool session_missing(const struct mux *m, const char *id) {
    struct stat st;
    char path[BACKMUX_PATH_MAX];
    return backmux_checked_snprintf(path, sizeof(path), "%s/%s.json", m->store->record_dir, id) == 0 &&
           lstat(path, &st) != 0 && errno == ENOENT;
}

struct layout_load {
    struct pane *placed[MUX_SLOTS];
    bool typed;
    bool wide[MUX_WINDOWS];
    int vx, vy, got, relocated, relaunched, attached, detached, fresh, cleared, failed;
    char failures[3600];
};

/* Return false for a removed saved session entry so the caller can omit it. */
static bool load_line(struct mux *m, struct layout_load *load, char *line, bool keep) {
    char place[8], id[ID_STR_LEN + 2], name[ALIAS_MAX_LEN + 2] = "";
    if (!strcmp(line, "# Backmux layout 3")) { load->typed = true; return true; }
    if (!strncmp(line, "wide ", 5)) { /* the windows set to H */
        for (char *at = line + 5, *end; *at; at = end) {
            long w = strtol(at, &end, 10);
            if (end == at) break;
            if (w >= 0 && w < MUX_WINDOWS) load->wide[w] = true;
        }
        return true;
    }
    /* "lines" held divider positions that Resize mode set; layouts saved
     * then still load, and the line is ignored. */
    if (sscanf(line, "view %d %d", &load->vx, &load->vy) == 2 || !strncmp(line, "lines ", 6)) return true;
    int offset = 0;
    bool inline_recipe = sscanf(line, "recipe %7s %n", place, &offset) == 1 && offset > 0;
    bool legacy = false;
    if (!inline_recipe && sscanf(line, "session %7s " ID_SCAN " %64s", place, id, name) < 2) {
        legacy = sscanf(line, "pane %7s " ID_SCAN " %64s", place, id, name) >= 2;
        if (!legacy) return true;
    }

    char *recipe = NULL;
    int slot = mux_parse_address(place);
    const char *label = inline_recipe ? place : name[0] ? name : id;
    const char *problem = NULL;
    struct pane *p = NULL;
    if (slot < 0 || load->placed[slot] || (!inline_recipe && !backmux_valid_id(id))) {
        problem = "invalid pane entry";
    } else if (!inline_recipe) {
        struct backmux_run_record r;
        char record[BACKMUX_PATH_MAX];
        bool exists = backmux_load_record_by_id(m->store->record_dir, id, &r, record, sizeof(record)) == 0;
        bool gone = false;
        if (legacy && !(exists && r.saved)) {
            if (!legacy_recipe(m, id, exists ? &r : NULL, &recipe, &gone)) problem = "launch recipe unavailable";
        } else if ((exists && !r.saved) || (!exists && session_missing(m, id))) {
            gone = true;
        } else if (!exists) {
            problem = "process record unavailable";
        } else if (load->got >= MUX_MAX_PANES - keep) {
            problem = "more than 96 panes";
        } else {
            for (int i = 0; i < MUX_SLOTS; i++)
                if (load->placed[i] && !strcmp(load->placed[i]->id, id)) problem = "duplicate session";
            if (!problem)
                p = mux_layout_open_session(m, &r, name, slot, &load->relocated, &load->relaunched,
                                            &load->attached, &problem);
        }
        if (exists) backmux_free_run_record(&r);
        if (gone) {
            load->cleared++;
            return false;
        }
    }
    if (!problem && (inline_recipe || recipe)) {
        if (load->got >= MUX_MAX_PANES - keep) problem = "more than 96 panes";
        else p = mux_layout_launch(m, inline_recipe ? line + offset : recipe, &problem);
        if (p) load->fresh++;
    }
    free(recipe);
    if (problem) {
        member_failed(load->failures, sizeof(load->failures), label, problem);
        load->failed++;
    } else if (p) {
        load->placed[slot] = p;
        load->got++;
    }
    return true;
}

/* The workspace's own shell can join the layout after its panes load. */
static bool load_file(struct mux *m, const char *path, const char *name, struct pane *keep, const char **why) {
    m->layout_result[0] = 0;
    m->layout_partial = false;
    char *text = NULL;
    if (backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &text, NULL) != 0) {
        snprintf(m->layout_result, sizeof(m->layout_result), "Could not read layout %s.", name);
        *why = m->layout_result;
        return false;
    }
    char *edit = strdup(text);
    if (!edit) {
        free(text);
        *why = "could not read the pane entries";
        return false;
    }
    struct layout_load load = {0};
    char *unread = edit, *write = edit;
    while (unread && *unread) {
        char *line = strsep(&unread, "\n");
        if (load_line(m, &load, line, keep != NULL)) {
            size_t len = strlen(line);
            memmove(write, line, len);
            write += len;
            if (unread) *write++ = '\n';
        }
    }
    if (load.cleared && !replace_layout(m, path, text, edit, (size_t)(write - edit))) {
        member_failed(load.failures, sizeof(load.failures), name, "could not clear removed sessions from the layout");
        load.failed++;
    }
    free(edit);
    free(text);
    if (!load.got && !load.cleared && (!load.typed || load.failed)) {
        snprintf(m->layout_result, sizeof(m->layout_result), "Could not load layout %s. %s", name, load.failures);
        *why = m->layout_result;
        return false;
    }
    /* what is here and not in the layout lets go (its process runs on) */
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        bool in = false;
        for (int k = 0; k < MUX_SLOTS && p && !in; k++) in = load.placed[k] == p;
        if (!p || in || p == keep) continue;
        (void)mux_pane_frame(p, CONSOLE_FRAME_DETACH, NULL, 0);
        load.detached++;
        mux_pane_forget(m, p);
        mux_pane_free(p);
    }
    bool keep_placed = false;
    for (int k = 0; k < MUX_SLOTS && keep; k++) keep_placed = keep_placed || load.placed[k] == keep;
    memcpy(m->base, load.placed, sizeof(m->base));
    /* loaded: these homes are where the panes belong (mux_base_step) */
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i]) m->base[i]->saved = i;
    m->sort = false;
    m->arr = ARR_BASE;
    memcpy(m->wide, load.wide, sizeof(m->wide));
    m->vx = load.vx, m->vy = load.vy;
    mux_view_clamp(&m->vx, &m->vy); /* inside one zone */
    if (keep && !keep_placed) (void)mux_base_add(m, keep); /* the shell joins the layout */
    mux_settle(m);
    m->layout_partial = load.failed != 0;
    snprintf(m->layout_result, sizeof(m->layout_result),
             "Loaded layout %s%s. Relocated %d, relaunched %d, attached %d, detached %d. New %d, cleared %d, failed %d.%s%s",
             name, load.failed ? " with missing panes" : "", load.relocated, load.relaunched, load.attached, load.detached,
             load.fresh, load.cleared, load.failed, load.failed ? " " : "", load.failures);
    return true;
}

/* ---- the saved layouts, for the Record Manager (mux_manager_layouts.c) ---- */

static int by_name(const void *a, const void *b) {
    return strcmp((const char *)a, (const char *)b);
}

/* Reads the saved layouts' names, sorted, and which one backmux shell
 * opens with: the one the config names (layout default NAME), while the
 * slot still holds it or there is no slot. Why the check: the prefix then s
 * writes the slot and leaves the name, which then no longer opens. */
void mux_layouts_read(struct mux *m) {
    char dir[BACKMUX_PATH_MAX], slot[BACKMUX_PATH_MAX], named[BACKMUX_PATH_MAX];
    m->nlay = 0;
    const char *home = backmux_console_home() ? backmux_console_home() : getenv("HOME");
    if (!home || backmux_settings_get(home, "layout", m->lay_default, sizeof(m->lay_default)) != 0) m->lay_default[0] = '\0';
    if (m->lay_default[0] && slot_path(slot, sizeof(slot)) == 0 && backmux_path_exists(slot) &&
        (layout_path(m->lay_default, named, sizeof(named)) != 0 || !backmux_same_owned_files(slot, named, MAX_LAYOUT_BYTES)))
        m->lay_default[0] = '\0';
    if (layouts_dir(dir, sizeof(dir)) != 0) return;
    DIR *d = opendir(dir);
    struct dirent *e;
    while (d && (e = readdir(d)) && m->nlay < MUX_LAYOUT_MAX)
        if (backmux_valid_alias(e->d_name)) snprintf(m->lay_names[m->nlay++], sizeof(m->lay_names[0]), "%.*s", ALIAS_MAX_LEN, e->d_name);
    if (d) closedir(d);
    qsort(m->lay_names, (size_t)m->nlay, sizeof(m->lay_names[0]), by_name);
}

/* Makes a saved layout the one backmux shell opens with. */
bool mux_layout_make_default(const char *name) {
    const char *home = backmux_console_home() ? backmux_console_home() : getenv("HOME");
    char from[BACKMUX_PATH_MAX], slot[BACKMUX_PATH_MAX], *text = NULL;
    size_t tlen = 0;
    bool copied = layout_path(name, from, sizeof(from)) == 0 && slot_path(slot, sizeof(slot)) == 0 &&
                  backmux_read_owned_file_capped(from, MAX_LAYOUT_BYTES, &text, &tlen) == 0 && mux_write_small(slot, text, tlen);
    free(text);
    return copied && home && backmux_settings_put(home, "layout", name) == 0;
}

/* ---- requests from the command line (backmux swap, backmux layout) ------- */

/* chat/mux.<pid>.ask holds one request - "swap A B", "layout save NAME",
 * "layout load NAME" - and the answer goes in chat/mux.<pid>.result. */
void mux_serve_requests(struct mux *m) {
    char req_path[BACKMUX_PATH_MAX], req[256];
    if (backmux_checked_snprintf(req_path, sizeof(req_path) - 8, "%s/chat/mux.%d.ask", m->store->base, (int)getpid()) != 0 ||
        !mux_read_small(req_path, req, sizeof(req)))
        return;
    unlink(req_path);
    char verb[16] = "", a[96] = "", b[96] = "", why2[4096] = "Invalid workspace request";
    const char *why = NULL;
    int ok = -1;
    if (sscanf(req, "%15s %95s %95s", verb, a, b) >= 2) {
        if (!strcmp(verb, "swap") && b[0]) {
            /* a place, a name or an id (mux_find.c); the second may be free */
            int sa = -1, sb = -1;
            const char *wa = NULL, *wb = NULL, *wsend = NULL;
            struct pane *pa = mux_find(m, a, &sa, &wa);
            (void)mux_find(m, b, &sb, &wb);
            if (!pa) snprintf(why2, sizeof(why2), "%s", wa ? wa : "no pane there");
            else if (sb < 0) snprintf(why2, sizeof(why2), "%s", wb ? wb : "no such pane or quad");
            else if ((wsend = mux_base_send(m, pa, sb)) != NULL) snprintf(why2, sizeof(why2), "%s", wsend);
            else {
                mux_relayout(m);
                mux_focus_in_view(m);
                ok = 0;
            }
        } else if (!strcmp(verb, "layout") && b[0] && (!strcmp(a, "save") || !strcmp(a, "load"))) {
            bool done = !strcmp(a, "save") ? mux_layout_save(m, b, &why) : mux_layout_load(m, b, NULL, &why);
            if (done) {
                if (!strcmp(a, "save")) snprintf(why2, sizeof(why2), "Saved layout %s. %d panes.", b, mux_pane_total(m));
                else snprintf(why2, sizeof(why2), "%s", m->layout_result);
                ok = !strcmp(a, "load") && m->layout_partial ? -1 : 0;
            } else snprintf(why2, sizeof(why2), "%s", why ? why : "Layout operation failed.");
        }
    }
    if (ok != 0) mux_notice(m, "%s: %s", verb[0] ? verb : "request", why2);
    char res_path[BACKMUX_PATH_MAX], res[4120];
    int rl = snprintf(res, sizeof(res), "%s%s\n", ok == 0 ? "ok " : "error ",
                      ok == 0 && strcmp(verb, "layout") ? "" : why2);
    if (backmux_checked_snprintf(res_path, sizeof(res_path) - 8, "%s/chat/mux.%d.result", m->store->base, (int)getpid()) == 0)
        mux_write_small(res_path, res, (size_t)rl);
}
