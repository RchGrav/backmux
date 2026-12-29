/* console/mux_manager_index.c - Record Manager master snapshot cache and pure
 * in-memory filtering/tab projection backed by RecordIndexActor
 * (crates/backmux-app/src/record_index.rs). Filtering (/), tab switches, and
 * Up/Down scrolling perform zero disk I/O over the cached snapshot. */
#include "mux_manager.h"
#include "mux_links.h"
#include "link_lists.h"
#include "backmux/app_record_index.h"
#include "backmux/platform.h"

struct mux_index_slot {
    const struct mux *owner;
    struct bm_record_index *idx;
    uint64_t last_pane_gen;
    uint64_t reconciled_digest;
    bool reconcile_attempted;
    struct mux_index_slot *next;
};

static struct mux_index_slot *g_record_indices;

static struct mux_index_slot *index_slot_find(const struct mux *m) {
    for (struct mux_index_slot *s = g_record_indices; m && s; s = s->next)
        if (s->owner == m) return s;
    return NULL;
}

struct bm_record_index *mux_record_index_get(const struct mux *m) {
    struct mux_index_slot *slot = index_slot_find(m);
    return slot ? slot->idx : NULL;
}

void mux_record_index_open(struct mux *m) {
    if (!m || !m->store || index_slot_find(m)) return;
    struct mux_index_slot *slot = calloc(1, sizeof(*slot));
    if (!slot) return;
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    const char *self_id = getenv("BACKMUX_ID");
    const char *home = backmux_console_home();
    struct bm_record_index *idx = bm_record_index_open(
        m->store->base, m->store->record_dir, m->store->log_dir, m->store->console_dir,
        home, boot_id, self_id, backmux_current_pid_ns());
    if (!idx) {
        free(slot);
        return;
    }
    slot->owner = m;
    slot->idx = idx;
    slot->next = g_record_indices;
    g_record_indices = slot;
}

void mux_record_index_close(struct mux *m) {
    for (struct mux_index_slot **pp = &g_record_indices; m && *pp; pp = &(*pp)->next) {
        if ((*pp)->owner != m) continue;
        struct mux_index_slot *slot = *pp;
        *pp = slot->next;
        bm_record_index_close(slot->idx);
        free(slot);
        return;
    }
}

int mux_record_index_fd(const struct mux *m) {
    struct bm_record_index *idx = mux_record_index_get(m);
    return idx ? bm_record_index_fd(idx) : -1;
}

/* Attempt prior-boot reconciliation at most once per distinct record_dir digest
 * so an unwritable/unreconcilable record never triggers a refresh spin loop. */
static void maybe_reconcile(struct mux *m, struct mux_index_slot *slot, const struct bm_record_stats *st) {
    if (!st->need_reconcile) {
        slot->reconcile_attempted = false;
        return;
    }
    if (slot->reconcile_attempted && slot->reconciled_digest == st->records_digest) return;
    slot->reconcile_attempted = true;
    slot->reconciled_digest = st->records_digest;
    backmux_reconcile_prior_boot(m->store);
}

static void apply_cached_layouts(struct mux *m, struct bm_record_index *idx) {
    size_t nlay = bm_record_index_layout_count(idx);
    if (nlay > MUX_LAYOUT_MAX) nlay = MUX_LAYOUT_MAX;
    m->nlay = (int)nlay;
    for (size_t i = 0; i < nlay; i++) {
        struct bm_record_layout_row row = {0};
        if (bm_record_index_layout_at(idx, i, &row) && row.name)
            snprintf(m->lay_names[i], sizeof(m->lay_names[0]), "%s", row.name);
        else m->lay_names[i][0] = '\0';
    }
    for (int z = 0; z < MUX_ZONES; z++) {
        const char *al = bm_record_index_autoload(idx, z + 1);
        snprintf(m->lay_autoload[z], sizeof(m->lay_autoload[0]), "%s", al ? al : "");
    }
}

