/* console/mux_manager_draw.c - the Record Manager on screen: the tabs, then
 * a grid with a row for each process record, each log or recording with no
 * record, and each saved layout that the open tab holds; under it the
 * selected row's launch command and the cell under the cursor; then the
 * keys for that cell. Also the export dialog. Keys are in
 * mux_manager_keys.c. */
#include "mux_manager.h"
#include "backmux/app.h"
#include "backmux/app_features.h"
#include "mux_links.h"
#include "backmux/timecode.h"

static const char *const wide_heads[COL_COUNT] = {"Name", "Launch Recipe", "Logs", "Recordings", "Keep Running"};
static const char *const narrow_heads[COL_COUNT] = {"Name", "Recipe", "Log", "Rec", "Keep"};

struct grid {
    const char *const *heads;
    int name, command, state; /* widths; command 0: no Command column */
    int command_x, state_x, size_x;
    bool letter; /* the state as one letter */
};

/* The widest name the rows show, with @machine for a linked machine's. */
static int longest_name(const struct mux_manager *g) {
    int most = 0;
    for (size_t i = 0; i < g->count; i++) {
        char display[ID_DISPLAY_HEX_LEN + 1];
        const char *name = g->items[i].name[0] ? g->items[i].name : backmux_run_id_display(g->items[i].id, display);
        int cols = mux_text_cols(name) + (g->items[i].machine[0] ? 1 + mux_text_cols(g->items[i].machine) : 0);
        if (cols > most) most = cols;
    }
    return most;
}

/* The room left after the fixed columns, split between Name and Command:
 * Name as wide as the widest name, up to what leaves Command 12 columns;
 * Command the rest. Why: the name says which record a row is, and a
 * command cut short still says what runs. */
#define SPLIT_MIN 26 /* the least room for both: Name 8 and Command 12, with the gap */
static void split_name(struct grid *out, int room, int longest) {
    out->name = longest < 8 ? 8 : longest > room - 14 ? room - 14 : longest;
    out->command = room - out->name - 2;
}

/* The widest form that leaves the name room: full headings with Command;
 * short headings with Command; then without Command, short headings, the
 * state as one letter, and no Keep Running column. Why Command goes
 * before the full headings: the short headings still name each cell, and
 * no other part of the grid shows what runs. (Full headings without
 * Command need more width than short headings with it.) Records where
 * each column is drawn, for a click. */
static struct grid grid_of(struct mux_manager *g, int x, int width) {
    if (g->tab == TAB_LAYOUTS) {
        int name = width - 2 - 2 - 7;
        g->column = COL_NAME;
        memset(g->col_w, 0, sizeof(g->col_w));
        g->col_x[COL_NAME] = x + 2, g->col_w[COL_NAME] = name;
        g->layout_default_x = x + width - 7;
        return (struct grid){.heads = wide_heads, .name = name, .state = 7, .state_x = g->layout_default_x};
    }
    static const struct { bool wide, letter, keep, command; int min_name; } forms[] = {
        {true, false, true, true, SPLIT_MIN}, {false, false, true, true, SPLIT_MIN},
        {false, false, true, false, 8},      {false, true, true, false, 8}, {false, true, false, false, 0},
    };
    struct grid out = {0};
    for (size_t f = 0; f < sizeof(forms) / sizeof(*forms); f++) {
        const char *const *heads = forms[f].wide ? wide_heads : narrow_heads;
        int state = forms[f].letter ? 1 : g->tab == TAB_REMOTES ? 11 : 9;
        bool size = g->tab != TAB_REMOTES && width >= 28;
        int fixed = 2 + 2 + state + (size ? 10 : 0);
        int limit = forms[f].keep ? COL_COUNT : COL_RUNNING;
        for (int c = COL_RECIPE; c < limit; c++) fixed += 2 + (int)strlen(heads[c]);
        /* At the narrowest size only offer cells whose boxes fit. */
        if (!forms[f].keep) {
            while (limit > COL_RECIPE && width - fixed < 4) fixed -= 2 + (int)strlen(heads[--limit]);
        }
        out = (struct grid){.heads = heads, .name = width - fixed < 4 ? 4 : width - fixed, .state = state, .letter = forms[f].letter};
        if (forms[f].command && out.name >= SPLIT_MIN) split_name(&out, out.name, longest_name(g));
        int at = x + 2;
        g->col_x[COL_NAME] = at, g->col_w[COL_NAME] = out.name;
        at += out.name + 2;
        if (out.command) out.command_x = at, at += out.command + 2;
        out.state_x = at;
        at += state;
        if (size) { out.size_x = at + 2; at += 10; }
        for (int c = COL_RECIPE; c < COL_COUNT; c++) {
            bool on = c < limit;
            g->col_x[c] = at + 2, g->col_w[c] = on ? (int)strlen(heads[c]) : 0;
            if (on) at += 2 + (int)strlen(heads[c]);
        }
        if (width - fixed >= forms[f].min_name &&
            (!forms[f].wide || out.name >= longest_name(g))) break;
    }
    if (!mux_manager_column_shown(g, g->column)) g->column = COL_NAME;
    return out;
}

