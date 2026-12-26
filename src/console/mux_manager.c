/* console/mux_manager.c - the Record Manager: every process record, log,
 * and recording in one grid, the rows of the open tab (mux_manager_tabs.c)
 * that the filter shows. Enter attaches a running terminal as a pane, opens
 * a running process without a terminal in a viewer pane, launches an ended
 * process, or plays a recorded run; with rows tagged, it does that for
 * each. Cells and tags are in mux_manager_grid.c, keys in
 * mux_manager_keys.c, drawing in mux_manager_draw.c. */
#include "mux_manager.h"
#include "mux_links.h"
#include "link_files.h"
#include "backmux/app_features.h"

#define MANAGER_KINDS_MS 1000 /* how often the list reads again which processes run */
#define MANAGER_LINKING_MS 20000 /* the machine's command connects first */

const struct export_choice export_choices[] = {
    [EXPORT_HTML] = {"html", "HTML page", ".html"},
    [EXPORT_VIDEO] = {"video", "MP4 video", ".mp4"},
    [EXPORT_ARCHIVE] = {"archive", "Archive (all runs)", ".pinot"},
    [EXPORT_LOG] = {"log", "Output log", ".log"},
};

static bool recording_path(const struct mux *m, const struct backmux_session_item *item, char *path, size_t size) {
    return item->recording && backmux_checked_snprintf(path, size, "%s/%s.runs", m->store->log_dir, item->id) == 0;
}

void mux_manager_selected(struct mux *m) {
    struct mux_manager *manager = m->manager;
    manager->run_count = 0;
    manager->runs_known = false;
    manager->detail.id[0] = '\0';
    if (!manager->count) return;
    const struct backmux_session_item *item = &manager->items[manager->selected];
    if (item->has_record && mux_record_pick(m, item->id, &manager->detail) < 0) manager->detail.id[0] = '\0';
    if (!item->recording) {
        manager->runs_known = true;
        return;
    }
    struct backmux_recording recording;
    char path[BACKMUX_PATH_MAX];
    if (!recording_path(m, item, path, sizeof(path)) || backmux_recording_open(&recording, path) != 0) return;
    manager->runs_known = th_reader_run_count(recording.reader, &manager->run_count) == TH_OK;
    backmux_recording_close(&recording);
}

struct listed {
    struct backmux_session_item item;
    int kind;
    bool acp;
    char view_broker[ID_STR_LEN];
    size_t order;
    char command[MANAGER_COMMAND_MAX];
};

/* Running terminals and running ACP agents first, then running processes
 * without a terminal, then ended processes, then logs and recordings with no
 * process record; within each, the order the store gave (newest first). */
static int by_kind(const void *a, const void *b) {
    const struct listed *x = a, *y = b;
    int kx = x->kind < 0 ? PK_CATS : (x->kind == PK_SCROLL && x->acp ? PK_TTY : x->kind);
    int ky = y->kind < 0 ? PK_CATS : (y->kind == PK_SCROLL && y->acp ? PK_TTY : y->kind);
    if (kx != ky) return kx - ky;
    return (x->order > y->order) - (x->order < y->order);
}

/* Whether the filter shows a row: its name, with @machine for a linked
 * machine's, holds the filter's text, in any case. A row with no name is
 * matched by its short ID. */
static bool shown(const struct mux_manager *manager, const struct backmux_session_item *item) {
    if (!manager->filter[0]) return true;
    char display[ID_DISPLAY_HEX_LEN + 1], whole[2 * ALIAS_MAX_LEN + 2];
    const char *name = item->name[0] ? item->name : backmux_run_id_display(item->id, display);
    mux_links_label(name, item->machine, whole, sizeof(whole)); /* "@pi" shows the Pi's (section 11, rule 4) */
    return mux_manager_matches_filter(manager, whole);
}