bool mux_record_index_apply_stats(struct mux *m, bool *store_changed) {
    struct mux_index_slot *slot = index_slot_find(m);
    if (!slot || !slot->idx) return false;
    struct bm_record_stats st = {0};
    if (bm_record_index_stats(slot->idx, &st)) {
        m->n_tty = st.n_tty;
        m->n_scroll = st.n_scroll;
        m->n_ended = st.n_ended;
        m->recording_bytes = st.recording_bytes;
        maybe_reconcile(m, slot, &st);
        if (st.generation != slot->last_pane_gen) {
            slot->last_pane_gen = st.generation;
            if (store_changed) *store_changed = true;
        }
    }
    return true;
}

bool mux_record_index_on_ready(struct mux *m) {
    struct mux_index_slot *slot = index_slot_find(m);
    if (!slot || !slot->idx || !bm_record_index_on_ready(slot->idx)) return false;
    (void)mux_record_index_apply_stats(m, NULL);
    apply_cached_layouts(m, slot->idx);
    if (m->manager && !m->manager->playback_only && !m->manager->player && !m->manager->export_step &&
        !m->manager->editing && !m->manager->naming && !m->manager->removing &&
        !(m->manager->attach_here && m->manager->tab == TAB_RUNNING))
        mux_manager_sync_snapshot(m);
    return true;
}

struct listed {
    struct backmux_session_item item;
    struct mux_manager_row_meta meta;
    int kind;
    bool acp;
    size_t order;
    char command[MANAGER_COMMAND_MAX];
};

static int by_kind(const void *a, const void *b) {
    const struct listed *x = a, *y = b;
    int kx = x->kind < 0 ? PK_CATS : (x->kind == PK_SCROLL && x->acp ? PK_TTY : x->kind);
    int ky = y->kind < 0 ? PK_CATS : (y->kind == PK_SCROLL && y->acp ? PK_TTY : y->kind);
    if (kx != ky) return kx - ky;
    return (x->order > y->order) - (x->order < y->order);
}

static bool shown(const struct mux_manager *manager, const struct backmux_session_item *item) {
    if (!manager->filter[0]) return true;
    char display[ID_DISPLAY_HEX_LEN + 1], whole[2 * ALIAS_MAX_LEN + 2];
    const char *name = item->name[0] ? item->name : backmux_run_id_display(item->id, display);
    mux_links_label(name, item->machine, whole, sizeof(whole));
    return mux_manager_matches_filter(manager, whole);
}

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