/* Where the pane that shows this process here is, by its label: "Pane 1A"
 * in the zone in view, "Pane 1Az3" in zone 3; "" when no pane shows it.
 * Return whether that pane is visible in this terminal. */
static bool pane_place(const struct mux *m, const struct backmux_session_item *item, char out[16]) {
    out[0] = '\0';
    struct pane *p = mux_pane_for_record(m, item->id);
    if (!p || strcmp(p->machine, item->machine)) return false;
    char at[BACKMUX_LABEL_MAX];
    mux_pane_where(m, p, at, sizeof(at));
    snprintf(out, 16, "Pane %s", at);
    return p->visible;
}

static void state_text(const struct mux *m, size_t row, bool letter, char *out, size_t size) {
    const struct mux_manager *g = m->manager;
    int kind = g->kinds[row];
    char place[16];
    pane_place(m, &g->items[row], place);
    const char *word = kind == PK_TTY || kind == PK_SCROLL ? "Running"
                       : kind == PK_ENDED ? (g->items[row].lost ? "Lost" : "Ended")
                       : kind == MUX_MANAGER_LAYOUT ? "Layout"
                       : kind == MUX_MANAGER_REMOTE ? mux_manager_remote_state(m, g->items[row].name)
                       : g->items[row].recording ? "Recording" : "Log";
    if (place[0]) snprintf(out, size, "%s", letter ? "P" : place);
    else snprintf(out, size, "%.*s", letter ? 1 : kind == MUX_MANAGER_REMOTE ? 11 : 9, word);
}

