/* console/mux_manager_keys.c - the Record Manager's keys and mouse: the
 * filter, the export dialog, and the keys of a row. The grid's own keys
 * (arrows, Space, Ctrl-A) are in mux_manager_grid.c, the edit form's (e) in
 * mux_manager_form.c, and the keys of every text field in mux_field.c. */
#include "mux_manager.h"
#include "backmux/store.h"
#include "backmux/app_features.h"

/* A recording's export begins on the player, choosing the part of the run;
 * a row with no recording, or one that cannot be played, at the file type. */
static void open_export(struct mux *m, const struct backmux_session_item *item) {
    struct mux_manager *manager = m->manager;
    const char *home = backmux_console_home();
    bool has_player = bm_has_feature(BM_FEAT_PLAYER);
    manager->use_chapters = false;
    manager->export_part = false;
    manager->linking_for_export = false;
    mux_export_dialog_init(&manager->export_dlg, home);
    manager->export_run = 0;
    manager->status[0] = '\0';
    manager->dragging = false;
    if (item->machine[0]) {
        if (manager->player) {
            manager->export_kind = has_player ? EXPORT_HTML : EXPORT_ARCHIVE;
            recording_player_range_begin(manager->player);
            manager->export_step = EXPORT_RANGE;
            manager->export_help = true;
            return;
        }
        if (has_player && item->recording_bytes != 0) {
            manager->linking_for_export = true;
            mux_manager_play(m);
            if (manager->linking) return;
            manager->linking_for_export = false;
        }
        manager->export_kind = (item->recording_bytes > 0 && item->recording_bytes != UINT64_MAX) ? EXPORT_ARCHIVE : EXPORT_LOG;
        manager->export_step = EXPORT_FORMAT;
        return;
    }
    manager->export_kind = !item->recording ? EXPORT_LOG : has_player ? EXPORT_HTML : EXPORT_ARCHIVE;
    manager->export_step = EXPORT_FORMAT;
    if (!item->recording || !has_player) return;
    if (!manager->player) {
        mux_manager_play(m);
        manager->export_player = manager->player != NULL;
    }
    if (!manager->player) return;
    recording_player_range_begin(manager->player);
    manager->status[0] = '\0';
    manager->export_step = EXPORT_RANGE;
    manager->export_help = true;
}

void mux_manager_linked_export_ready(struct mux *m, bool has_recording) {
    struct mux_manager *manager = m->manager;
    manager->linking_for_export = false;
    manager->status[0] = '\0';
    mux_export_dialog_init(&manager->export_dlg, backmux_console_home());
    manager->export_run = 0;
    manager->dragging = false;
    if (has_recording && manager->player) {
        manager->export_player = true;
        manager->export_kind = bm_has_feature(BM_FEAT_PLAYER) ? EXPORT_HTML : EXPORT_ARCHIVE;
        recording_player_range_begin(manager->player);
        manager->export_step = EXPORT_RANGE;
        manager->export_help = true;
    } else {
        manager->export_kind = EXPORT_LOG;
        manager->export_step = EXPORT_FORMAT;
    }
}

/* The export is over or cancelled: the player is as it was before x. */
static void close_export(struct mux_manager *manager) {
    folder_browser_close(&manager->export_dlg.browser);
    manager->export_step = EXPORT_CLOSED;
    manager->dragging = false;
    if (manager->player) recording_player_range_end(manager->player);
    if (manager->export_player) {
        recording_player_close(manager->player);
        manager->player = NULL;
        manager->export_player = false;
    }
}

/* Choosing the clip: Space switches the end the keys move, Up and Down
 * move it a block, the other playback keys as in playback (Left and Right
 * finely). Enter goes on to the file type, Esc cancels the export, and ?
 * shows the Clip Selection window again; any other key hides it. */
