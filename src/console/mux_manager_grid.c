/* console/mux_manager_grid.c - the Record Manager's grid: what each cell
 * means, tagging rows, and toggling a cell on one row or on every tagged
 * row. A toggle changes what housekeeping keeps; it never deletes anything.
 *
 * Launch Recipe: the process is saved; purge never removes a saved record.
 * Logs, Recordings: kept; a cleared one goes at the next purge once its
 * process has ended. Keep Running: purge all leaves the running process
 * running (a running row only). */
#include "mux_manager.h"
#include "backmux/app.h"
#include "backmux/platform.h"

static bool running(int kind) {
    return kind == PK_TTY || kind == PK_SCROLL;
}

bool mux_manager_cell(const struct mux_manager *g, size_t row, int column, bool *kept) {
    const struct backmux_session_item *item = &g->items[row];
    switch (column) {
    case COL_RECIPE: *kept = item->saved; return item->has_record;
    case COL_LOGS: *kept = item->log_protected; return item->log;
    case COL_RECORDINGS: *kept = item->recording_protected; return item->recording;
    case COL_RUNNING: *kept = item->protected; return item->has_record && running(g->kinds[row]);
    default: *kept = false; return false;
    }
}

bool mux_manager_column_shown(const struct mux_manager *g, int column) {
    return column == COL_NAME || (column > COL_NAME && column < COL_COUNT && g->col_w[column] > 0);
}

bool mux_manager_tagged(const struct mux_manager *g, const char *id) {
    for (size_t i = 0; id[0] && i < g->ntags; i++)
        if (!strcmp(g->tags[i], id)) return true;
    return false;
}

void mux_manager_tag(struct mux_manager *g, const char *id, bool on) {
    if (!id[0]) return; /* a layout's row */
    for (size_t i = 0; i < g->ntags; i++) {
        if (strcmp(g->tags[i], id)) continue;
        if (!on) memcpy(g->tags[i], g->tags[--g->ntags], ID_STR_LEN);
        return;
    }
    if (!on) return;
    char (*grown)[ID_STR_LEN] = realloc(g->tags, (g->ntags + 1) * sizeof(*grown));
    if (!grown) return;
    g->tags = grown;
    snprintf(g->tags[g->ntags++], ID_STR_LEN, "%s", id);
    snprintf(g->anchor, sizeof(g->anchor), "%s", id);
}

size_t mux_manager_tag_count(const struct mux_manager *g) {
    size_t n = 0;
    for (size_t i = 0; i < g->count; i++) n += mux_manager_tagged(g, g->items[i].id);
    return n;
}

/* Ctrl-A: tags every row the filter shows, or untags them when all are. */
static void tag_all(struct mux_manager *g) {
    bool all = true;
    for (size_t i = 0; i < g->count; i++)
        if (g->items[i].id[0] && !mux_manager_tagged(g, g->items[i].id)) all = false;
    for (size_t i = 0; i < g->count; i++) mux_manager_tag(g, g->items[i].id, !all);
}

/* Shift-Up and Shift-Down: the rows from the anchor to the cursor are
 * tagged. With no anchor in view, the row the cursor left is the anchor. */
static void tag_range(struct mux_manager *g, size_t from) {
    size_t anchor = from;
    for (size_t i = 0; i < g->count; i++)
        if (g->anchor[0] && !strcmp(g->items[i].id, g->anchor)) anchor = i;
    char keep[ID_STR_LEN];
    snprintf(keep, sizeof(keep), "%s", g->items[anchor].id);
    size_t lo = anchor < g->selected ? anchor : g->selected, hi = anchor < g->selected ? g->selected : anchor;
    for (size_t i = lo; i <= hi; i++) mux_manager_tag(g, g->items[i].id, true);
    snprintf(g->anchor, sizeof(g->anchor), "%s", keep);
}

