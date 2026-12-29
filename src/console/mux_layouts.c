/* console/mux_layouts.c - layouts: one zone's panes, saved by name under
 * ~/.config/backmux/layouts/NAME and loaded into the zone in view (or the
 * zone one autoloads into); and the requests from backmux layout and
 * backmux swap.
 *
 * The file, format 7:
 *   # Backmux layout 7
 *   view X Y W H      the view's top-left place in the zone (0-5 each),
 *                     and its size: W by H quads (1-6 each)
 *   wide 1 5          the windows set to H (1-9 in the zone)
 *   split X Y W H cols C.. rows R..
 *                     a view whose dividers were moved: its top-left place,
 *                     its size, and its ratios in thousandths, a column's
 *                     each and a row's each (mux_split.c); a view with no
 *                     line has even ratios
 *   pane 1A NAME ID   a pane: window, quad, its name, and its process's ID;
 *                     saving the layout saves each pane's launch record
 *                     (backmux save), so the store keeps it
 *   record ID JSON    the whole record of a process that is not saved (one
 *                     whose save failed, or unsaved since), launch recipe
 *                     and ID, on one line (store/layout_records.c)
 *   pane 1A NAME      a pane with no ID: the process of that name, else a
 *                     new shell of that name
 *   from 1A MACHINE NAME [ID]
 *                     the pane showed a linked machine's process when it
 *                     was saved: its name there, and its ID there when it
 *                     is saved there (section 8, rule 12)
 * Why IDs: a load takes the running process of each ID and never starts a
 * second copy of it (mux_layout_member.c); a process whose record is gone
 * starts again under its ID from the layout's record line. A
 * linked machine's layouts come in its list (link_lists.h), and a load of
 * one takes its running terminals. */
#include "mux.h"
#include "bus.h"
#include "mux_share.h"
#include "backmux/app.h"
#include "link_lists.h"

static const char *home_dir(void) {
    return backmux_console_home();
}

static int layouts_dir(char *out, size_t n) {
    return home_dir() ? backmux_layouts_dir(home_dir(), out, n) : -1;
}

static int layout_path(const char *name, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    if (!backmux_valid_alias(name) || layouts_dir(dir, sizeof(dir)) != 0) return -1;
    return backmux_checked_snprintf(out, n, "%s/%s", dir, name);
}

static int zone_place(int z, int r) {
    return mux_rank_slot(z * 36 + r);
}

static int zone_of_place(int s) {
    return s / MUX_MAP / MUX_ZONE * 3 + s % MUX_MAP / MUX_ZONE;
}

/* A print of zone z: the name in each place and each window's H or V. */
static uint64_t zone_print(const struct mux *m, int z) {
    uint64_t h = 1469598103934665603ull;
    for (int r = 0; r < 36; r++) {
        const struct pane *p = m->base[zone_place(z, r)];
        for (const char *s = p ? p->name : "";; s++) {
            h = (h ^ (unsigned char)*s) * 1099511628211ull;
            if (!*s) break;
        }
    }
    for (int w = 0; w < MUX_MAX_WINDOWS; w++) h = (h ^ (uint64_t)(m->wide[z * 9 + w] + 2)) * 1099511628211ull;
    return h;
}

bool mux_layout_changed(const struct mux *m, int z) {
    return z >= 0 && z < MUX_ZONES && m->zone_layout[z][0] && zone_print(m, z) != m->zone_print[z];
}

/* Ctrl-Space s and change tracking use the layout in the live zone.
 * Only an explicit default controls startup. */
static void mark_zone(struct mux *m, int z, const char *name) {
    if (name != m->zone_layout[z]) snprintf(m->zone_layout[z], sizeof(m->zone_layout[z]), "%s", name);
    m->zone_print[z] = zone_print(m, z);
    if (!m->dry) mux_layouts_read(m);
}

/* ---- save ------------------------------------------------------------------- */

struct saved_there {
    const char *id, *machine;
    bool saved;
};

static bool saved_row(const struct link_row *row, void *v) {
    struct saved_there *s = v;
    if (strcmp(row->id, s->id) != 0 || strcmp(row->machine, s->machine) != 0) return false;
    s->saved = row->saved;
    return true;
}

/* A pane of a linked machine's process is this machine's own pane of that
 * name, which the load takes or starts here, and a "from" line. A pane of
 * this machine's process has its launch record saved as it is now (what
 * runs in it, its folder), as backmux save does; one that could not be
 * saved goes in with its whole record. */