bool mux_manager_matches_filter(const struct mux_manager *manager, const char *name) {
    if (!manager->filter[0]) return true;
    size_t n = strlen(manager->filter);
    for (const char *at = name; *at; at++) {
        size_t i = 0;
        while (i < n && at[i] && tolower((unsigned char)at[i]) == tolower((unsigned char)manager->filter[i])) i++;
        if (i == n) return true;
    }
    return false;
}

/* What the next purge removes, in bytes: logs and recordings not kept, of
 * processes that are not running. */
static uint64_t purge_frees(const struct backmux_session_item *items, const int *kinds, size_t count) {
    uint64_t bytes = 0;
    for (size_t i = 0; i < count; i++) {
        if (kinds[i] == PK_TTY || kinds[i] == PK_SCROLL || kinds[i] <= MUX_MANAGER_LAYOUT ||
            items[i].machine[0] || items[i].lost) continue;
        if (items[i].log && !items[i].log_protected) bytes += items[i].log_bytes;
        if (items[i].recording && !items[i].recording_protected) bytes += items[i].recording_bytes;
    }
    return bytes;
}

/* Opening: the tab that holds the row to select, or with no such row and
 * an empty tab, the first tab with rows. */
static void follow_row(struct mux *m, const struct backmux_session_item *items, const int *kinds, size_t count,
                       const char *selected) {
    struct mux_manager *g = m->manager;
    int n = mux_manager_tabs(m);
    if (!g->follow) return;
    g->follow = false;
    for (size_t i = 0; selected && *selected && i < count; i++) {
        if (strcmp(items[i].id, selected) || mux_manager_in_tab(g->tab, kinds[i], &items[i])) continue;
        for (int t = 0; t < n; t++)
            if (mux_manager_in_tab(t, kinds[i], &items[i])) { g->tab = t; return; }
    }
    for (int t = 0; t < n && !g->tab_rows[g->tab]; t++)
        if (g->tab_rows[t]) g->tab = t;
}