static bool set_cell(struct mux *m, const char *id, int column, bool on) {
    if (m->store->kind == STORE_USER_LOCAL && backmux_self_exe_unchanged()) {
        int item = column == COL_RECIPE ? BM_RECIPE : column == COL_LOGS ? BM_LOG :
                   column == COL_RECORDINGS ? BM_RECORDING : BM_KEEP_RUNNING;
        char message[160] = "";
        int rc = bm_grid_change(m->store->base, id, item, on, message, sizeof(message));
        if (message[0]) snprintf(m->manager->status, sizeof(m->manager->status), "%s", message);
        return rc == 0;
    }
    char *args[] = {"manager", NULL, (char *)id, NULL, NULL};
    if (column == COL_RECIPE) args[1] = on ? "save" : "unsave";
    else {
        args[1] = on ? "protect" : "unprotect";
        args[3] = column == COL_LOGS ? "log" : column == COL_RECORDINGS ? "recording" : "session";
    }
    return mux_manager_run(m, NULL, args, NULL, 0);
}

static const char *const item_noun[COL_COUNT] = {
    [COL_RECIPE] = "process record", [COL_LOGS] = "log", [COL_RECORDINGS] = "recording",
    [COL_RUNNING] = "running process",
};

/* Space on a cell: the cell becomes the opposite of what it is. When its row
 * is tagged, every tagged row where the item exists gets that same value. */
void mux_manager_toggle(struct mux *m) {
    struct mux_manager *g = m->manager;
    int column = g->column;
    bool kept;
    if (!mux_manager_cell(g, g->selected, column, &kept)) {
        snprintf(g->status, sizeof(g->status), "This row has no %s.", item_noun[column]);
        return;
    }
    bool to = !kept, all = mux_manager_tagged(g, g->items[g->selected].id);
    char keep[ID_STR_LEN];
    snprintf(keep, sizeof(keep), "%s", g->items[g->selected].id);
    size_t changed = 0, failed = 0;
    g->status[0] = 0;
    for (size_t i = 0; i < g->count; i++) {
        bool now;
        if (i != g->selected && !(all && mux_manager_tagged(g, g->items[i].id))) continue;
        if (!mux_manager_cell(g, i, column, &now) || now == to) continue;
        if (set_cell(m, g->items[i].id, column, to)) changed++;
        else failed++;
    }
    if (failed && changed)
        snprintf(g->status, sizeof(g->status), "Changed %zu rows. Failed to update %zu.", changed, failed);
    else if (!failed && changed > 1 && !g->status[0])
        snprintf(g->status, sizeof(g->status), "Changed %zu rows.", changed);
    mux_manager_refresh(m, keep);
}

/* Only visible tagged rows participate, as for a cell toggle. The grid
 * stays fixed between presses. The runtime checks protection again. */
void mux_manager_delete(struct mux *m) {
    struct mux_manager *g = m->manager;
    bool confirm = g->removing;
    g->removing = false;
    bool all = mux_manager_tagged(g, g->items[g->selected].id);
    size_t eligible = 0, skipped = 0, failed = 0, deleted = 0;
    for (size_t i = 0; i < g->count; i++) {
        const struct backmux_session_item *item = &g->items[i];
        if (i != g->selected && !(all && mux_manager_tagged(g, item->id))) continue;
        bool live = running(g->kinds[i]);
        if (item->machine[0] || item->saved || (live && item->protected) ||
            (item->log && item->log_protected) || (item->recording && item->recording_protected)) {
            skipped++;
            continue;
        }
        eligible++;
        if (!confirm) continue;
        int rc = bm_grid_delete(m->store, backmux_console_home(), item->id, item->has_record, live);
        if (rc < 0) failed++;
        else if (rc > 0) skipped++;
        else {
            deleted++;
            mux_manager_tag(g, item->id, false);
        }
    }
    if (!eligible) {
        snprintf(g->status, sizeof(g->status), "Skipped %zu protected or linked rows.", skipped);
    } else if (!confirm) {
        g->removing = true;
        snprintf(g->status, sizeof(g->status), "Del again to kill and erase %zu. Skipping %zu.", eligible, skipped);
    } else {
        snprintf(g->status, sizeof(g->status), "Deleted %zu. Skipped %zu. Failed %zu.", deleted, skipped, failed);
        mux_manager_refresh(m, NULL);
    }
}