static void draw_row(struct mux *m, const struct grid *grid, int y, int x, int width, size_t row) {
    const struct mux_manager *g = m->manager;
    const struct backmux_session_item *item = &g->items[row];
    bool selected = row == g->selected;
    const struct comp_style *style = selected ? &ST_SEL : &ST_BOX;
    comp_fill(m->comp, y, x, width, style);
    char display[ID_DISPLAY_HEX_LEN + 1], state[16];
    bool layout = g->kinds[row] <= MUX_MANAGER_LAYOUT, remote = g->kinds[row] == MUX_MANAGER_REMOTE;
    mux_put(m, y, x, 2, layout ? " " : mux_manager_tagged(g, item->id) ? "\u25a0" : "\u25a1", style);
    const char *name = item->name[0] ? item->name : backmux_run_id_display(item->id, display);
    if (remote) {
        int color = mux_manager_remote_color(m, item->name);
        struct comp_style swatch = {BACKMUX_ATTR_BOLD, bm_link_color_fg((uint8_t)color), style->bg};
        mux_put(m, y, x, 1, "●", &swatch);
    }
    const struct comp_style *cursor = selected && g->column == COL_NAME ? &ST_LETTER : style;
    if (cursor != style) comp_fill(m->comp, y, g->col_x[COL_NAME], grid->name, cursor);
    int start = g->col_x[COL_NAME], room = grid->name;
    if (item->machine[0]) {
        char at[ALIAS_MAX_LEN + 2];
        snprintf(at, sizeof(at), "@%s", item->machine);
        int suffix = mux_text_cols(at);
        int available = room > suffix ? room - suffix : 1;
        bool cut = mux_text_cols(name) > available && available > 1;
        int named = mux_put(m, y, start, available - cut, name, cursor);
        if (cut) named += mux_put(m, y, start + named, 1, "…", cursor);
        if (room > named) mux_put(m, y, start + named, room - named, at, cursor);
    } else mux_put(m, y, start, room, name, cursor);
    if (g->tab == TAB_LAYOUTS) {
        int z = item->machine[0] ? 0 : mux_layout_autoload_zone(m, item->name);
        if (z) snprintf(state, sizeof(state), "Zone %d", z);
        else snprintf(state, sizeof(state), "%s", item->machine[0] ? "—" : "Off");
        mux_put(m, y, grid->state_x, grid->state, state, selected ? &ST_SEL : z ? &ST_KEY : &ST_BOX_DIM);
        return;
    }
    state_text(m, row, grid->letter, state, sizeof(state));
    bool quiet = g->kinds[row] < 0 || g->kinds[row] == PK_ENDED;
    const struct comp_style *plain = quiet && !selected ? &ST_BOX_DIM : style;
    if (grid->command && g->command) { /* what runs now; for an ended process, dimmed, what it ran */
        const char *command = g->command[row];
        bool cut = mux_text_cols(command) > grid->command;
        mux_put(m, y, grid->command_x, grid->command - cut, command, plain);
        if (cut) mux_put(m, y, grid->command_x + grid->command - 1, 1, "\u2026", plain);
    }
    mux_put(m, y, grid->state_x, grid->state, state, plain);
    if (grid->size_x) {
        char size[24];
        uint64_t bytes = item->recording_bytes;
        if (bytes == UINT64_MAX) strcpy(size, "?");
        else if (!item->machine[0] && !item->recording) strcpy(size, "—");
        else if (bytes < 1024) snprintf(size, sizeof(size), "%uB", (unsigned)bytes);
        else mux_human_bytes(bytes, size, sizeof(size));
        mux_put(m, y, grid->size_x, 8, size, plain);
    }
    for (int c = COL_RECIPE; c < COL_COUNT; c++) {
        if (!g->col_w[c]) continue;
        bool kept, exists = mux_manager_cell(g, row, c, &kept);
        const char *box = !exists ? "\u2014" : kept ? "[X]" : "[ ]";
        int boxw = exists ? 3 : 1, at = g->col_x[c] + (g->col_w[c] - boxw) / 2;
        const struct comp_style *cell = selected && g->column == c ? &ST_LETTER : !exists && !selected ? &ST_BOX_DIM : style;
        mux_put(m, y, at, boxw, box, cell);
    }
}