static void write_pane(FILE *file, const struct mux *m, const struct pane *p, int slot) {
    char place[4], path[BACKMUX_PATH_MAX];
    struct backmux_run_record r;
    mux_place_address(slot, place);
    if (p->machine[0]) {
        struct saved_there s = {p->id, p->machine, false};
        link_lists_each(m->store, home_dir(), saved_row, &s);
        fprintf(file, "pane %s %s\nfrom %s %s %s%s%s\n", place + 1, p->name, place + 1, p->machine, p->name,
                s.saved ? " " : "", s.saved ? p->id : "");
        return;
    }
    if (p->id[0]) (void)mux_edit_pane(m, p, NULL, NULL, 0);
    bool record = p->id[0] && backmux_load_record_by_id(m->store->record_dir, p->id, &r, path, sizeof(path)) == 0;
    fprintf(file, "pane %s %s%s%s\n", place + 1, p->name, record ? " " : "", record ? r.id : "");
    char *json = record && !r.saved ? backmux_record_json_line(m->store->record_dir, r.id) : NULL;
    if (json) fprintf(file, "record %s %s\n", r.id, json);
    free(json);
    if (record) backmux_free_run_record(&r);
}

bool mux_layout_save(struct mux *m, const char *name, const char **why) {
    return mux_layout_save_zone(m, name, mux_view_zone(m), why);
}

bool mux_layout_save_zone(struct mux *m, const char *name, int z, const char **why) {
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
    int panes = 0;
    struct pane *const *g = m->base;
    char *text = NULL;
    size_t size = 0;
    FILE *file = open_memstream(&text, &size);
    if (!file) {
        *why = "could not prepare the layout";
        return false;
    }
    int vw, vh;
    mux_view_wanted(m, &vw, &vh);
    int x = m->vx % MUX_ZONE, y = m->vy % MUX_ZONE;
    if (z != mux_view_zone(m)) {
        struct bm_zone_window w = bm_zone_window(m->windows, z);
        if (w.width) x = w.x, y = w.y, vw = w.width, vh = w.height;
    }
    if (m->layouts.number[z]) {
        const struct bm_layout_slot *zero = &m->layouts.zero[z];
        x = zero->x, y = zero->y, vw = zero->w, vh = zero->h;
    }
    fprintf(file, "# Backmux layout 7\nview %d %d %d %d\n", x, y, vw, vh);
    const char *lead = "wide";
    for (int w = 0; w < MUX_MAX_WINDOWS; w++)
        if (m->wide[z * 9 + w] && mux_window_residents(g, z * 9 + w)) {
            fprintf(file, "%s %d", lead, w + 1);
            lead = "";
        }
    if (!*lead) fprintf(file, "\n");
    mux_split_write(m, z, file);
    for (int r = 0; r < 36; r++) {
        const struct pane *p = g[zone_place(z, r)];
        if (p && backmux_valid_alias(p->name)) write_pane(file, m, p, zone_place(z, r)), panes++;
    }
    bool written = fclose(file) == 0 && panes && size <= MAX_LAYOUT_BYTES && mux_write_small(path, text, size);
    free(text);
    if (!written) {
        *why = panes ? "could not write the layout" : "this zone has no panes to save";
        return false;
    }
    for (int r = 0; r < 36; r++)
        if (m->base[zone_place(z, r)]) m->base[zone_place(z, r)]->saved = zone_place(z, r);
    mux_relayout(m);
    mark_zone(m, z, name);
    return true;
}

/* ---- load ------------------------------------------------------------------- */

struct layout_file {
    struct mux_lay_pane pane[36];
    bool listed[36], wide[MUX_MAX_WINDOWS];
    int vx, vy, vw, vh, n;
    struct mux_splits splits; /* its views' divider ratios */
};

/* False when the file is not a layout this backmux reads. */
static bool read_layout(char *text, struct layout_file *f) {
    memset(f, 0, sizeof(*f));
    char *line = strsep(&text, "\n");
    if (!line || strcmp(line, "# Backmux layout 7") != 0) return false;
    while ((line = strsep(&text, "\n")) != NULL) {
        char place[4], name[ALIAS_MAX_LEN + 2], id[ID_STR_LEN + 2] = "";
        if (sscanf(line, "view %d %d %d %d", &f->vx, &f->vy, &f->vw, &f->vh) >= 2 || mux_split_read(line, &f->splits, f->wide)) continue;
        if (!strncmp(line, "wide ", 5)) {
            for (char *at = line + 5, *end; *at; at = end) {
                long w = strtol(at, &end, 10);
                if (end == at) break;
                if (w >= 1 && w <= MUX_MAX_WINDOWS) f->wide[w - 1] = true;
            }
            continue;
        }
        if (sscanf(line, "pane %3s %65s %13s", place, name, id) < 2 || strlen(place) != 2 || place[0] < '1' ||
            place[0] > '9' || place[1] < 'A' || place[1] > 'D' || !backmux_valid_alias(name) || (id[0] && !backmux_valid_id(id)))
            continue;
        int r = (place[0] - '1') * 4 + (place[1] - 'A');
        if (f->listed[r]) continue;
        f->listed[r] = true;
        snprintf(f->pane[r].name, sizeof(f->pane[r].name), "%.*s", ALIAS_MAX_LEN, name);
        snprintf(f->pane[r].id, sizeof(f->pane[r].id), "%.*s", ID_STR_LEN - 1, id);
        f->n++;
    }
    return true;
}