static void range_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    bool arrow = len >= 3 && key[0] == 27 && (key[1] == '[' || key[1] == 'O');
    manager->export_help = len == 1 && key[0] == '?';
    if (len == 1 && key[0] == 27) {
        close_export(manager);
    } else if (len == 1 && (key[0] == 'a' || key[0] == 'c' || key[0] == 'l')) {
        if (!bm_has_feature(BM_FEAT_PLAYER)) {
            snprintf(manager->status, sizeof(manager->status), "Playback is not enabled in this build.");
            return;
        }
        mux_chapters_open(m, key[0]);
    } else if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
        manager->export_run = recording_player_run(manager->player);
        manager->export_part = recording_player_range_part(manager->player, &manager->export_from, &manager->export_to);
        manager->export_step = EXPORT_FORMAT;
    } else if (len == 1 && key[0] == ' ') {
        recording_player_range_toggle(manager->player);
    } else if (arrow && (key[len - 1] == 'A' || key[len - 1] == 'B')) {
        recording_player_range_block(manager->player, key[len - 1] == 'A' ? -1 : 1);
    } else if (!(len == 1 && (key[0] == 'q' || key[0] == 3 || key[0] == 'x' || key[0] == '?'))) {
        (void)recording_player_key(manager->player, key, len, m->now);
    }
}

static void export_key(struct mux *m, const struct backmux_session_item *item, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    bool enter = len == 1 && (key[0] == '\r' || key[0] == '\n');
    if (manager->export_step == EXPORT_RANGE) {
        if (manager->player) range_key(m, key, len);
        else close_export(manager);
    } else if (manager->export_step == EXPORT_CHAPTERS) {
        if (mux_chapters_key(m, key, len)) {
            close_export(manager);
            if (manager->player) {
                recording_player_close(manager->player);
                manager->player = NULL;
            }
            snprintf(manager->status, sizeof(manager->status), "%d chapters. Select a recording, then press x and a.", manager->chapter_count);
        }
    } else if (manager->export_step == EXPORT_FILENAME) {
        mux_export_dialog_key(m, item, key, len);
    } else if (len == 1 && key[0] == 27) {
        manager->status[0] = '\0';
        if (manager->export_step == EXPORT_FORMAT && item && (item->recording || item->machine[0]) && manager->player) manager->export_step = EXPORT_RANGE;
        else close_export(manager);
    } else if (manager->export_step == EXPORT_SAVING) {
        return;
    } else if (manager->export_step == EXPORT_DONE) {
        if (enter) close_export(manager);
    } else if (manager->export_step == EXPORT_FORMAT) {
        int modifier;
        char arrow = mux_arrow_of(key, len, &modifier, false);
        bool has_player = bm_has_feature(BM_FEAT_PLAYER);
        bool has_rec = item->machine[0] ? manager->player != NULL : item->recording;
        bool has_log = item->log || item->machine[0];
        enum export_kind first = !has_rec ? EXPORT_LOG : has_player ? EXPORT_HTML : EXPORT_ARCHIVE;
        enum export_kind last = has_log ? EXPORT_LOG : EXPORT_ARCHIVE;
        if (arrow == 'A' && manager->export_kind > first) manager->export_kind--;
        if (arrow == 'B' && manager->export_kind < last) manager->export_kind++;
        if (enter) mux_export_dialog_enter_save(m);
    }
}

/* The filter matches ASCII names, without spaces. */
static bool filter_byte(unsigned char b) {
    return b > ' ' && b < 127;
}

/* The filter while it is typed: a text field (mux_field.h). Enter keeps
 * it, and Esc clears it. Space, Up, Down, Tab, and the other keys a field
 * does not take still act on the rows it shows. */
static void filter_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    if (len == 1 && key[0] == 27) {
        manager->filter[0] = '\0';
        manager->filtering = false;
    } else if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
        manager->filtering = false;
        return;
    } else if (len == 1 && key[0] == ' ') {
        (void)mux_manager_grid_key(m, key, len); /* a name the filter matches has no space */
        return;
    } else {
        enum field_result r = mux_field_key(manager->filter, sizeof(manager->filter) - 1, &manager->filter_cursor, key,
                                            len, filter_byte);
        if (r == FIELD_OTHER && !mux_manager_tab_key(m, key, len)) (void)mux_manager_grid_key(m, key, len);
        if (r != FIELD_CHANGED) return;
    }
    mux_manager_apply_filter(m, NULL);
}