/* The keys for the cell under the cursor, as many as fit, then Esc. */
static void draw_footer(struct mux *m, int y, int x, int width) {
    const struct mux_manager *g = m->manager;
    const char *keys[12], *labels[12];
    int n = 0;
#define KEY(k, l) (keys[n] = (k), labels[n++] = (l))
    if (g->filtering) {
        KEY("Enter", "Keep filter");
    } else if (g->naming) {
        KEY("Enter", "Save layout");
    } else if (!g->count || g->renaming) {
        if (g->tab == TAB_LAYOUTS && !g->count) KEY("n", "New layout");
        if (g->renaming) KEY("Enter", "Rename");
        else if (g->tab == TAB_REMOTES) KEY("n", "New machine");
    } else if (g->removing) {
        KEY("Del", mux_manager_on_remote(m) ? "Remove" : "Delete");
    } else if (mux_manager_on_layout(m) && g->items[g->selected].machine[0]) { /* a linked machine's */
        KEY("Enter", "Load here"), KEY("e", "Edit"), KEY("n", "New layout");
    } else if (mux_manager_on_layout(m)) {
        int z = mux_layout_autoload_zone(m, g->items[g->selected].name);
        if (width < 40) KEY("a", "Default"), KEY("Enter", "Load");
        else KEY("Enter", "Load here"), KEY("a", z ? "Clear default" : "Set default");
        KEY("e", "Edit");
        KEY("s", "Save over"), KEY("d", "Delete"), KEY("n", "New layout");
    } else if (mux_manager_on_remote(m)) {
        bool linked = strcmp(mux_manager_remote_state(m, g->items[g->selected].name), "Remote") != 0;
        const char *command = g->command ? g->command[g->selected] : "";
        if (!command[0]) { /* a machine that links this one */
            KEY("Enter", "Processes"), KEY("e", "Edit"), KEY("r", "Rename"), KEY("o", "Color"), KEY("n", "New machine");
        } else {
            KEY("Enter", "Processes"), KEY("l", linked ? "Unlink" : "Link"), KEY("c", "Check"), KEY("e", "Edit");
            KEY("r", "Rename"), KEY("o", "Color"), KEY("n", "New machine"), KEY("d", "Remove");
        }
    } else {
        const struct backmux_session_item *item = &g->items[g->selected];
        int kind = g->kinds[g->selected];
        char place[16];
        bool kept;
        bool visible = pane_place(m, item, place);
        const char *enter = g->attach_here && g->tab == TAB_RUNNING
                            ? (kind == PK_TTY || !item->machine[0] ? "Attach here" : NULL)
                            : mux_manager_tagged(g, item->id) && mux_manager_tag_count(g) > 1 ? "Open tagged"
                            : !mux_manager_enter_opens(m) ? (bm_has_feature(BM_FEAT_PLAYER) && g->run_count ? "Play" : NULL)
                            : kind == PK_SCROLL && g->detail.acp && !strcmp(g->detail.id, item->id)
                                ? (!place[0] ? "Attach agent" : visible ? "Select pane" : "Move here")
                            : kind == PK_SCROLL ? "Open output" : kind == PK_ENDED ? "Launch"
                            : !place[0] ? "Attach"
                            : visible ? "Select pane" : "Move here";
        /* most used first: what does not fit is left out from the end */
        if (g->column != COL_NAME && mux_manager_cell(g, g->selected, g->column, &kept)) KEY("Space", "Toggle");
        if (enter) KEY("Enter", enter);
        if (g->column == COL_NAME) KEY("Space", "Tag");
        if (!item->machine[0]) KEY("Del", "Delete");
        if (item->has_record) KEY("e", "Edit");
        if (bm_has_feature(BM_FEAT_PLAYER) && (item->recording || item->machine[0]) && strcmp(enter ? enter : "", "Play")) KEY("p", "Play");
        if (item->recording || item->log || item->machine[0]) KEY("x", "Export");
    }
    KEY("Tab", "Next tab");
    if (!g->filtering && !g->naming && !g->renaming) KEY("/", "Filter");
    if (!g->filtering && g->count && !mux_manager_on_layout(m) && !mux_manager_on_remote(m))
        KEY("\u2190\u2192", "Column"), KEY("Shift-\u2191\u2193", "Range"), KEY("Ctrl-A", "All");
#undef KEY
    const char *back = g->naming || g->renaming || g->removing ? "Cancel"
                       : g->filtering || g->filter[0] ? "Clear filter" : "Close";
    int esc = 4 + mux_text_cols(back), used = 0;
    for (int i = 0; i < n; i++) {
        int need = mux_text_cols(keys[i]) + 1 + mux_text_cols(labels[i]) + 2;
        if (used + need + esc > width) continue;
        used += mux_put(m, y, x + used, width - used, keys[i], &ST_KEY) + 1;
        used += mux_put(m, y, x + used, width - used, labels[i], &ST_BOX_DIM) + 2;
    }
    used += mux_put(m, y, x + used, width - used, "Esc", &ST_KEY) + 1;
    mux_put(m, y, x + used, width - used, back, &ST_BOX_DIM);
}