void mux_manager_refresh(struct mux *m, const char *selected) {
    struct mux_manager *manager = m->manager;
    if (manager->removing) return;
    struct backmux_session_item *items;
    size_t count;
    for (int s = 0; s < MUX_SLOTS; s++)
        if (m->base[s]) mux_pane_identify(m, m->base[s]);
    char current[ID_STR_LEN] = "", layout[ALIAS_MAX_LEN + 1] = "", machine[ALIAS_MAX_LEN + 1] = "";
    int named = 0; /* a layout's or a machine's row, selected by its name (and a linked layout's machine) */
    if (!selected && manager->selected < manager->count) {
        snprintf(current, sizeof(current), "%s", manager->items[manager->selected].id);
        if (manager->kinds[manager->selected] <= MUX_MANAGER_LAYOUT) {
            named = manager->kinds[manager->selected];
            snprintf(layout, sizeof(layout), "%s", manager->items[manager->selected].name);
            snprintf(machine, sizeof(machine), "%s", manager->items[manager->selected].machine);
        }
        selected = current;
    }
    if (backmux_session_list(m->store, &items, &count) != 0) {
        snprintf(manager->status, sizeof(manager->status), "Could not read the process records.");
        return;
    }
    struct mux_link_row *linked = NULL; /* linked machines' records, each with the same kind here */
    size_t nlinked = m->panel ? 0 : mux_links_rows(m, &linked);
    struct backmux_session_item *grown = nlinked ? realloc(items, (count + nlinked) * sizeof(*items)) : items;
    if (grown) items = grown;
    else nlinked = 0;
    struct listed *list = calloc(count + nlinked ? count + nlinked : 1, sizeof(*list));
    int *kinds = calloc(count + nlinked ? count + nlinked : 1, sizeof(*kinds));
    if (!list || !kinds) {
        free(list);
        free(kinds);
        free(items);
        free(linked);
        return;
    }
    for (size_t i = 0; i < count; i++) {
        list[i] = (struct listed){.item = items[i], .kind = -1, .order = i};
        if (items[i].has_record)
            list[i].kind = mux_record_look_meta(m, items[i].id, list[i].command, sizeof(list[i].command),
                                                &list[i].acp, list[i].view_broker, sizeof(list[i].view_broker));
    }
    /* Hide disposable unnamed --rm `interface -r <broker>` view wrappers when
     * the target ACP broker record itself is listed. */
    size_t unwrapped = 0;
    for (size_t i = 0; i < count; i++) {
        bool drop = false;
        if (list[i].view_broker[0]) {
            for (size_t j = 0; j < count; j++) {
                if (j != i && !strcmp(list[j].item.id, list[i].view_broker)) {
                    drop = true;
                    break;
                }
            }
        }
        if (!drop) list[unwrapped++] = list[i];
    }
    count = unwrapped;
    for (size_t j = 0; j < nlinked; j++, count++) {
        struct listed *l = &list[count];
        *l = (struct listed){.kind = linked[j].kind, .acp = linked[j].acp, .order = count};
        l->item.recording_bytes = linked[j].recording_bytes;
        l->item.saved = linked[j].saved;
        snprintf(l->item.id, sizeof(l->item.id), "%s", linked[j].id);
        snprintf(l->item.name, sizeof(l->item.name), "%s", linked[j].name);
        snprintf(l->item.machine, sizeof(l->item.machine), "%s", linked[j].machine);
        snprintf(l->command, sizeof(l->command), "%.*s", (int)sizeof(l->command) - 1, linked[j].command);
    }
    free(linked);
    qsort(list, count, sizeof(*list), by_kind);
    for (size_t i = 0; i < count; i++) {
        items[i] = list[i].item;
        kinds[i] = list[i].kind;
    }
    size_t records = count;
    mux_manager_add_layouts(m, &items, &kinds, &count); /* layouts after the records, with no command */
    mux_manager_add_remotes(m, &items, &kinds, &count); /* then the machines, with theirs */
    char (*command)[MANAGER_COMMAND_MAX] = calloc(count ? count : 1, sizeof(*command));
    for (size_t i = 0; command && i < records; i++) memcpy(command[i], list[i].command, sizeof(command[i]));
    for (size_t i = records; command && i < count; i++)
        if (kinds[i] == MUX_MANAGER_REMOTE) mux_manager_remote_command(items[i].name, command[i], sizeof(command[i]));
    free(list);
    manager->purge_frees = purge_frees(items, kinds, count);
    size_t kept = 0;
    for (size_t i = 0; i < count; i++) {
        if (!shown(manager, &items[i])) continue;
        items[kept] = items[i];
        if (command) memcpy(command[kept], command[i], sizeof(command[kept]));
        kinds[kept++] = kinds[i];
    }
    count = kept;
    for (int t = 0; t < TAB_COUNT; t++) {
        manager->tab_rows[t] = 0;
        for (size_t i = 0; t < mux_manager_tabs(m) && i < count; i++)
            manager->tab_rows[t] += mux_manager_in_tab(t, kinds[i], &items[i]);
    }
    follow_row(m, items, kinds, count, selected);
    kept = 0;
    for (size_t i = 0; i < count; i++) { /* the open tab's rows */
        if (!mux_manager_in_tab(manager->tab, kinds[i], &items[i])) continue;
        items[kept] = items[i];
        if (command) memcpy(command[kept], command[i], sizeof(command[kept]));
        kinds[kept++] = kinds[i];
    }
    count = kept;
    bool found = false;
    for (size_t i = 0; i < count && !found; i++) {
        found = layout[0] ? kinds[i] == named && !strcmp(items[i].name, layout) && !strcmp(items[i].machine, machine)
                          : selected && *selected && !strcmp(items[i].id, selected);
        if (found) manager->selected = i;
    }
    if (!found && manager->tab_moved) manager->selected = 0;
    else if (!found && count && manager->selected >= count) manager->selected = count - 1;
    manager->tab_moved = false;
    free(manager->items);
    free(manager->kinds);
    free(manager->command);
    manager->items = items;
    manager->kinds = kinds;
    manager->command = command;
    manager->count = count;
    manager->kinds_at = m->now;
    mux_manager_selected(m);
}