bool mux_manager_grid_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *g = m->manager;
    if (!g->count) return false;
    int modifier;
    char arrow = mux_arrow_of(key, len, &modifier, false);
    if (arrow == 'A' || arrow == 'B') {
        size_t was = g->selected;
        if (arrow == 'A' && g->selected > 0) g->selected--;
        if (arrow == 'B' && g->selected + 1 < g->count) g->selected++;
        if (modifier == 2) tag_range(g, was);
        g->status[0] = '\0';
        if (g->selected != was) mux_manager_selected(m);
        return true;
    }
    if (arrow == 'C' || arrow == 'D') {
        int next = g->column;
        do next += arrow == 'C' ? 1 : -1;
        while (next > COL_NAME && next < COL_COUNT && !mux_manager_column_shown(g, next));
        if (next >= COL_NAME && next < COL_COUNT) g->column = next;
        g->status[0] = '\0';
        return true;
    }
    if (len == 1 && key[0] == ' ') {
        const char *id = g->items[g->selected].id;
        if (g->column != COL_NAME) mux_manager_toggle(m);
        else mux_manager_tag(g, id, !mux_manager_tagged(g, id));
        return true;
    }
    if (len == 1 && key[0] == 1) {
        tag_all(g);
        return true;
    }
    return false;
}

static void run_summary(const struct mux_manager *g, char *text, size_t size) {
    if (!g->runs_known) snprintf(text, size, "Run count unavailable");
    else if (!g->run_count) snprintf(text, size, "No recorded runs");
    else snprintf(text, size, "%" PRIu64 " recorded run%s", g->run_count, g->run_count == 1 ? "" : "s");
}

/* The name column: the runs, when the process was created, the tags, and
 * what the next purge frees. A cell: what it holds and what purge does. */
void mux_manager_cell_text(const struct mux *m, char *text, size_t size) {
    const struct mux_manager *g = m->manager;
    const struct backmux_session_item *item = &g->items[g->selected];
    char bytes[16];
    bool kept;
    int column = g->column;
    if (column == COL_NAME) {
        char runs[64], stamp[40] = "", created[32] = "", tags[32] = "";
        char frees[sizeof(" · Estimated purge size ") + sizeof(bytes) - 1] = "";
        size_t tagged = mux_manager_tag_count(g);
        if (item->machine[0]) strcpy(runs, "Last linked snapshot");
        else run_summary(g, runs, sizeof(runs));
        if (item->created_ns > 0) backmux_format_rfc3339_utc_from_ns(item->created_ns, stamp, sizeof(stamp));
        if (strlen(stamp) >= 19) snprintf(created, sizeof(created), ", created %.10s", stamp);
        if (tagged) snprintf(tags, sizeof(tags), " · %zu tagged", tagged);
        mux_human_bytes(g->purge_frees, bytes, sizeof(bytes));
        if (g->purge_frees) snprintf(frees, sizeof(frees), " · Estimated purge size %s", bytes);
        char disk[64] = "";
        if (item->recording_bytes == UINT64_MAX) strcpy(disk, "Size unknown · ");
        else if (item->recording || item->machine[0])
            snprintf(disk, sizeof(disk), "Rec %" PRIu64 " B · ", item->recording_bytes);
        snprintf(text, size, "%s%s%s%s%s", disk, runs, tags, created, frees);
        return;
    }
    if (!mux_manager_cell(g, g->selected, column, &kept)) {
        if (column == COL_RUNNING) snprintf(text, size, "Not running: Keep Running applies to a running process.");
        else snprintf(text, size, "This row has no %s.", item_noun[column]);
        return;
    }
    if (column == COL_RECIPE) {
        snprintf(text, size, "%s", kept ? "Saved: purge keeps the process record." :
                                          "Not saved: the next purge removes the record once the process has ended.");
    } else if (column == COL_RUNNING) {
        snprintf(text, size, "%s", kept ? "Keep Running is on: purge all leaves the process running." :
                                          "Keep Running is off: purge all ends the process.");
    } else {
        const char *what = column == COL_LOGS ? "Log" : "Recording";
        mux_human_bytes(column == COL_LOGS ? item->log_bytes : item->recording_bytes, bytes, sizeof(bytes));
        snprintf(text, size, kept ? "%s, %s, kept: purge leaves it." :
                                    "%s, %s, not kept: the next purge removes it once the process has ended.", what, bytes);
    }
}