static void follow_row(struct mux *m, const struct backmux_session_item *items, const int *kinds,
                       size_t count, const char *selected) {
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

const struct mux_manager_row_meta *mux_manager_row_info(const struct mux_manager *g, size_t row) {
    if (!g || !g->all_meta || !g->row_map || row >= g->count) return NULL;
    size_t idx = g->row_map[row];
    return idx < g->all_count ? &g->all_meta[idx] : NULL;
}

/* Pure in-memory filter and tab projection over manager->all_*. Zero disk I/O. */
void mux_manager_apply_filter(struct mux *m, const char *selected) {
    struct mux_manager *manager = m->manager;
    if (!manager) return;
    char current[ID_STR_LEN] = "", layout[ALIAS_MAX_LEN + 1] = "", machine[ALIAS_MAX_LEN + 1] = "";
    int named = 0;
    if (!selected && manager->selected < manager->count) {
        snprintf(current, sizeof(current), "%s", manager->items[manager->selected].id);
        if (manager->kinds[manager->selected] <= MUX_MANAGER_LAYOUT) {
            named = manager->kinds[manager->selected];
            snprintf(layout, sizeof(layout), "%s", manager->items[manager->selected].name);
            snprintf(machine, sizeof(machine), "%s", manager->items[manager->selected].machine);
        }
        selected = current;
    }
    size_t cap = manager->all_count ? manager->all_count : 1;
    struct backmux_session_item *items = calloc(cap, sizeof(*items));
    int *kinds = calloc(cap, sizeof(*kinds));
    char (*command)[MANAGER_COMMAND_MAX] = calloc(cap, sizeof(*command));
    size_t *row_map = calloc(cap, sizeof(*row_map));
    if (!items || !kinds || !command || !row_map) {
        free(items); free(kinds); free(command); free(row_map);
        return;
    }
    size_t kept = 0;
    for (size_t i = 0; i < manager->all_count; i++) {
        if (!shown(manager, &manager->all_items[i])) continue;
        items[kept] = manager->all_items[i];
        kinds[kept] = manager->all_kinds[i];
        if (manager->all_command) memcpy(command[kept], manager->all_command[i], sizeof(command[kept]));
        row_map[kept++] = i;
    }
    for (int t = 0; t < TAB_COUNT; t++) {
        manager->tab_rows[t] = 0;
        for (size_t i = 0; t < mux_manager_tabs(m) && i < kept; i++)
            manager->tab_rows[t] += mux_manager_in_tab(t, kinds[i], &items[i]);
    }
    follow_row(m, items, kinds, kept, selected);
    size_t count = 0;
    for (size_t i = 0; i < kept; i++) {
        if (!mux_manager_in_tab(manager->tab, kinds[i], &items[i])) continue;
        items[count] = items[i];
        kinds[count] = kinds[i];
        memcpy(command[count], command[i], sizeof(command[count]));
        row_map[count++] = row_map[i];
    }
    bool found = false;
    for (size_t i = 0; i < count && !found; i++) {
        found = layout[0] ? kinds[i] == named && !strcmp(items[i].name, layout) && !strcmp(items[i].machine, machine)
                          : selected && *selected && !strcmp(items[i].id, selected);
        if (found) manager->selected = i;
    }
    if (!found && manager->tab_moved) manager->selected = 0;
    else if (!found && count && manager->selected >= count) manager->selected = count - 1;
    else if (!count) manager->selected = 0;
    manager->tab_moved = false;
    free(manager->items);
    free(manager->kinds);
    free(manager->command);
    free(manager->row_map);
    manager->items = items;
    manager->kinds = kinds;
    manager->command = command;
    manager->row_map = row_map;
    manager->count = count;
    mux_manager_selected(m);
}

#define LINKED_LAYOUT_ROWS 64
struct linked_layouts {
    char name[LINKED_LAYOUT_ROWS][ALIAS_MAX_LEN + 1], machine[LINKED_LAYOUT_ROWS][ALIAS_MAX_LEN + 1];
    int n;
};

static bool add_linked_layout(const char *machine, const char *name, void *v) {
    struct linked_layouts *l = v;
    snprintf(l->name[l->n], sizeof(l->name[0]), "%s", name);
    snprintf(l->machine[l->n], sizeof(l->machine[0]), "%s", machine);
    return ++l->n == LINKED_LAYOUT_ROWS;
}

static void copy_index_row(const struct bm_record_row *src, struct listed *dst, size_t order) {
    *dst = (struct listed){.kind = src->kind, .acp = src->acp, .order = order};
    struct backmux_session_item *it = &dst->item;
    snprintf(it->id, sizeof(it->id), "%s", src->id ? src->id : "");
    snprintf(it->name, sizeof(it->name), "%s", src->name ? src->name : "");
    it->created_ns = src->created_ns;
    it->log_bytes = src->log_bytes;
    it->recording_bytes = src->recording_bytes;
    it->has_record = src->has_record;
    it->saved = src->saved;
    it->protected = src->keep_running;
    it->lost = src->lost;
    it->log = src->log;
    it->recording = src->recording;
    it->log_protected = src->log_protected;
    it->recording_protected = src->recording_protected;
    it->coverage = (struct backmux_coverage){
        .log_gap = src->log_gap, .run_gap = src->run_gap, .screen_gap = src->screen_gap,
        .log_end = src->log_end, .run_ns = src->run_ns, .screen_ns = src->screen_ns,
    };
    snprintf(dst->command, sizeof(dst->command), "%s", src->command ? src->command : "");
    if ((src->kind == PK_TTY || src->kind == PK_SCROLL) && src->pid > 1)
        mux_proc_live_command(src->pid, src->kind, dst->command, sizeof(dst->command));
    struct mux_manager_row_meta *rm = &dst->meta;
    rm->detail_cached = true;
    if (src->has_record) {
        struct pick *p = &rm->detail;
        snprintf(p->id, sizeof(p->id), "%s", it->id);
        snprintf(p->name, sizeof(p->name), "%s", it->name[0] ? it->name : it->id);
        snprintf(p->sock, sizeof(p->sock), "%s", src->sock ? src->sock : "");
        snprintf(p->program, sizeof(p->program), "%s", src->program ? src->program : "");
        snprintf(p->args, sizeof(p->args), "%s", src->args ? src->args : "");
        snprintf(p->working, sizeof(p->working), "%s", src->working ? src->working : "");
        snprintf(p->started, sizeof(p->started), "%s", src->started ? src->started : "");
        snprintf(p->agent, sizeof(p->agent), "%s", src->agent ? src->agent : "");
        p->tty = src->tty;
        p->pipe = src->pipe;
        p->shell = src->shell;
        p->acp = src->acp;
        p->exit_code = src->exit_code;
        p->lost = src->lost;
    }
    rm->runs_cached = true;
    rm->runs_known = src->runs_known;
    rm->run_count = src->run_count;
    rm->held_known = true;
    rm->held = src->held;
    rm->held_waiting = src->held_waiting;
    if (src->held) {
        snprintf(rm->held_machine, sizeof(rm->held_machine), "%s", src->held_machine ? src->held_machine : "");
        snprintf(rm->held_addr, sizeof(rm->held_addr), "%s", src->held_addr ? src->held_addr : "");
    }
}

/* Populates manager->all_* from the latched RecordIndexActor snapshot (zero
 * local store/layout/remote disk I/O) and runs in-memory filter projection. */
static void load_from_index(struct mux *m, struct bm_record_index *idx, const char *selected) {
    struct mux_manager *manager = m->manager;
    struct bm_record_stats st = {0};
    if (!bm_record_index_stats(idx, &st)) return;

    size_t nrec = bm_record_index_record_count(idx);
    struct mux_link_row *linked = NULL;
    size_t nlinked = (!m->panel && st.has_links) ? mux_links_rows(m, &linked) : 0;
    size_t nlay_local = m->panel ? 0 : bm_record_index_layout_count(idx);
    if (nlay_local > MUX_LAYOUT_MAX) nlay_local = MUX_LAYOUT_MAX;
    struct linked_layouts *llay = (!m->panel && st.has_links) ? calloc(1, sizeof(*llay)) : NULL;
    if (llay) link_lists_layouts(m->store, backmux_console_home(), add_linked_layout, llay);
    size_t nlay_linked = llay ? (size_t)llay->n : 0;
    size_t nrem = m->panel ? 0 : bm_record_index_remote_count(idx);

    size_t recs_total = nrec + nlinked;
    size_t total = recs_total + nlay_local + nlay_linked + nrem;
    size_t cap = total ? total : 1;

    struct listed *list = calloc(recs_total ? recs_total : 1, sizeof(*list));
    struct backmux_session_item *all_items = calloc(cap, sizeof(*all_items));
    int *all_kinds = calloc(cap, sizeof(*all_kinds));
    char (*all_command)[MANAGER_COMMAND_MAX] = calloc(cap, sizeof(*all_command));
    struct mux_manager_row_meta *all_meta = calloc(cap, sizeof(*all_meta));
    if (!list || !all_items || !all_kinds || !all_command || !all_meta) {
        free(list); free(all_items); free(all_kinds); free(all_command); free(all_meta);
        free(linked); free(llay);
        return;
    }

    size_t rcount = 0;
    for (size_t i = 0; i < nrec; i++) {
        struct bm_record_row row = {0};
        if (bm_record_index_record_at(idx, i, &row))
            copy_index_row(&row, &list[rcount], rcount), rcount++;
    }
    for (size_t j = 0; j < nlinked; j++, rcount++) {
        struct listed *l = &list[rcount];
        *l = (struct listed){.kind = linked[j].kind, .acp = linked[j].acp, .order = rcount};
        l->item.recording_bytes = linked[j].recording_bytes;
        l->item.saved = linked[j].saved;
        snprintf(l->item.id, sizeof(l->item.id), "%s", linked[j].id);
        snprintf(l->item.name, sizeof(l->item.name), "%s", linked[j].name);
        snprintf(l->item.machine, sizeof(l->item.machine), "%s", linked[j].machine);
        snprintf(l->command, sizeof(l->command), "%.*s", (int)sizeof(l->command) - 1, linked[j].command);
        l->meta.detail_cached = true;
        l->meta.runs_cached = true;
        l->meta.held_known = true;
    }
    free(linked);
    qsort(list, rcount, sizeof(*list), by_kind);

    size_t pos = 0;
    for (size_t i = 0; i < rcount; i++, pos++) {
        all_items[pos] = list[i].item;
        all_kinds[pos] = list[i].kind;
        memcpy(all_command[pos], list[i].command, sizeof(all_command[pos]));
        all_meta[pos] = list[i].meta;
    }
    free(list);

    if (!m->panel) {
        m->nlay = (int)nlay_local;
        for (int z = 0; z < MUX_ZONES; z++) {
            const char *al = bm_record_index_autoload(idx, z + 1);
            snprintf(m->lay_autoload[z], sizeof(m->lay_autoload[0]), "%s", al ? al : "");
        }
        for (size_t i = 0; i < nlay_local; i++, pos++) {
            struct bm_record_layout_row lr = {0};
            (void)bm_record_index_layout_at(idx, i, &lr);
            snprintf(m->lay_names[i], sizeof(m->lay_names[0]), "%s", lr.name ? lr.name : "");
            snprintf(all_items[pos].name, sizeof(all_items[pos].name), "%s", lr.name ? lr.name : "");
            all_kinds[pos] = MUX_MANAGER_LAYOUT;
            all_meta[pos].detail_cached = true;
            all_meta[pos].runs_cached = true;
            snprintf(all_meta[pos].layout_from, sizeof(all_meta[pos].layout_from), "%s", lr.came_from ? lr.came_from : "");
        }
        for (size_t i = 0; i < nlay_linked; i++, pos++) {
            snprintf(all_items[pos].name, sizeof(all_items[pos].name), "%s", llay->name[i]);
            snprintf(all_items[pos].machine, sizeof(all_items[pos].machine), "%s", llay->machine[i]);
            all_kinds[pos] = MUX_MANAGER_LAYOUT;
            all_meta[pos].detail_cached = true;
            all_meta[pos].runs_cached = true;
        }
        for (size_t i = 0; i < nrem; i++, pos++) {
            struct bm_remote_row rr = {0};
            (void)bm_record_index_remote_at(idx, i, &rr);
            snprintf(all_items[pos].name, sizeof(all_items[pos].name), "%s", rr.name ? rr.name : "");
            all_kinds[pos] = MUX_MANAGER_REMOTE;
            snprintf(all_command[pos], sizeof(all_command[pos]), "%s", rr.has_entry && rr.command ? rr.command : "");
            all_meta[pos].detail_cached = true;
            all_meta[pos].runs_cached = true;
            all_meta[pos].remote_color = rr.color;
            all_meta[pos].remote_has_entry = rr.has_entry;
            snprintf(all_meta[pos].remote_state, sizeof(all_meta[pos].remote_state), "%s", rr.state ? rr.state : "Unknown");
            snprintf(all_meta[pos].remote_said, sizeof(all_meta[pos].remote_said), "%s", rr.said ? rr.said : "");
        }
    }
    free(llay);

    free(manager->all_items);
    free(manager->all_kinds);
    free(manager->all_command);
    free(manager->all_meta);
    manager->all_items = all_items;
    manager->all_kinds = all_kinds;
    manager->all_command = all_command;
    manager->all_meta = all_meta;
    manager->all_count = pos;
    manager->purge_frees = purge_frees(all_items, all_kinds, pos);
    manager->snapshot_gen = st.generation;
    manager->kinds_at = m->now;
    mux_manager_apply_filter(m, selected);
}

void mux_manager_sync_snapshot(struct mux *m) {
    struct mux_manager *manager = m->manager;
    if (!manager || manager->removing) return;
    struct bm_record_index *idx = mux_record_index_get(m);
    if (!idx) return;
    uint64_t gen = bm_record_index_generation(idx);
    if (gen > 0 && gen != manager->snapshot_gen) load_from_index(m, idx, NULL);
}

bool mux_manager_refresh_from_index(struct mux *m, const char *selected) {
    struct bm_record_index *idx = mux_record_index_get(m);
    if (!idx) return false;
    if (!bm_record_index_sync_now(idx)) return false;
    load_from_index(m, idx, selected);
    return true;
}