/* A process started or ended while the list was up: read it again, at most
 * once every MANAGER_KINDS_MS. Not while a name or setting is typed. */
void mux_manager_look(struct mux *m) {
    struct mux_manager *manager = m->manager;
    if (manager && manager->linking) {
        int ready = link_files_ready(manager->linking);
        if (ready == 0 && m->now < manager->linking_until) return;
        if (ready > 0) manager->player = recording_player_open_link(manager->linking, 0, m->now);
        else link_files_close(manager->linking);
        manager->linking = NULL;
        if (manager->linking_for_export) mux_manager_linked_export_ready(m, manager->player != NULL);
        else if (manager->player) manager->status[0] = '\0';
        else snprintf(manager->status, sizeof(manager->status), "No recording of it on %s.", manager->linking_machine);
        m->dirty = true;
        return;
    }
    if (!manager || manager->playback_only || manager->player || manager->export_step || manager->editing || manager->naming) return;
    /* Keep the chosen row stable until Enter rechecks its broker. */
    if ((manager->attach_here && manager->tab == TAB_RUNNING) || m->now - manager->kinds_at < MANAGER_KINDS_MS) return;
    mux_manager_refresh(m, NULL);
}

void mux_manager_reread(struct mux *m) {
    mux_manager_refresh(m, NULL);
}

void mux_manager_open(struct mux *m, const struct pane *here) {
    mux_manager_close(m);
    m->manager = calloc(1, sizeof(*m->manager));
    if (!m->manager) {
        m->fl = FL_NONE;
        return;
    }
    if (!m->panel && m->records_win.mgr) {
        struct float_win *f = &m->records_win;
        int w = (m->tcols * 3 + 2) / 4, h = (m->arows * 3 + 2) / 5;
        if (w > 100) w = 100;
        if (w < 24) w = 24;
        if (h > 22) h = 22;
        if (h < 10) h = 10;
        f->min_w = 24;
        f->min_h = 10;
        float_open(f, (m->tcols - w) / 2, (m->arows - h) / 2, w, h);
        float_fit(f, w, h, m->arows, m->tcols);
    }
    m->manager->target_slot = -1;
    if (here) {
        struct mux_manager *g = m->manager;
        g->attach_here = true;
        g->here_slot = mux_base_slot(m, here);
        snprintf(g->here_id, sizeof(g->here_id), "%s", here->id);
        mux_pane_where(m, here, g->here_place, sizeof(g->here_place));
        mux_manager_refresh(m, NULL);
        const char *self = getenv("BACKMUX_ID");
        size_t best = g->count;
        for (size_t i = 0; i < g->count; i++) {
            const char *id = g->items[i].id;
            if ((self && !strcmp(self, id)) || (g->items[i].machine[0] && g->kinds[i] != PK_TTY)) continue;
            struct pane *known = mux_pane_for_record(m, id);
            if (known == here) continue;
            if (best == g->count) best = i;
            if (!known && g->kinds[i] == PK_TTY) { best = i; break; }
        }
        if (best < g->count) {
            g->selected = best;
            mux_manager_selected(m);
        }
        return;
    }
    m->manager->follow = true; /* on the tab that holds the active pane's row */
    const char *active_id = m->active ? (m->active->broker[0] ? m->active->broker : m->active->id) : NULL;
    mux_manager_refresh(m, active_id);
}

void mux_manager_open_slot(struct mux *m, int slot) {
    mux_open_floater(m, FL_MANAGER);
    if (!m->manager) return;
    m->manager->target_slot = slot;
    mux_manager_select_kind(m, PK_TTY);
}

/* Select the first row of a kind (enum pick_cat), on the tab that holds
 * it: a counter on the bar opens the list there. */