void mux_manager_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    m->dirty = true;
    if (!len) return;
    if (mux_manager_resize_hint(m) && !(len == 1 && key[0] == 27)) {
        if (!manager->export_step && !manager->editing && !manager->filtering &&
            !manager->naming && !manager->renaming && len == 1 && (key[0] == 'q' || key[0] == 3))
            m->fl = FL_NONE;
        return;
    }
    if (manager->export_step) {
        const struct backmux_session_item *item = manager->count ? &manager->items[manager->selected] : NULL;
        if (item || manager->export_step == EXPORT_DONE) export_key(m, item, key, len);
        else close_export(manager);
        return;
    }
    if (manager->player) {
        if (!recording_player_searching(manager->player) && !manager->playback_only && len == 1 && key[0] == 'x') {
            if (recording_player_moving(manager->player))
                (void)recording_player_key(manager->player, (const unsigned char *)" ", 1, m->now);
            open_export(m, &manager->items[manager->selected]);
            return;
        }
        if (!recording_player_key(manager->player, key, len, m->now)) {
            recording_player_close(manager->player);
            manager->player = NULL;
            manager->dragging = false;
            if (manager->playback_only) m->fl = FL_NONE;
        }
        return;
    }
    if (manager->filtering) {
        filter_key(m, key, len);
        return;
    }
    if (manager->editing) {
        mux_manager_form_key(m, key, len);
        return;
    }
    if (len == 1 && key[0] == 27) {
        if (manager->naming || manager->removing || manager->renaming)
            manager->naming = manager->removing = manager->renaming = false,
            manager->status[0] = '\0';
        else if (manager->filter[0]) {
            manager->filter[0] = '\0';
            mux_manager_apply_filter(m, NULL);
        } else m->fl = FL_NONE;
        return;
    }
    if (manager->naming) {
        (void)mux_manager_layout_key(m, key, len);
        return;
    }
    if (manager->renaming) {
        (void)mux_manager_remote_key(m, key, len);
        return;
    }
    if (len == 4 && !memcmp(key, "\x1b[3~", 4)) {
        key = (const unsigned char *)"d";
        len = 1;
    }
    if (len == 1 && key[0] == 'd') {
        if (manager->count && manager->tab < TAB_LAYOUTS) {
            mux_manager_delete(m);
            return;
        }
    } else if (manager->removing) {
        manager->removing = false;
        manager->status[0] = 0;
    }
    if (len == 1 && (key[0] == 'q' || key[0] == 3)) { m->fl = FL_NONE; return; }
    if (len == 1 && key[0] == 'R' && m->comp_cap) {
        if (!bm_has_feature(BM_FEAT_PLAYER)) {
            snprintf(manager->status, sizeof(manager->status), "Playback is not enabled in this build.");
            return;
        }
        char msg[sizeof(manager->status)] = "";
        int before = bm_comp_capture_mode(m->comp_cap);
        int mode = bm_comp_capture_cycle(m->comp_cap, m->trows, m->tcols, msg, sizeof(msg));
        mux_manager_refresh(m, NULL);
        snprintf(manager->status, sizeof(manager->status), "%s", mode == before ? msg :
                 mode == 2 ? "Recording the screen with effects. Press R to stop." :
                 mode == 1 ? "Recording the screen without effects. Press R to include effects." :
                             "Recording stopped. Find compositor recordings under Ended.");
        return;
    }
    if (mux_manager_tab_key(m, key, len)) return;
    if (len == 1 && key[0] == '/') {
        manager->filtering = true;
        manager->filter_cursor = strlen(manager->filter);
        manager->status[0] = '\0';
        return;
    }
    if (manager->tab == TAB_REMOTES) { /* the machines: their keys, and Up and Down */
        if (!mux_manager_remote_key(m, key, len) && !(len == 1 && key[0] == ' ')) (void)mux_manager_grid_key(m, key, len);
        return;
    }
    if (!manager->count) {
        (void)mux_manager_layout_key(m, key, len);
        return;
    }
    const struct backmux_session_item *item = &manager->items[manager->selected];
    if (mux_manager_grid_key(m, key, len)) return;
    if (mux_manager_layout_key(m, key, len) || len != 1) return;
    if (key[0] == '\r' || key[0] == '\n') {
        mux_manager_enter(m);
    } else if (key[0] == 'p' || key[0] == ',') {
        if (!bm_has_feature(BM_FEAT_PLAYER)) {
            snprintf(manager->status, sizeof(manager->status), "Playback is not enabled in this build.");
            return;
        }
        mux_manager_play(m);
    } else if (key[0] == 'x' && (item->recording || item->log || item->machine[0])) {
        open_export(m, item);
    } else if (key[0] == 'e' && item->has_record) {
        mux_manager_form_open(m);
    } else if (key[0] == 'r' && item->has_record) {
        mux_manager_launch(m);
    }
}