static void failed(char *failures, size_t cap, const char *name, const char *reason) {
    size_t used = strlen(failures);
    if (used < cap) snprintf(failures + used, cap - used, "%s%.64s (%s)", used ? ", " : "", name, reason);
}

/* A pane of zone z that the layout leaves out lets go; its process runs on. */
static void let_go(struct mux *m, int slot) {
    struct pane *p = m->base[slot];
    m->base[slot] = NULL;
    if (p->rfd >= 0) (void)mux_pane_frame(p, CONSOLE_FRAME_DETACH, NULL, 0);
    if (m->copying.pane == p) mux_copy_cancel(m);
    if (m->pn.drag.pane == p) m->pn.drag.on = false, m->pn.drag.pane = NULL;
    mux_pane_forget(m, p);
    mux_pane_free(p);
}

bool mux_layout_load(struct mux *m, const char *machine, const char *name, int z, struct pane *keep, const char **why) {
    if (z < 0) z = mux_view_zone(m);
    m->layout_result[0] = '\0';
    m->layout_partial = false;
    char path[BACKMUX_PATH_MAX], *text = NULL, label[BACKMUX_AT_MACHINE_MAX];
    struct layout_file f;
    snprintf(label, sizeof(label), "%.64s%s%.64s", name, machine ? "@" : "", machine ? machine : "");
    bool got = machine ? link_lists_layout(m->store, home_dir(), machine, name, &text) == 0
                       : layout_path(name, path, sizeof(path)) == 0 &&
                             backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &text, NULL) == 0;
    if (!got) {
        snprintf(m->layout_result, sizeof(m->layout_result), "No layout %s.", label);
        *why = m->layout_result;
        return false;
    }
    bool readable = read_layout(text, &f);
    free(text);
    if (!readable || !f.n) {
        mux_split_clear(&f.splits);
        snprintf(m->layout_result, sizeof(m->layout_result), readable ? "Layout %s has no panes." :
                 "%s is not a layout file: backmux layout rm deletes it.", label);
        *why = m->layout_result;
        return false;
    }
    char cwd[BACKMUX_PATH_MAX], failures[3600] = "";
    mux_active_cwd(m, cwd, sizeof(cwd));
    struct pane *placed[36] = {0};
    if (m->layouts.number[z]) {
        if (z == mux_view_zone(m)) mux_slot_select(m, 0);
        else m->layouts.number[z] = 0;
    }
    int done[4] = {0}, nfailed = 0, detached = 0, others = 0;
    for (int s = 0; s < MUX_SLOTS; s++) others += m->base[s] && zone_of_place(s) != z;
    for (int r = 0, got = 0; r < 36; r++) {
        if (!f.listed[r]) continue;
        const char *problem = NULL;
        int how = LAY_NEW;
        struct pane *p = others + got < MUX_MAX_PANES ? mux_layout_member(m, machine, name, z, &f.pane[r], cwd, &how, &problem)
                                                      : NULL;
        if (!p && !problem) problem = "more than 96 panes";
        for (int k = 0; k < 36 && p; k++)
            if (placed[k] == p) p = NULL, problem = "listed twice";
        if (!p) {
            failed(failures, sizeof(failures), f.pane[r].name, problem);
            nfailed++;
            continue;
        }
        int from = mux_base_slot(m, p);
        if (from >= 0) {
            others -= zone_of_place(from) != z;
            m->base[from] = NULL;
        }
        placed[r] = p;
        done[how]++;
        got++;
    }
    int keep_at = keep ? mux_base_slot(m, keep) : -1;
    if (keep_at >= 0) m->base[keep_at] = NULL;
    for (int r = 0; r < 36; r++)
        if (m->base[zone_place(z, r)]) let_go(m, zone_place(z, r)), detached++;
    bool keep_placed = false;
    for (int r = 0; r < 36; r++) {
        m->base[zone_place(z, r)] = placed[r];
        if (placed[r]) placed[r]->saved = zone_place(z, r);
        keep_placed = keep_placed || (keep && placed[r] == keep);
    }
    for (int w = 0; w < MUX_MAX_WINDOWS; w++) m->wide[z * 9 + w] = f.wide[w];
    mux_split_clear(&m->splits[z]);
    m->splits[z] = f.splits;
    if (z == mux_view_zone(m)) {
        m->grid = false;
        if (f.vw >= 1 && f.vw <= MUX_ZONE && f.vh >= 1 && f.vh <= MUX_ZONE) m->vw_want = f.vw, m->vh_want = f.vh;
        mux_view_size_fit(m);
        int x = f.vx < 0 ? 0 : f.vx >= MUX_ZONE ? MUX_ZONE - 1 : f.vx; /* within the zone, whatever the file says */
        int y = f.vy < 0 ? 0 : f.vy >= MUX_ZONE ? MUX_ZONE - 1 : f.vy;
        m->vx = (z % 3) * MUX_ZONE + x, m->vy = (z / 3) * MUX_ZONE + y;
        mux_view_clamp(m, &m->vx, &m->vy);
    }
    if (z != mux_view_zone(m) && f.vw && f.vh) {
        struct bm_zone_window window = {.x = f.vx, .y = f.vy, .width = f.vw, .height = f.vh, .pid = (int)getpid()};
        bm_zone_remember(m->windows, z, window);
    }
    if (keep && !keep_placed && keep_at >= 0) (void)mux_base_add(m, keep); /* the terminal's shell joins the layout */
    mux_settle(m);
    m->dirty = true;
    mark_zone(m, z, label);
    m->layout_partial = nfailed != 0;
    snprintf(m->layout_result, sizeof(m->layout_result),
             "Loaded layout %s into zone %d%s. Taken %d, attached %d, started %d, new %d, detached %d, failed %d.%s%s",
             label, z + 1, nfailed ? " with missing panes" : "", done[LAY_TAKEN], done[LAY_ATTACHED], done[LAY_STARTED],
             done[LAY_NEW], detached, nfailed, nfailed ? " " : "", failures);
    return true;
}