void mux_manager_select_kind(struct mux *m, int kind) {
    struct mux_manager *manager = m->manager;
    if (manager) mux_manager_open_tab(m, mux_manager_tab_of_kind(kind));
    for (size_t i = 0; manager && i < manager->count; i++) {
        bool match = manager->kinds[i] == kind;
        if (!match && kind == PK_TTY && manager->kinds[i] == PK_SCROLL && !manager->items[i].machine[0]) {
            bool acp = false;
            (void)mux_record_look_meta(m, manager->items[i].id, NULL, 0, &acp, NULL, 0);
            match = acp;
        }
        if (match) {
            manager->selected = i;
            mux_manager_selected(m);
            return;
        }
    }
}

bool mux_manager_open_player(struct mux *m, const char *path, uint64_t run) {
    m->manager = calloc(1, sizeof(*m->manager));
    if (!m->manager) return false;
    m->manager->player = recording_player_open(path, run, m->now);
    m->manager->playback_only = true;
    return m->manager->player != NULL;
}

void mux_manager_close(struct mux *m) {
    if (!m->manager) return;
    float_close(&m->records_win);
    m->records_background = false;
    folder_browser_close(&m->manager->export_dlg.browser);
    folder_browser_close(&m->manager->form_browser);
    recording_player_close(m->manager->player);
    link_files_close(m->manager->linking);
    free(m->manager->items);
    free(m->manager->kinds);
    free(m->manager->command);
    free(m->manager->tags);
    free(m->manager);
    m->manager = NULL;
}

int mux_manager_watch_fd(struct mux *m) {
    return m->manager ? recording_player_watch_fd(m->manager->player) : -1;
}

void mux_manager_growth(struct mux *m) {
    recording_player_growth(m->manager->player);
    m->dirty = true;
}

int mux_manager_search_fd(struct mux *m) {
    return m->fl == FL_MANAGER && m->manager ? recording_player_search_fd(m->manager->player) : -1;
}

bool mux_manager_moving(const struct mux *m) {
    return m->fl == FL_MANAGER && m->manager && (!m->manager->export_step || m->manager->export_step == EXPORT_RANGE) &&
           recording_player_moving(m->manager->player);
}

bool mux_manager_run(struct mux *m, const char *cwd, char *const args[], char *out, size_t on) {
    char error[160];
    struct mux_manager *manager = m->manager;
    char *system_args[72] = {args[0], "--system"}; /* the edit page's arguments: up to 60 words */
    if (m->store->kind == STORE_SYSTEM_MANAGED) {
        for (size_t i = 1; args[i] && i + 2 < sizeof(system_args) / sizeof(*system_args); i++) system_args[i + 1] = args[i];
        args = system_args;
    }
    if (mux_run_self_in(cwd, args, error, sizeof(error), out, on) != 0) {
        snprintf(manager->status, sizeof(manager->status), "%s", *error ? error : "Operation failed.");
        return false;
    }
    return true;
}

bool mux_manager_enter_opens(const struct mux *m) {
    const struct mux_manager *manager = m->manager;
    if (m->panel || !manager->count) return false;
    int kind = manager->kinds[manager->selected];
    if (manager->items[manager->selected].machine[0]) /* only attach and a layout's load reach another machine */
        return kind == PK_TTY || kind == MUX_MANAGER_LAYOUT;
    return kind == PK_TTY || kind == PK_SCROLL || kind == PK_ENDED || kind == MUX_MANAGER_LAYOUT;
}

void mux_manager_play(struct mux *m) {
    struct mux_manager *manager = m->manager;
    if (!bm_has_feature(BM_FEAT_PLAYER)) {
        snprintf(manager->status, sizeof(manager->status), "Playback is not enabled in this build.");
        return;
    }
    const struct backmux_session_item *item = &manager->items[manager->selected];
    char path[BACKMUX_PATH_MAX];
    if (item->machine[0]) { /* read from that machine (section 10): the player opens once the stream is up */
        if (manager->linking) return;
        snprintf(manager->linking_machine, sizeof(manager->linking_machine), "%s", item->machine);
        manager->linking = link_files_open(m->store, item->machine, item->id);
        manager->linking_until = m->now + MANAGER_LINKING_MS;
        snprintf(manager->status, sizeof(manager->status), manager->linking ? "Reading the recording from %s." :
                 "Could not connect to %s.", item->machine);
        return;
    }
    if (recording_path(m, item, path, sizeof(path))) {
        manager->player = recording_player_open(path, 0, m->now);
        if (!manager->player && errno == EPROTONOSUPPORT) {
            snprintf(manager->status, sizeof(manager->status), "Unsupported recording format.");
            return;
        }
    }
    if (!manager->player) snprintf(manager->status, sizeof(manager->status), "No playable recording for this row.");
}