/* The column a click falls in, or -1. */
static int column_at(const struct mux_manager *manager, int col) {
    for (int c = 0; c < COL_COUNT; c++)
        if (manager->col_w[c] > 0 && col >= manager->col_x[c] && col < manager->col_x[c] + manager->col_w[c]) return c;
    return -1;
}

/* The grid shares the floating controls. Forms and playback own their input. */
bool mux_records_pointer(struct mux *m, int b, int row, int col, bool release) {
    struct mux_manager *g = m->manager;
    struct float_win *f = &m->records_win;
    if (!g || !f->open || (m->fl != FL_MANAGER && !(m->fl == FL_NONE && m->records_background)) ||
        g->player || g->export_step || g->editing || g->naming || g->renaming || g->linking ||
        g->filtering || g->removing || mux_manager_resize_hint(m)) return false;
    bool press = !release && !(b & 96);
    if (f->grab == FW_NONE && float_part_at(f, row, col) == FP_NONE) {
        if (press && m->fl == FL_MANAGER && !(mux_bar_on(m) && row == m->trows - 1)) {
            m->records_background = true;
            m->fl = FL_NONE;
            m->dirty = true;
        }
        return false;
    }
    bool refocus = m->records_background;
    if (refocus) {
        if (!press && !(b & 64)) return false;
        m->records_background = false;
        m->fl = FL_MANAGER;
        m->pn.keys = PANEL_NONE;
        m->dirty = true;
    }
    enum float_event ev = float_pointer(f, b, row, col, release, m->arows, m->tcols);
    if (ev == FE_NONE) {
        if (!refocus || !press) mux_manager_mouse(m, b, col, row, release);
    } else if (ev == FE_CLOSED || ev == FE_SHELVED) {
        m->records_background = ev == FE_SHELVED;
        m->fl = FL_NONE;
    }
    m->dirty = true;
    return true;
}

/* A click on a tab opens it. A click selects a row and the cell under it.
 * A second click on the selected name does what Enter does; on the selected
 * cell, it toggles the cell. Ctrl-click tags or untags the row. In
 * playback, a press on the bar's row seeks. */