/* Only the first terminal loads the configured defaults. */
void mux_layout_autoload(struct mux *m, struct pane *first) {
    const char *home = backmux_console_home();
    int here = mux_view_zone(m);
    for (int z = 0; home && z < MUX_ZONES; z++) {
        char name[ALIAS_MAX_LEN + 1];
        const char *why = NULL;
        if (backmux_autoload_get(home, z + 1, name, sizeof(name)) != 0) continue;
        if (!mux_layout_load(m, NULL, name, z, z == here ? first : NULL, &why)) mux_notice(m, "%s", why ? why : "cannot load the layout");
        else if (m->layout_partial) mux_notice(m, "%s", m->layout_result);
    }
}

/* ---- the saved layouts, for the Record Manager (mux_manager_layouts.c) ---- */

static int by_name(const void *a, const void *b) {
    return strcmp((const char *)a, (const char *)b);
}

void mux_layouts_read(struct mux *m) {
    char dir[BACKMUX_PATH_MAX];
    m->nlay = 0;
    const char *home = home_dir();
    for (int z = 0; z < MUX_ZONES; z++)
        if (!home || backmux_autoload_get(home, z + 1, m->lay_autoload[z], sizeof(m->lay_autoload[z])) != 0)
            m->lay_autoload[z][0] = '\0';
    if (layouts_dir(dir, sizeof(dir)) != 0) return;
    DIR *d = opendir(dir);
    struct dirent *e;
    while (d && (e = readdir(d)) && m->nlay < MUX_LAYOUT_MAX)
        if (backmux_valid_alias(e->d_name)) snprintf(m->lay_names[m->nlay++], sizeof(m->lay_names[0]), "%.*s", ALIAS_MAX_LEN, e->d_name);
    if (d) closedir(d);
    qsort(m->lay_names, (size_t)m->nlay, sizeof(m->lay_names[0]), by_name);
}

int mux_layout_autoload_zone(const struct mux *m, const char *name) {
    for (int z = 0; z < MUX_ZONES; z++)
        if (!strcmp(m->lay_autoload[z], name)) return z + 1;
    return 0;
}

/* ---- requests from the command line (backmux swap, backmux layout) ------- */

/* chat/mux.<pid>.ask holds one request - "swap A B", "layout save NAME",
 * "layout load NAME[@MACHINE]", "open ID FROM [MACHINE NAME]" (mux_open.c) - and the
 * answer goes in chat/mux.<pid>.result. */