/* A pane was attached or selected from the list: the list closes so the
 * pane shows, and the bar's counters are read again at once. */
static void close_for_pane(struct mux *m) {
    m->fl = FL_NONE;
    m->next_stats = 0;
}

static bool local_record(const struct mux *m, const char *id) {
    char resolved[ID_STR_LEN];
    return backmux_resolve_record_id(m->store->record_dir, id, resolved, sizeof(resolved)) == 0;
}

/* A running process as a pane: a terminal is attached (or its pane
 * selected), a process without a terminal opens in a viewer pane. False,
 * with the status saying why, when it cannot be shown. */
static bool open_running(struct mux *m, const char *id, int kind, struct pane *replace) {
    struct mux_manager *manager = m->manager;
    const char *here = getenv("BACKMUX_ID");
    struct pick pick;
    char machine[ALIAS_MAX_LEN + 1], name[ALIAS_MAX_LEN + 1];
    if (mux_links_find(m, id, machine, sizeof(machine), name, sizeof(name)) &&
        !local_record(m, id)) { /* a linked machine's */
        if (mux_links_attach_at(m, machine, id, name, true, replace, manager->target_slot)) return true;
        snprintf(manager->status, sizeof(manager->status), "%s", m->notice);
        return false;
    }
    if (here && !strcmp(here, id)) {
        /* shown inside itself, it would draw itself forever */
        snprintf(manager->status, sizeof(manager->status), "This terminal runs inside that process.");
        return false;
    }
    if (mux_record_pick(m, id, &pick) != kind) {
        snprintf(manager->status, sizeof(manager->status), "%s", replace ? "That session is no longer available." :
                 "The process has ended. Press Enter to launch it.");
        return false;
    }
    if (mux_launch_pick_at(m, &pick, kind, replace, manager->target_slot)) return true;
    snprintf(manager->status, sizeof(manager->status), "%s", m->notice);
    return false;
}

/* Launches the record `id`: in the active pane's folder, as a new pane
 * is. With multi=on the launch is a new process, so the pane opens the ID
 * the launch publishes. A terminal it started becomes a pane (*paned). */
static bool launch_one(struct mux *m, const char *id, bool *paned, bool *copy) {
    char cwd[BACKMUX_PATH_MAX], started[ID_STR_LEN + 8];
    *paned = *copy = false;
    mux_active_cwd(m, cwd, sizeof(cwd));
    char error[160];
    if (!mux_launch_record(m, id, cwd[0] ? cwd : NULL, true, started, error, sizeof(error))) {
        snprintf(m->manager->status, sizeof(m->manager->status), "%s", *error ? error : "Cannot launch the process.");
        return false;
    }
    const char *now = started;
    *copy = strcmp(now, id) != 0;
    struct pick pick;
    *paned = !m->panel && mux_record_pick(m, now, &pick) == PK_TTY && mux_launch_pick(m, &pick, PK_TTY, NULL);
    return true;
}

void mux_manager_launch(struct mux *m) {
    struct mux_manager *manager = m->manager;
    char id[ID_STR_LEN];
    bool paned, copy;
    snprintf(id, sizeof(id), "%s", manager->items[manager->selected].id);
    if (!launch_one(m, id, &paned, &copy)) return;
    if (paned) {
        close_for_pane(m);
        return;
    }
    snprintf(manager->status, sizeof(manager->status), "%s",
             copy ? "Launched a new process from the launch recipe." : "Launched the process.");
    mux_manager_refresh(m, id);
}