/* The selected row's command and directory, or what a layout is. */
static void detail_text(const struct mux *m, char *text, size_t size) {
    const struct mux_manager *g = m->manager;
    const struct backmux_session_item *item = &g->items[g->selected];
    char log[16], recording[16], screen[160];
    if (mux_manager_on_layout(m)) {
        mux_manager_layout_text(m, text, size, screen, sizeof(screen));
        return;
    }
    if (mux_manager_on_remote(m)) {
        mux_manager_remote_text(m, text, size);
        return;
    }
    if (item->machine[0]) {
        snprintf(text, size, "%.200s", g->command ? g->command[g->selected] : "");
        return;
    }
    const struct backmux_coverage *c = &item->coverage;
    if (c->log_gap || c->run_gap || c->screen_gap) {
        snprintf(text, size, "Incomplete history ·%s%s%s   backmux manager show %s",
                 c->log_gap ? " log" : "", c->run_gap ? " runs" : "", c->screen_gap ? " screens" : "", item->id);
        return;
    }
    if (g->detail.id[0]) {
        const struct pick *d = &g->detail;
        char machine[ALIAS_MAX_LEN + 1], addr[64];
        bool waiting = false;
        snprintf(text, size, "%.120s%s%.200s  in %.200s", d->program, d->args[0] ? " " : "", d->args, d->working);
        size_t at = strlen(text);
        /* who holds it from another machine (section 8, rule 9) */
        const struct mux_manager_row_meta *meta = mux_manager_row_info(g, g->selected);
        bool held = false;
        if (meta && meta->held_known) {
            held = meta->held;
            if (held) {
                snprintf(machine, sizeof(machine), "%s", meta->held_machine);
                snprintf(addr, sizeof(addr), "%s", meta->held_addr);
                waiting = meta->held_waiting;
            }
        } else {
            held = mux_links_held(m, d->id, machine, sizeof(machine), addr, sizeof(addr), &waiting);
        }
        if (held && at + 1 < size)
            (void)!snprintf(text + at, size - at, "  attached on %s%s%s%s%s", machine, strcmp(addr, "-") ? " (" : "",
                            strcmp(addr, "-") ? addr : "", strcmp(addr, "-") ? ")" : "",
                            waiting ? ", waiting for it to reconnect" : "");
        return;
    }
    mux_human_bytes(item->log_bytes, log, sizeof(log));
    mux_human_bytes(item->recording_bytes, recording, sizeof(recording));
    snprintf(text, size, "No process record. Log %s, recording %s.", item->log ? log : "none",
             item->recording ? recording : "none");
}

/* The line under the command: what is typed, a message, or the cell under
 * the cursor. */
static void draw_status(struct mux *m, struct comp_want *want, int y, int x, int width) {
    struct mux_manager *g = m->manager;
    const char *label = g->filtering ? "Filter" : g->naming ? "Layout name" : g->renaming ? "New name" : NULL;
    if (label) {
        int used = mux_put(m, y, x, width, label, &ST_HEAD) + 1;
        mux_field_draw(m, want, y, x + used, width - used, g->filtering ? g->filter : g->input,
                       g->filtering ? g->filter_cursor : g->cursor, &ST_NB_EDIT);
        return;
    }
    char text[320], screen[160];
    if (g->status[0]) {
        mux_put(m, y, x, width, g->status, &ST_BOX);
        return;
    }
    if (!g->count) snprintf(text, sizeof(text), "%s", mux_manager_tab_empty(m));
    else if (mux_manager_on_layout(m)) mux_manager_layout_text(m, screen, sizeof(screen), text, sizeof(text));
    else if (mux_manager_on_remote(m)) snprintf(text, sizeof(text), "A machine. Enter lists its processes in Running.");
    else mux_manager_cell_text(m, text, sizeof(text));
    mux_put(m, y, x, width, text, &ST_BOX_DIM);
}