void mux_manager_mouse(struct mux *m, int b, int col, int row, bool release) {
    struct mux_manager *manager = m->manager;
    if (!manager || mux_manager_resize_hint(m)) return;
    if (manager->export_step == EXPORT_FILENAME) {
        mux_export_dialog_mouse(m, b, col, row, release);
        return;
    }
    if (manager->editing) {
        mux_manager_form_mouse(m, b, col, row, release);
        return;
    }
    if (manager->export_step && manager->export_step != EXPORT_RANGE) {
        if (release || (b & 35) != 0) return;
        int w = m->tcols > 72 ? 70 : m->tcols - 2;
        if (w < 22 || m->arows < 8) return;
        int y = (m->arows - 8) / 2, x = (m->tcols - w) / 2;
        bool inside = row >= y && row < y + 8 && col >= x && col < x + w;
        const struct backmux_session_item *item = manager->count ? &manager->items[manager->selected] : NULL;
        m->dirty = true;
        if (manager->export_step == EXPORT_FORMAT && item) {
            if (!inside) { export_key(m, item, (const unsigned char *)"\x1b", 1); return; }
            bool has_player = bm_has_feature(BM_FEAT_PLAYER);
            bool has_rec = item->machine[0] ? manager->player != NULL : item->recording;
            bool has_log = item->log || item->machine[0];
            int first = !has_rec ? EXPORT_LOG : has_player ? EXPORT_HTML : EXPORT_ARCHIVE;
            int last = has_log ? EXPORT_LOG : EXPORT_ARCHIVE;
            int pick = first + (row - (y + 2));
            if (row >= y + 2 && pick >= first && pick <= last && col >= x + 2 && col < x + w - 2) {
                manager->export_kind = (enum export_kind)pick;
                mux_export_dialog_enter_save(m);
            }
        } else if (manager->export_step == EXPORT_SAVING && (!inside || row == y)) {
            close_export(manager);
        } else if (manager->export_step == EXPORT_DONE) {
            close_export(manager);
        }
        return;
    }
    if (manager->player && !manager->dragging && recording_player_jog(manager->player, b, row, col, release, m->now)) {
        m->dirty = true;
        return;
    }
    if (manager->player && !manager->export_step && !release && (b & 99) == 2) {
        recording_player_find(manager->player, row, col);
        m->dirty = true;
        return;
    }
    if (manager->removing && !release && !(b & 32)) {
        manager->removing = false;
        manager->status[0] = 0;
    }
    bool busy = manager->player || manager->editing || manager->naming || manager->renaming;
    if ((b & 64) != 0) { /* the wheel steps through the rows, as Up and Down do */
        if (manager->player && !release) {
            recording_player_wheel(manager->player, row, col, !(b & 1));
            m->dirty = true;
        }
        if (!busy && !manager->filtering) (void)mux_manager_grid_key(m, (const unsigned char *)((b & 1) ? "\x1b[B" : "\x1b[A"), 3);
        m->dirty = true;
        return;
    }
    bool press = !release && (b & 35) == 0;
    bool outside = manager->box_w > 0 && (row < manager->box_y || row >= manager->box_y + manager->box_h ||
                                          col < manager->box_x || col >= manager->box_x + manager->box_w);
    if (press && outside && !busy) {
        /* A press outside the window closes it, as q does, and goes no
         * further: the rest of that click is not a pane's. Not while a
         * form or a name is being typed, which the click would discard. */
        m->fl = FL_NONE;
        m->dismiss_press = true;
        m->dirty = true;
        return;
    }
    if (press && !busy && mux_manager_tab_press(m, row, col)) {
        m->dirty = true;
        return;
    }
    if (!manager->player) {
        if (release || (b & 35) != 0 || manager->editing || !manager->list_rows) return;
        size_t at = manager->list_first + (size_t)(row - manager->list_top);
        if (row < manager->list_top || row >= manager->list_top + manager->list_rows || col < manager->list_x ||
            col >= manager->list_x + manager->list_w || at >= manager->count) return;
        m->dirty = true;
        if (manager->tab == TAB_LAYOUTS && col >= manager->layout_default_x) {
            if (!busy && !manager->filtering && !manager->items[at].machine[0]) {
                manager->selected = at;
                mux_manager_selected(m);
                (void)mux_manager_layout_key(m, (const unsigned char *)"a", 1);
            }
            return;
        }
        int column = column_at(manager, col);
        if (column < 0) column = COL_NAME;
        if (b & 16) {
            const char *id = manager->items[at].id;
            mux_manager_tag(manager, id, !mux_manager_tagged(manager, id));
            return;
        }
        bool size = manager->size_x && col >= manager->size_x && col < manager->size_x + 8;
        if (!size && at == manager->selected && column == manager->column) {
            if (column == COL_NAME) mux_manager_key(m, (const unsigned char *)"\r", 1);
            else mux_manager_toggle(m);
            return;
        }
        manager->column = column;
        manager->status[0] = '\0';
        if (at != manager->selected) {
            manager->selected = at;
            mux_manager_selected(m);
        }
        return;
    }
    m->dirty = true;
    manager->export_help = false;
    if (manager->dragging) recording_player_seek(manager->player, col);
    else if (!release && (b & 35) == 0) manager->dragging = recording_player_press(manager->player, row, col, m->now);
    if (release) manager->dragging = false;
}

void mux_manager_export_active(struct mux *m) {
    if (!m->active || !m->active->id[0]) {
        mux_notice(m, "Focus a pane with a record before exporting.");
        return;
    }
    char target_id[ID_STR_LEN], target_machine[ALIAS_MAX_LEN + 1];
    snprintf(target_id, sizeof(target_id), "%s", m->active->id);
    snprintf(target_machine, sizeof(target_machine), "%s", m->active->machine);
    mux_open_floater(m, FL_MANAGER);
    struct mux_manager *manager = m->manager;
    if (!manager) return;
    size_t found = manager->count;
    for (size_t i = 0; i < manager->count; i++) {
        if (!strcmp(manager->items[i].id, target_id) &&
            !strcmp(manager->items[i].machine, target_machine)) {
            found = i;
            break;
        }
    }
    if (found == manager->count) {
        m->fl = FL_NONE;
        mux_notice(m, "Focused pane record is not available for export.");
        return;
    }
    manager->selected = found;
    mux_manager_selected(m);
    const struct backmux_session_item *item = &manager->items[found];
    if (item->recording || item->log || item->machine[0]) open_export(m, item);
    else snprintf(manager->status, sizeof(manager->status), "Nothing to export for this pane.");
}