void mux_serve_requests(struct mux *m, int *requested_zone) {
    char req_path[BACKMUX_PATH_MAX], claimed[BACKMUX_PATH_MAX + 8], req[4096];
    if (backmux_checked_snprintf(req_path, sizeof(req_path), "%s/chat/mux.%d.ask", m->store->base, (int)getpid()) ||
        backmux_checked_snprintf(claimed, sizeof(claimed), "%s.claim", req_path) || rename(req_path, claimed)) return;
    size_t len = mux_read_small(claimed, req, sizeof(req));
    unlink(claimed);
    if (!len) return;
    /* The request file may have appeared after the last batch of bus
     * events. Apply queued assignments before taking the snapshot. */
    bus_receive_pending(m->bus);
    mux_share_sync(m);
    /* A rename can commit before this request, even when the status bar
     * is hidden. Resolve both names against the same refreshed map. */
    if (!strncmp(req, "workspace ", 10) || !strncmp(req, "swap ", 5) || !strncmp(req, "layout save ", 12)) {
        for (int i = 0; i < MUX_SLOTS; i++) {
            struct pane *p = m->base[i];
            if (p && !p->machine[0]) mux_pane_identify(m, p);
        }
    }
    if (!strncmp(req, "workspace ", 10)) {
        *requested_zone = bm_workspace_request(m, m->workspace_started, req + 10);
        return;
    }
    char verb[16] = "", a[96] = "", b[160] = "", why2[4096] = "Invalid terminal request";
    const char *why = NULL;
    int ok = -1;
    if (sscanf(req, "%15s %95s %159s", verb, a, b) >= 2) {
        if (!strcmp(verb, "view") && b[0]) {
            ok = mux_control(m, a, b, why2, sizeof(why2));
            if (ok == 1) return; /* Reply after drawing the last frame. */
        } else if (!strcmp(verb, "swap") && b[0]) {
            /* a place, a name or an id (mux_find.c); the second may be free */
            int sa = -1, sb = -1;
            const char *wa = NULL, *wb = NULL, *wsend = NULL;
            struct pane *pa = mux_find(m, a, &sa, &wa);
            (void)mux_find(m, b, &sb, &wb);
            if (!pa) snprintf(why2, sizeof(why2), "%s", wa ? wa : "no pane there");
            else if (sb < 0) snprintf(why2, sizeof(why2), "%s", wb ? wb : "no such process or subquad");
            else if ((wsend = mux_base_send(m, pa, sb)) != NULL) snprintf(why2, sizeof(why2), "%s", wsend);
            else {
                mux_move_layout(m);
                mux_focus_in_view(m);
                ok = 0;
            }
        } else if (!strcmp(verb, "open")) {
            char machine[ALIAS_MAX_LEN + 1] = "", name[ALIAS_MAX_LEN + 1] = "";
            (void)sscanf(req, "%*s %*s %*s %64s %64s", machine, name);
            ok = mux_open_request(m, a, b, false, machine[0] ? machine : NULL, name, why2, sizeof(why2));
        } else if (!strcmp(verb, "layout") && b[0] && (!strcmp(a, "save") || !strcmp(a, "load"))) {
            bool save = !strcmp(a, "save");
            char *at = save ? NULL : strchr(b, '@'); /* NAME@MACHINE: a linked machine's */
            if (at) *at++ = '\0';
            bool done = save ? mux_layout_save(m, b, &why) : mux_layout_load(m, at, b, -1, NULL, &why);
            if (done) {
                if (save) snprintf(why2, sizeof(why2), "Saved zone %d as layout %s.", mux_view_zone(m) + 1, b);
                else snprintf(why2, sizeof(why2), "%s", m->layout_result);
                ok = !save && m->layout_partial ? -1 : 0;
            } else snprintf(why2, sizeof(why2), "%s", why ? why : "Layout operation failed.");
        }
    }
    if (ok != 0) mux_notice(m, "%s: %s", verb[0] ? verb : "request", why2);
    mux_answer(m, ok, ok == 0 && strcmp(verb, "layout") ? "" : why2);
}

void mux_answer(struct mux *m, int ok, const char *why) {
    mux_advertise(m);
    char res_path[BACKMUX_PATH_MAX];
    size_t capacity = strlen(why) + 10;
    char *res = malloc(capacity);
    if (!res) return;
    int rl = snprintf(res, capacity, "%s%s\n", ok == 0 ? "ok " : "error ",
                      why);
    if (backmux_checked_snprintf(res_path, sizeof(res_path) - 8, "%s/chat/mux.%d.result", m->store->base, (int)getpid()) == 0)
        mux_write_small(res_path, res, (size_t)rl);
    free(res);
}