static void draw_export(struct mux *m, struct comp_want *want) {
    struct mux_manager *manager = m->manager;
    int w = m->tcols > 72 ? 70 : m->tcols - 2;
    if (w < 22 || m->arows < 8) return;
    int y = (m->arows - 8) / 2, x = (m->tcols - w) / 2, width = w - 4;
    enum export_kind kind = manager->export_kind;
    if (manager->export_step == EXPORT_CHAPTERS) {
        int h = m->arows > 18 ? 18 : m->arows;
        y = (m->arows - h) / 2;
        mux_draw_frame(m, y, x, h, w, "HTML Chapters", manager->editing_title ? "Enter Apply   Esc Cancel" : "Enter Save   Esc Back");
        int start = manager->chapter >= h - 5 ? manager->chapter - (h - 6) : 0;
        for (int i = start; i < manager->chapter_count && i < start + h - 5; i++) {
            struct export_chapter *c = &manager->chapters[i];
            char row[240];
            snprintf(row, sizeof(row), "%2d  %-24s  %.16s  %.12s", i+1, c->name[0]?c->name:"(numbered)",
                     c->path[0]?"Full mux":c->id, c->from);
            mux_put(m, y+1+i-start, x+2, width, row, i==manager->chapter ? &ST_SEL : &ST_BOX);
        }
        mux_put(m, y+h-4, x+2, width, "a Add another clip   c Add latest mux   r Rename", &ST_HEAD);
        mux_put(m, y+h-3, x+2, width, "Up/Down Select   +/- Move   Delete Remove", &ST_BOX);
        mux_put(m, y+h-2, x+2, width, manager->editing_title ? manager->input : manager->status, &ST_SEL);
        if (manager->editing_title) {
            mux_field_draw(m, want, y+h-2, x+2, width, manager->input, manager->cursor, &ST_NB_EDIT);
        }
        return;
    }
    if (manager->export_step == EXPORT_FORMAT) {
        char run[96], from[16], to[16];
        backmux_timecode(manager->export_from / 1000, from);
        backmux_timecode(manager->export_to / 1000, to);
        if (manager->export_run && manager->export_part)
            snprintf(run, sizeof(run), "HTML and MP4 use run %" PRIu64 ", %s to %s.", manager->export_run, from, to);
        else if (manager->export_run) snprintf(run, sizeof(run), "HTML and MP4 use all of run %" PRIu64 ".", manager->export_run);
        else snprintf(run, sizeof(run), "HTML and MP4 use the latest run.");
        mux_draw_frame(m, y, x, 8, w, "Export", "Up/Down Select  Enter  Esc");
        const struct backmux_session_item *item = &manager->items[manager->selected];
        mux_put(m, y + 1, x + 2, width, "Choose a file type", &ST_HEAD);
        int row = y + 2;
        bool has_player = bm_has_feature(BM_FEAT_PLAYER);
        bool has_rec = item->machine[0] ? manager->player != NULL : item->recording;
        bool has_log = item->log || item->machine[0];
        int first = !has_rec ? EXPORT_LOG : has_player ? EXPORT_HTML : EXPORT_ARCHIVE;
        for (int i = first; i <= (has_log ? EXPORT_LOG : EXPORT_ARCHIVE); i++) {
            const struct comp_style *style = i == (int)kind ? &ST_SEL : &ST_BOX;
            comp_fill(m->comp, row, x + 2, width, style);
            mux_put(m, row++, x + 2, width, export_choices[i].label, style);
        }
        if (has_rec && has_player) mux_put(m, y + 6, x + 2, width, run, &ST_BOX_DIM);
        return;
    }
    if (manager->export_step == EXPORT_FILENAME) {
        mux_export_dialog_draw(m, want);
        return;
    }
    bool done = manager->export_step == EXPORT_DONE, saving = manager->export_step == EXPORT_SAVING;
    const char *title = done ? "Export complete" : "Exporting";
    const char *hint = done ? "Enter Close  Esc" : "Esc Hide";
    mux_draw_frame(m, y, x, 8, w, title, hint);
    mux_put(m, y + 1, x + 2, width, export_choices[kind].label, &ST_HEAD);
    mux_put(m, y + 2, x + 2, width, done ? "Saved file" : "Filename", &ST_BOX);
    const char *path = manager->export_dlg.saved_path[0] ? manager->export_dlg.saved_path
                       : manager->input[0] ? manager->input : export_choices[kind].filename;
    size_t len = strlen(path);
    if (len >= (size_t)width) {
        path += len - (size_t)width + 1;
        while ((*path & 0xc0) == 0x80) path++;
    }
    mux_put(m, y + 3, x + 2, width, path, &ST_BOX);
    if (kind <= EXPORT_VIDEO) {
        unsigned percent = done ? 100 : mux_export_percent(m);
        int cells = width - 8, filled = cells * (int)percent / 100;
        char bar[72] = {'['};
        memset(bar + 1, '=', (size_t)filled);
        memset(bar + 1 + filled, ' ', (size_t)(cells - filled));
        snprintf(bar + 1 + cells, sizeof(bar) - 1 - (size_t)cells, "] %u%%", percent);
        mux_put(m, y + 5, x + 2, width, bar, &ST_KEY);
    }
    if (saving) mux_put(m, y + 6, x + 2, width, "Export continues if you close this dialog.", &ST_BOX_DIM);
}

