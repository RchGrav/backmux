/* console/mux_manager_keys.c - the Record Manager's keys and mouse: the
 * filter, the export dialog, and the keys of a row. The grid's own keys
 * (arrows, Space, Ctrl-A) are in mux_manager_grid.c, the edit form's (e) in
 * mux_manager_form.c, and the keys of every text field in mux_field.c. */
#include "mux_manager.h"
#include "backmux/store.h"

/* A recording's export begins on the player, choosing the part of the run;
 * a row with no recording, or one that cannot be played, at the file type. */
static void open_export(struct mux *m, const struct backmux_session_item *item) {
    struct mux_manager *manager = m->manager;
    const char *home = backmux_console_home() ? backmux_console_home() : getenv("HOME");
    manager->export_kind = item->recording ? EXPORT_HTML : EXPORT_LOG;
    manager->export_part = false;
    manager->export_crt = backmux_export_crt_default(home);
    manager->export_crt_focus = false;
    manager->export_run = 0;
    manager->status[0] = '\0';
    manager->dragging = false;
    manager->export_step = EXPORT_FORMAT;
    if (!item->recording) return;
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

/* The export is over or cancelled: the player is as it was before x. */
static void close_export(struct mux_manager *manager) {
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

/* The part's ends as seconds from the run's start, for manager export, to
 * the millisecond: rounded down, and an end on a whole millisecond one
 * less, as its decimal could read past the run's end. */
static void part_text(const struct mux_manager *manager, char from[32], char to[32]) {
    uint64_t a = manager->export_from / 1000000, b = manager->export_to / 1000000;
    if (b && b * 1000000 == manager->export_to) b--;
    if (a > b) a = b;
    snprintf(from, 32, "%" PRIu64 ".%03u", a / 1000, (unsigned)(a % 1000));
    snprintf(to, 32, "%" PRIu64 ".%03u", b / 1000, (unsigned)(b % 1000));
}

static void export_key(struct mux *m, const struct backmux_session_item *item, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    bool enter = len == 1 && (key[0] == '\r' || key[0] == '\n');
    if (manager->export_step == EXPORT_RANGE) {
        if (manager->player) range_key(m, key, len);
        else close_export(manager);
    } else if (len == 1 && key[0] == 27) {
        manager->status[0] = '\0';
        manager->export_crt_focus = false;
        if (manager->export_step == EXPORT_FILENAME) manager->export_step = EXPORT_FORMAT;
        else if (manager->export_step == EXPORT_FORMAT && item && item->recording && manager->player) manager->export_step = EXPORT_RANGE;
        else close_export(manager);
    } else if (manager->export_step == EXPORT_SAVING) {
        return;
    } else if (manager->export_step == EXPORT_DONE) {
        if (enter) close_export(manager);
    } else if (manager->export_step == EXPORT_FORMAT) {
        int modifier;
        char arrow = mux_arrow_of(key, len, &modifier, false);
        enum export_kind first = item->recording ? EXPORT_HTML : EXPORT_LOG;
        enum export_kind last = item->log ? EXPORT_LOG : EXPORT_ARCHIVE;
        if (arrow == 'A' && manager->export_kind > first) manager->export_kind--;
        if (arrow == 'B' && manager->export_kind < last) manager->export_kind++;
        if (enter) { /* the suggested filename, ready to edit */
            snprintf(manager->input, sizeof(manager->input), "%s", export_choices[manager->export_kind].filename);
            manager->cursor = strlen(manager->input);
            manager->export_crt_focus = false;
            manager->export_step = EXPORT_FILENAME;
        }
    } else if (enter) {
        enum export_kind kind = manager->export_kind;
        char run[32], from[32], to[32], id[ID_STR_LEN];
        snprintf(id, sizeof(id), "%s", item->id);
        snprintf(run, sizeof(run), "%" PRIu64, manager->export_run);
        part_text(manager, from, to);
        if (!manager->input[0]) snprintf(manager->input, sizeof(manager->input), "%s", export_choices[kind].filename);
        manager->cursor = strlen(manager->input);
        char *args[14] = {"manager"};
        size_t n = 1;
        if (m->store->kind == STORE_SYSTEM_MANAGED) args[n++] = "--system";
        args[n++] = "export";
        args[n++] = id;
        args[n++] = (char *)export_choices[kind].command;
        args[n++] = manager->input;
        if (kind <= EXPORT_VIDEO) args[n++] = manager->export_crt ? "--crt" : "--no-crt";
        if (manager->export_run && kind <= EXPORT_VIDEO) args[n++] = run;
        if (manager->export_run && kind <= EXPORT_VIDEO && manager->export_part) args[n++] = from, args[n++] = to;
        args[n++] = "--progress";
        args[n] = NULL;
        const char *error = mux_export_start(m, args);
        if (error) snprintf(manager->status, sizeof(manager->status), "%s", error);
        else manager->export_step = EXPORT_SAVING;
    } else {
        int modifier;
        char arrow = mux_arrow_of(key, len, &modifier, false);
        bool tab = (len == 1 && key[0] == '\t') || (len == 3 && !memcmp(key, "\033[Z", 3));
        if (manager->export_kind <= EXPORT_VIDEO && (tab || arrow == 'A' || arrow == 'B')) {
            manager->export_crt_focus = !manager->export_crt_focus;
        } else if (manager->export_kind <= EXPORT_VIDEO && manager->export_crt_focus) {
            if (len == 1 && key[0] == ' ')
                manager->export_crt = !manager->export_crt;
        } else {
            manager->status[0] = '\0';
            (void)mux_field_key(manager->input, sizeof(manager->input) - 1, &manager->cursor, key, len, NULL);
        }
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
    mux_manager_refresh(m, NULL);
}

void mux_manager_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    m->dirty = true;
    if (!len) return;
    if (manager->export_step) {
        const struct backmux_session_item *item = manager->count ? &manager->items[manager->selected] : NULL;
        if (item || manager->export_step == EXPORT_DONE) export_key(m, item, key, len);
        else close_export(manager);
        return;
    }
    if (manager->player) {
        if (!manager->playback_only && len == 1 && key[0] == 'x') {
            if (manager->items[manager->selected].machine[0]) return; /* exported on its machine */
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
            mux_manager_refresh(m, NULL);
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
    if (len == 1 && (key[0] == 'q' || key[0] == 3)) { m->fl = FL_NONE; return; }
    const struct backmux_session_item *item = &manager->items[manager->selected];
    if (mux_manager_grid_key(m, key, len)) return;
    if (mux_manager_layout_key(m, key, len) || len != 1) return; /* a layout's keys take Delete too */
    if (key[0] == '\r' || key[0] == '\n') {
        mux_manager_enter(m);
    } else if (key[0] == 'p' || key[0] == ',') {
        mux_manager_play(m);
    } else if (key[0] == 'x' && (item->recording || item->log)) {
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

/* A click on a tab opens it. A click selects a row and the cell under it.
 * A second click on the selected name does what Enter does; on the selected
 * cell, it toggles the cell. Ctrl-click tags or untags the row. In
 * playback, a press on the bar's row seeks. */
void mux_manager_mouse(struct mux *m, int b, int col, int row, bool release) {
    struct mux_manager *manager = m->manager;
    if (!manager) return;
    if (manager->export_step == EXPORT_FILENAME) {
        /* Button-1 press only: reject release, wheel (64), motion (32), and other buttons. */
        if (!release && (b & ~28) == 0) {
            if (manager->export_crt_w > 0 && row == manager->export_crt_y &&
                col >= manager->export_crt_x && col < manager->export_crt_x + manager->export_crt_w) {
                manager->export_crt = !manager->export_crt;
                m->dirty = true;
            } else if (manager->export_input_w > 0 && row == manager->export_input_y &&
                       col >= manager->export_input_x && col < manager->export_input_x + manager->export_input_w) {
                manager->export_crt_focus = false;
                m->dirty = true;
            }
        }
        return;
    }
    if (manager->export_step && manager->export_step != EXPORT_RANGE) return;
    bool busy = manager->player || manager->editing || manager->naming || manager->renaming;
    if ((b & 64) != 0) { /* the wheel steps through the rows, as Up and Down do */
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
    manager->export_help = false;
    if (manager->dragging) recording_player_seek(manager->player, col);
    else if (!release && (b & 35) == 0) manager->dragging = recording_player_press(manager->player, row, col, m->now);
    if (release) manager->dragging = false;
}
