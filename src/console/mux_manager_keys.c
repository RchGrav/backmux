/* console/mux_manager_keys.c - the Record Manager's keys and mouse: the
 * filter, the export dialog, a launch setting typed after e, and the keys of
 * a row. The grid's own keys (arrows, Space, Ctrl-A) are in
 * mux_manager_grid.c. */
#include "mux_manager.h"

static void clear_input(struct mux_manager *manager) {
    manager->length = 0;
    manager->input[0] = '\0';
}

static void edit_input(struct mux_manager *manager, const unsigned char *key, size_t len) {
    if (len == 1 && key[0] == 21) clear_input(manager);
    else if (len == 1 && (key[0] == 8 || key[0] == 127) && manager->length) {
        do manager->length--; while (manager->length && (manager->input[manager->length] & 0xc0) == 0x80);
        manager->input[manager->length] = '\0';
    } else if (key[0] >= ' ' && key[0] != 127 && len < sizeof(manager->input) - manager->length) {
        memcpy(manager->input + manager->length, key, len);
        manager->length += len;
        manager->input[manager->length] = '\0';
    }
}

static void open_export(struct mux_manager *manager, const struct backmux_session_item *item) {
    manager->export_step = EXPORT_FORMAT;
    manager->export_kind = item->recording ? EXPORT_HTML : EXPORT_LOG;
    manager->export_run = manager->player ? recording_player_run(manager->player) : 0;
    manager->status[0] = '\0';
    manager->dragging = false;
}

static void export_key(struct mux *m, const struct backmux_session_item *item, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    bool enter = len == 1 && (key[0] == '\r' || key[0] == '\n');
    if (len == 1 && key[0] == 27) {
        manager->export_step = manager->export_step == EXPORT_FILENAME ? EXPORT_FORMAT : EXPORT_CLOSED;
        manager->status[0] = '\0';
    } else if (manager->export_step == EXPORT_SAVING) {
        return;
    } else if (manager->export_step == EXPORT_DONE) {
        if (enter) manager->export_step = EXPORT_CLOSED;
    } else if (manager->export_step == EXPORT_FORMAT) {
        int modifier;
        char arrow = mux_arrow_of(key, len, &modifier, false);
        enum export_kind first = item->recording ? EXPORT_HTML : EXPORT_LOG;
        enum export_kind last = item->log ? EXPORT_LOG : EXPORT_ARCHIVE;
        if (arrow == 'A' && manager->export_kind > first) manager->export_kind--;
        if (arrow == 'B' && manager->export_kind < last) manager->export_kind++;
        if (enter) {
            clear_input(manager);
            manager->export_step = EXPORT_FILENAME;
        }
    } else if (enter) {
        enum export_kind kind = manager->export_kind;
        char run[32], id[ID_STR_LEN];
        snprintf(id, sizeof(id), "%s", item->id);
        snprintf(run, sizeof(run), "%" PRIu64, manager->export_run);
        if (!manager->input[0]) snprintf(manager->input, sizeof(manager->input), "%s", export_choices[kind].filename);
        manager->length = strlen(manager->input);
        char *args[9] = {"manager"};
        size_t n = 1;
        if (m->store->kind == STORE_SYSTEM_MANAGED) args[n++] = "--system";
        args[n++] = "export";
        args[n++] = id;
        args[n++] = (char *)export_choices[kind].command;
        args[n++] = manager->input;
        if (manager->export_run && kind <= EXPORT_VIDEO) args[n++] = run;
        args[n] = "--progress";
        const char *error = mux_export_start(m, args);
        if (error) snprintf(manager->status, sizeof(manager->status), "%s", error);
        else manager->export_step = EXPORT_SAVING;
    } else {
        manager->status[0] = '\0';
        edit_input(manager, key, len);
    }
}

/* The filter while it is typed: letters, digits, and punctuation add to
 * it, Backspace takes one back, Enter keeps it, and Esc clears it. Arrows
 * still move through the rows it shows. */