/* The Clip Selection window, in the middle of the player while the clip
 * step opens and after ? (the user's design and text). */
static void draw_clip_help(struct mux *m) {
    static const char *const lines[] = {
        "Use the mouse to select the start and end of the clip.",
        "Use the arrow keys to fine-tune either position.",
        "",
        "  \u2190 / \u2192    Fine Adjustment",
        "  \u2191 / \u2193    Block Adjustment",
        "  Space    Toggle Start / End",
        "  Enter    Confirm Selection",
        "  a Add chapter    l Chapter list    c Latest mux",
    };
    enum { LINES = sizeof(lines) / sizeof(lines[0]) };
    int h = LINES + 4, w = m->tcols > 61 ? 59 : m->tcols - 2;
    if (w < 22 || m->arows - 1 < h) return;
    int y = (m->arows - 1 - h) / 2, x = (m->tcols - w) / 2;
    mux_draw_frame(m, y, x, h, w, "Clip Selection", "Esc Cancel");
    for (int i = 0; i < LINES; i++) mux_put(m, y + 2 + i, x + 2, w - 4, lines[i], &ST_BOX);
}

const char *mux_manager_resize_hint(const struct mux *m) {
    const struct mux_manager *g = m->manager;
    if ((g->editing && g->form_browser.open) ||
        (g->export_step == EXPORT_FILENAME && g->export_dlg.browser.open))
        return m->tcols < 32 || m->arows < 15 ? "Resize to 32x15" : NULL;
    if (g->export_step == EXPORT_FILENAME)
        return m->tcols < 24 || m->arows < 9 ? "Resize to 24x9" : NULL;
    if (g->export_step && g->export_step != EXPORT_RANGE)
        return m->tcols < 24 || m->arows < 8 ? "Resize to 24x8" : NULL;
    if (g->player) return NULL;
    if (g->editing) return m->tcols < 32 || m->arows < 6 ? "Resize to 32x6" : NULL;
    return m->tcols < 24 || m->arows < 10 ? "Resize to 24x10" : NULL;
}