/* Enter with tagged rows: each running one opens as a pane and each ended
 * one launches. A row with no process record is skipped. */
static void enter_tagged(struct mux *m) {
    struct mux_manager *manager = m->manager;
    size_t n = 0;
    char (*ids)[ID_STR_LEN] = calloc(manager->count, sizeof(*ids));
    int *kinds = calloc(manager->count, sizeof(*kinds));
    for (size_t i = 0; ids && kinds && i < manager->count; i++) {
        int kind = manager->kinds[i];
        if (kind < 0 || !mux_manager_tagged(manager, manager->items[i].id) || (m->panel && kind != PK_ENDED) ||
            (manager->items[i].machine[0] && kind != PK_TTY)) /* another machine's: only a terminal is attached */
            continue;
        memcpy(ids[n], manager->items[i].id, ID_STR_LEN);
        kinds[n++] = kind;
    }
    int opened = 0, launched = 0, failed = 0;
    bool any_pane = false;
    for (size_t i = 0; i < n; i++) {
        bool paned = false, copy;
        bool ok = kinds[i] == PK_ENDED ? launch_one(m, ids[i], &paned, &copy) : (paned = open_running(m, ids[i], kinds[i], NULL));
        if (!ok) failed++;
        else if (kinds[i] == PK_ENDED) launched++;
        else opened++;
        any_pane = any_pane || paned;
    }
    free(ids);
    free(kinds);
    if (any_pane && !failed) {
        close_for_pane(m);
        mux_notice(m, "Opened %d and launched %d tagged processes.", opened, launched);
        return;
    }
    if (!failed) snprintf(manager->status, sizeof(manager->status), "Opened %d and launched %d tagged processes.", opened, launched);
    mux_manager_refresh(m, NULL);
}

void mux_manager_enter(struct mux *m) {
    struct mux_manager *manager = m->manager;
    const struct backmux_session_item *item = &manager->items[manager->selected];
    int kind = manager->kinds[manager->selected];
    if (manager->attach_here && manager->tab == TAB_RUNNING) {
        struct pane *old = m->active;
        if (!old || !old->visible || manager->here_slot < 0 || m->base[manager->here_slot] != old ||
            strcmp(old->id, manager->here_id))
            snprintf(manager->status, sizeof(manager->status), "The original pane changed. Select it again.");
        else if (item->machine[0] && kind != PK_TTY)
            snprintf(manager->status, sizeof(manager->status), "This remote process has no terminal.");
        else if (open_running(m, item->id, kind, old)) close_for_pane(m);
    } else if (mux_manager_tagged(manager, item->id) && mux_manager_tag_count(manager) > 1) enter_tagged(m);
    else if (item->machine[0] && kind != PK_TTY) /* launched and played on that machine (section 8, rule 7) */
        snprintf(manager->status, sizeof(manager->status), kind == PK_ENDED ? "It ended on %s: launch it there. p plays its recording." :
                 "It runs on %s with no terminal: backmux logs %s@%s shows its output.", item->machine, item->name, item->machine);
    else if (!mux_manager_enter_opens(m)) mux_manager_play(m);
    else if (kind == PK_ENDED) mux_manager_launch(m);
    else if (open_running(m, item->id, kind, NULL)) close_for_pane(m);
    else mux_manager_refresh(m, item->id);
}

void mux_manager_export_result(struct mux *m, bool ok, const char *error) {
    const char *message = ok ? "Export saved." : *error ? error : "Export failed.";
    struct mux_manager *manager = m->manager;
    if (m->fl == FL_MANAGER && manager) {
        snprintf(manager->status, sizeof(manager->status), "%s", message);
        if (ok && manager->export_step == EXPORT_SAVING && manager->use_chapters) manager->chapter_count = manager->chapter = 0;
        if (manager->export_step == EXPORT_SAVING) manager->export_step = ok ? EXPORT_DONE : EXPORT_FILENAME;
    } else mux_notice(m, "%s", message);
    m->dirty = true;
}