static void filter_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    size_t n = strlen(manager->filter);
    if (len == 1 && key[0] == 27) {
        manager->filter[0] = '\0';
        manager->filtering = false;
    } else if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
        manager->filtering = false;
        return;
    } else if (len == 1 && (key[0] == 8 || key[0] == 127)) {
        if (n) manager->filter[n - 1] = '\0';
    } else if (len == 1 && key[0] > ' ' && key[0] < 127) {
        if (n + 1 < sizeof(manager->filter)) {
            manager->filter[n] = (char)key[0];
            manager->filter[n + 1] = '\0';
        }
    } else {
        (void)mux_manager_grid_key(m, key, len);
        return;
    }
    mux_manager_refresh(m, NULL);
}

void mux_manager_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    m->dirty = true;
    if (!len) return;
    if (manager->export_step) {
        const struct backmux_session_item *item = manager->count ? &manager->items[manager->selected] : NULL;
        if (item || manager->export_step == EXPORT_DONE) export_key(m, item, key, len);
        else manager->export_step = EXPORT_CLOSED;
        return;
    }
    if (manager->player) {
        if (!manager->playback_only && len == 1 && key[0] == 'x') {
            if (recording_player_moving(manager->player))
                (void)recording_player_key(manager->player, (const unsigned char *)" ", 1, m->now);
            open_export(manager, &manager->items[manager->selected]);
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
        if (manager->naming) manager->naming = false;
        else if (manager->filter[0]) {
            manager->filter[0] = '\0';
            mux_manager_refresh(m, NULL);
        } else m->fl = FL_NONE;
        return;
    }
    if (manager->naming) {
        (void)mux_manager_layout_key(m, key, len);
        return;
    }
    if (len == 1 && key[0] == '/') {
        manager->filtering = true;
        manager->status[0] = '\0';
        return;
    }
    if (!manager->count) {
        (void)mux_manager_layout_key(m, key, len);
        return;
    }
    if (len == 1 && (key[0] == 'q' || key[0] == 3)) { m->fl = FL_NONE; return; }
    const struct backmux_session_item *item = &manager->items[manager->selected];
    if (mux_manager_grid_key(m, key, len)) return;
    if (len != 1 || mux_manager_layout_key(m, key, len)) return;
    if (key[0] == '\r' || key[0] == '\n') {
        mux_manager_enter(m);
    } else if (key[0] == 'p' || key[0] == ',') {
        mux_manager_play(m);
    } else if (key[0] == 'x' && (item->recording || item->log)) {
        open_export(manager, item);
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

/* A click selects a row and the cell under it. A second click on the
 * selected name does what Enter does; on the selected cell, it toggles the
 * cell. Ctrl-click tags or untags the row. In playback, a press on the bar's
 * row seeks. */
void mux_manager_mouse(struct mux *m, int b, int col, int row, bool release) {
    struct mux_manager *manager = m->manager;
    if (!manager || manager->export_step || (b & 64) != 0) return;
    if (!manager->player) {
        if (release || (b & 35) != 0 || manager->editing || !manager->list_rows) return;
        size_t at = manager->list_first + (size_t)(row - manager->list_top);
        if (row < manager->list_top || row >= manager->list_top + manager->list_rows || col < manager->list_x ||
            col >= manager->list_x + manager->list_w || at >= manager->count) return;
        m->dirty = true;
        int column = column_at(manager, col);
        if (column < 0) column = COL_NAME;
        if (b & 16) {
            const char *id = manager->items[at].id;
            mux_manager_tag(manager, id, !mux_manager_tagged(manager, id));
            return;
        }
        if (at == manager->selected && column == manager->column) {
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
    if (manager->dragging) recording_player_seek(manager->player, col);
    else if (!release && (b & 35) == 0) manager->dragging = recording_player_press(manager->player, row, col, m->now);
    if (release) manager->dragging = false;
}