void mux_manager_draw(struct mux *m, struct comp_want *want) {
    struct mux_manager *g = m->manager;
    want->cursor_visible = false;
    g->list_rows = 0;
    g->box_w = 0;
    for (int t = 0; t < TAB_COUNT; t++) g->tab_w[t] = 0;
    const char *resize = mux_manager_resize_hint(m);
    if (resize) {
        mux_put(m, 0, 0, m->tcols, resize, &ST_KEY);
        if (m->arows > 1) mux_put(m, 1, 0, m->tcols, "Record Manager", &ST_HEAD);
        if (m->arows > 2) mux_put(m, 2, 0, m->tcols, "Esc Back", &ST_BOX);
        return;
    }
    if (g->export_step && g->export_step != EXPORT_RANGE) { /* the range is chosen on the player */
        draw_export(m, want);
        return;
    }
    if (g->player) {
        if (recording_player_draw(g->player, m->comp, want, m->arows, m->tcols, m->now) == 0) {
            if (g->export_step == EXPORT_RANGE && g->export_help) draw_clip_help(m);
            return;
        }
        recording_player_close(g->player);
        g->player = NULL;
        if (g->playback_only) { m->fl = FL_NONE; return; }
        snprintf(g->status, sizeof(g->status), "Could not read the recording.");
    }
    if (g->editing) { /* an editor page, in place of the grid (mux_page.h) */
        mux_manager_form_draw(m, want);
        return;
    }
    struct float_win *f = &m->records_win;
    int w = m->tcols > 102 ? 100 : m->tcols - 2, h = m->arows - 2, chrome = 7;
    int x = (m->tcols - w) / 2, y = 1;
    if (f->mgr) {
        float_fit(f, f->w, f->h, m->arows, m->tcols);
        if (!f->open) return;
        x = f->x; y = f->y; w = f->w; h = f->h;
    } else {
        /* Standalone backmux manager has no underlying panes or float manager. */
        size_t most = 1;
        for (int t = 0; t < mux_manager_tabs(m); t++)
            if (g->tab_rows[t] > most) most = g->tab_rows[t];
        if (h > 0 && (size_t)h > most + (size_t)chrome) h = (int)most + chrome;
        y = (m->arows - h) / 2;
    }
    if (w < 22 || h < chrome + 1) return;
    int inner = w - 4;
    char title[ALIAS_MAX_LEN + 40], text[560];
    if (g->filter[0] || g->filtering) snprintf(title, sizeof(title), "Record Manager \u00b7 filter %s", g->filter);
    else if (g->attach_here && g->tab == TAB_RUNNING)
        snprintf(title, sizeof(title), "Record Manager · Attach here %s", g->here_place);
    else if (m->comp_cap && bm_has_feature(BM_FEAT_PLAYER) && w >= 45) {
        int mode = bm_comp_capture_mode(m->comp_cap);
        const char *state = mode == 2 ? "Screen + effects" : mode == 1 ? "Screen" : "Off";
        snprintf(title, sizeof(title), "Record Manager · R Capture %s", state);
    } else snprintf(title, sizeof(title), "Record Manager");
    mux_draw_frame(m, y, x, h, w, title, NULL);
    if (f->mgr) {
        float_draw_title(f, m->comp, title, !m->records_background);
        comp_put(m->comp, y + h - 1, x + w - 1, 0x25e2, &ST_BOX_DIM);
    }
    g->box_x = x, g->box_y = y, g->box_w = w, g->box_h = h;
    struct grid grid = grid_of(g, x + 2, inner);
    mux_manager_draw_tabs(m, y + 1, x + 2, inner);
    if (g->count) {
        g->size_x = grid.size_x;
        const char *state = g->tab == TAB_LAYOUTS ? "Default" : grid.letter ? "S" : "State";
        if (grid.command) mux_put(m, y + 2, grid.command_x, grid.command, "Command", &ST_HEAD);
        mux_put(m, y + 2, grid.state_x, grid.state, state, &ST_HEAD);
        if (grid.size_x) mux_put(m, y + 2, grid.size_x, 8, "Rec size", &ST_HEAD);
        for (int c = COL_NAME; c < COL_COUNT; c++)
            if (g->col_w[c]) mux_put(m, y + 2, g->col_x[c], g->col_w[c], grid.heads[c], &ST_HEAD);
        int rows = h - chrome;
        size_t first = g->selected >= (size_t)rows ? g->selected + 1 - (size_t)rows : 0;
        g->list_x = x + 2, g->list_w = inner, g->list_top = y + 3, g->list_rows = rows, g->list_first = first;
        for (int i = 0; i < rows && first + (size_t)i < g->count; i++) draw_row(m, &grid, y + 3 + i, x + 2, inner, first + (size_t)i);
        detail_text(m, text, sizeof(text));
        mux_put(m, y + h - 4, x + 2, inner, text, &ST_BOX_DIM);
    }
    draw_status(m, want, y + h - 3, x + 2, inner);
    draw_footer(m, y + h - 2, x + 2, inner);
}
