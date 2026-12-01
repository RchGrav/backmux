#include "mux.h"
#include "mux_export.h"
#include "recording_player.h"
#include "backmux/recording.h"

enum export_step { EXPORT_CLOSED, EXPORT_FORMAT, EXPORT_FILENAME, EXPORT_SAVING, EXPORT_DONE };
enum export_kind { EXPORT_HTML, EXPORT_VIDEO, EXPORT_ARCHIVE, EXPORT_LOG };

static const struct { const char *command, *label, *filename; } export_choices[] = {
    [EXPORT_HTML] = {"html", "HTML page", "recording.html"},
    [EXPORT_VIDEO] = {"video", "MP4 video", "recording.mp4"},
    [EXPORT_ARCHIVE] = {"archive", "Archive (all runs)", "recording.thst"},
    [EXPORT_LOG] = {"log", "Output log", "output.log"},
};

struct mux_manager {
    struct backmux_session_item *items;
    size_t count, selected;
    struct recording_player *player;
    bool dragging, playback_only, runs_known;
    bool editing;
    enum export_step export_step;
    enum export_kind export_kind;
    char input[BACKMUX_PATH_MAX];
    uint64_t export_run, run_count;
    size_t length;
    char status[160];
};

static bool recording_path(const struct mux *m, const struct backmux_session_item *item, char *path, size_t size) {
    return item->recording && backmux_checked_snprintf(path, size, "%s/%s.thst", m->store->log_dir, item->id) == 0;
}

static void read_selected_runs(struct mux *m) {
    struct mux_manager *manager = m->manager;
    manager->run_count = 0;
    manager->runs_known = false;
    if (!manager->count) return;
    const struct backmux_session_item *item = &manager->items[manager->selected];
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

static void refresh(struct mux *m, const char *selected) {
    struct mux_manager *manager = m->manager;
    struct backmux_session_item *items;
    size_t count;
    if (backmux_session_list(m->store, &items, &count) != 0) {
        snprintf(manager->status, sizeof(manager->status), "Could not read sessions.");
        return;
    }
    manager->selected = count && manager->selected >= count ? count - 1 : manager->selected;
    for (size_t i = 0; selected && i < count; i++)
        if (!strcmp(items[i].id, selected)) { manager->selected = i; break; }
    free(manager->items);
    manager->items = items;
    manager->count = count;
    read_selected_runs(m);
}

void mux_manager_open(struct mux *m) {
    mux_manager_close(m);
    m->manager = calloc(1, sizeof(*m->manager));
    if (m->manager) refresh(m, m->active ? m->active->id : NULL);
    else m->fl = FL_NONE;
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
    recording_player_close(m->manager->player);
    free(m->manager->items);
    free(m->manager);
    m->manager = NULL;
}

bool mux_manager_moving(const struct mux *m) {
    return m->fl == FL_MANAGER && m->manager && !m->manager->export_step && recording_player_moving(m->manager->player);
}

static void run_action(struct mux *m, char *const args[], const char *id, const char *done) {
    char error[160];
    struct mux_manager *manager = m->manager;
    char *system_args[12] = {args[0], "--system"};
    if (m->store->kind == STORE_SYSTEM_MANAGED) {
        for (size_t i = 1; args[i] && i + 2 < sizeof(system_args) / sizeof(*system_args); i++) system_args[i + 1] = args[i];
        args = system_args;
    }
    if (mux_run_self(args, error, sizeof(error), NULL, 0) == 0) {
        snprintf(manager->status, sizeof(manager->status), "%s", done);
        refresh(m, id);
    } else {
        snprintf(manager->status, sizeof(manager->status), "%s", *error ? error : "Operation failed.");
    }
}

void mux_manager_export_result(struct mux *m, bool ok, const char *error) {
    const char *message = ok ? "Export saved." : *error ? error : "Export failed.";
    struct mux_manager *manager = m->manager;
    if (m->fl == FL_MANAGER && manager) {
        snprintf(manager->status, sizeof(manager->status), "%s", message);
        if (manager->export_step == EXPORT_SAVING) manager->export_step = ok ? EXPORT_DONE : EXPORT_FILENAME;
    } else mux_notice(m, "%s", message);
    m->dirty = true;
}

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
    if (len == 1 && key[0] == 27) {
        if (manager->editing) manager->editing = false;
        else m->fl = FL_NONE;
        return;
    }
    if (len == 1 && (key[0] == 'q' || key[0] == 3) && !manager->editing) { m->fl = FL_NONE; return; }
    if (!manager->count) return;
    const struct backmux_session_item *item = &manager->items[manager->selected];
    char id[ID_STR_LEN];
    snprintf(id, sizeof(id), "%s", item->id);
    if (manager->editing) {
        if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
            char *args[] = {"manager", strchr(manager->input, '=') ? "set" : "unset", id, manager->input, NULL};
            if (*manager->input) run_action(m, args, id, "Saved launch settings.");
            manager->editing = false;
        } else edit_input(manager, key, len);
        return;
    }
    int modifier;
    char arrow = mux_arrow_of(key, len, &modifier, false);
    size_t previous = manager->selected;
    if (arrow == 'A' && manager->selected > 0) manager->selected--;
    if (arrow == 'B' && manager->selected + 1 < manager->count) manager->selected++;
    if (arrow == 'A' || arrow == 'B') {
        manager->status[0] = '\0';
        if (manager->selected != previous) read_selected_runs(m);
    }
    if (len != 1) return;
    if (key[0] == '\r' || key[0] == '\n') {
        char path[BACKMUX_PATH_MAX];
        if (recording_path(m, item, path, sizeof(path)))
            manager->player = recording_player_open(path, 0, m->now);
        if (!manager->player) snprintf(manager->status, sizeof(manager->status), "No playable recording for this session.");
    } else if (key[0] == 'x' && (item->recording || item->log)) {
        open_export(manager, item);
    } else if (key[0] == 'e' && item->has_record) {
        clear_input(manager);
        manager->editing = true;
    } else if (key[0] == 'p' || key[0] == 'l' || key[0] == 't') {
        const char *part = key[0] == 'p' ? "session" : key[0] == 'l' ? "log" : "recording";
        bool protected = key[0] == 'p' ? item->protected : key[0] == 'l' ? item->log_protected : item->recording_protected;
        char *args[] = {"manager", protected ? "unprotect" : "protect", id, (char *)part, NULL};
        run_action(m, args, id, protected ? "Purge allowed for this item." : "Purge will keep this item.");
    } else if (key[0] == 's' || key[0] == 'r') {
        const char *op = key[0] == 'r' ? "relaunch" : item->saved ? "unsave" : "save";
        char *args[] = {"manager", (char *)op, id, key[0] == 'r' && m->active ? m->active->id : NULL, NULL};
        run_action(m, args, id, key[0] == 'r' ? "Relaunched process." : "Updated saved status.");
    }
}

static const char *session_name(const struct backmux_session_item *item, char *display) {
    return item->name[0] ? item->name : backmux_run_id_display(item->id, display);
}

static void run_summary(const struct mux_manager *manager, char *text, size_t size) {
    if (!manager->runs_known) snprintf(text, size, "Run count unavailable");
    else if (!manager->run_count) snprintf(text, size, "No recorded runs");
    else snprintf(text, size, "%" PRIu64 " recorded run%s", manager->run_count, manager->run_count == 1 ? "" : "s");
}

static void draw_sessions(struct mux *m, int y, int x, int rows, int width, bool compact) {
    const struct mux_manager *manager = m->manager;
    int name_width = width - 15;
    if (compact) {
        char heading[96];
        snprintf(heading, sizeof(heading), " %-*.*s Proc Log Rec", name_width, name_width, "Session");
        mux_put(m, y, x, width, heading, &ST_HEAD);
    } else {
        mux_put(m, y, x, width, "Sessions", &ST_HEAD);
    }
    size_t visible = (size_t)rows, first = manager->selected >= visible ? manager->selected + 1 - visible : 0;
    for (size_t i = 0; i < visible && first + i < manager->count; i++) {
        const struct backmux_session_item *item = &manager->items[first + i];
        char text[160], display[ID_DISPLAY_HEX_LEN + 1];
        const char *name = session_name(item, display);
        const struct comp_style *style = first + i == manager->selected ? &ST_SEL : &ST_BOX;
        if (compact) {
            snprintf(text, sizeof(text), "%c%-*.*s  %c   %c   %c", item->saved ? '*' : ' ', name_width, name_width, name,
                     !item->has_record ? ' ' : item->protected ? '+' : '-',
                     !item->log ? ' ' : item->log_protected ? '+' : '-',
                     !item->recording ? ' ' : item->recording_protected ? '+' : '-');
        } else {
            snprintf(text, sizeof(text), " %s%s", item->saved ? "* " : "", name);
        }
        int row = y + 1 + (int)i;
        comp_fill(m->comp, row, x, width, style);
        mux_put(m, row, x, width, text, style);
    }
}

static void draw_selected(struct mux *m, int y, int x, int width) {
    const struct mux_manager *manager = m->manager;
    const struct backmux_session_item *item = &manager->items[manager->selected];
    char text[128], display[ID_DISPLAY_HEX_LEN + 1], log[16], recording[16];
    const char *name = session_name(item, display);
    snprintf(text, sizeof(text), "%s%s", name, item->saved ? "  [Saved]" : "");
    mux_put(m, y, x, width, text, &ST_HEAD);
    run_summary(manager, text, sizeof(text));
    mux_put(m, y + 1, x, width, text, &ST_BOX);
    if (manager->run_count)
        mux_put(m, y + 2, x, width, "Enter  Play latest run", &ST_KEY);
    if (item->created_ns > 0) {
        char stamp[40] = "";
        backmux_format_rfc3339_utc_from_ns(item->created_ns, stamp, sizeof(stamp));
        if (strlen(stamp) >= 19) {
            snprintf(text, sizeof(text), "Created %.10s %.8s UTC", stamp, stamp + 11);
            mux_put(m, y + 3, x, width, text, &ST_BOX_DIM);
        }
    }

    mux_put(m, y + 4, x, width, "Purge protection", &ST_HEAD);
    snprintf(text, sizeof(text), "%c  Process     %s", item->has_record ? 'p' : ' ',
             !item->has_record ? "No record" : item->protected ? "Keep" : "Purge allowed");
    mux_put(m, y + 5, x, width, text, &ST_BOX);
    mux_human_bytes(item->log_bytes, log, sizeof(log));
    snprintf(text, sizeof(text), "%c  Log         %-13s  %s", item->log ? 'l' : ' ',
             !item->log ? "No log" : item->log_protected ? "Keep" : "Purge allowed", item->log ? log : "");
    mux_put(m, y + 6, x, width, text, &ST_BOX);
    mux_human_bytes(item->recording_bytes, recording, sizeof(recording));
    snprintf(text, sizeof(text), "%c  Recording   %-13s  %s", item->recording ? 't' : ' ',
             !item->recording ? "No recording" : item->recording_protected ? "Keep" : "Purge allowed", item->recording ? recording : "");
    mux_put(m, y + 7, x, width, text, &ST_BOX);
    mux_put(m, y + 9, x, width, "Purge can remove ended items.", &ST_BOX_DIM);
    mux_put(m, y + 10, x, width, "Purge all can stop running processes.", &ST_BOX_DIM);
}

static void draw_export(struct mux *m, struct comp_want *want) {
    struct mux_manager *manager = m->manager;
    int w = m->tcols > 72 ? 70 : m->tcols - 2;
    if (w < 22 || m->arows < 8) return;
    int y = (m->arows - 8) / 2, x = (m->tcols - w) / 2, width = w - 4;
    enum export_kind kind = manager->export_kind;
    if (manager->export_step == EXPORT_FORMAT) {
        char run[64];
        if (manager->export_run) snprintf(run, sizeof(run), "HTML and MP4 use run %" PRIu64 ".", manager->export_run);
        else snprintf(run, sizeof(run), "HTML and MP4 use the latest run.");
        mux_draw_frame(m, y, x, 8, w, "Export", "Up/Down Select  Enter  Esc");
        const struct backmux_session_item *item = &manager->items[manager->selected];
        mux_put(m, y + 1, x + 2, width, "Choose a file type", &ST_HEAD);
        int row = y + 2;
        for (int i = item->recording ? EXPORT_HTML : EXPORT_LOG; i <= (item->log ? EXPORT_LOG : EXPORT_ARCHIVE); i++) {
            const struct comp_style *style = i == (int)kind ? &ST_SEL : &ST_BOX;
            comp_fill(m->comp, row, x + 2, width, style);
            mux_put(m, row++, x + 2, width, export_choices[i].label, style);
        }
        if (item->recording) mux_put(m, y + 6, x + 2, width, run, &ST_BOX_DIM);
        return;
    }
    bool done = manager->export_step == EXPORT_DONE, saving = manager->export_step == EXPORT_SAVING;
    const char *title = done ? "Export complete" : saving ? "Exporting" : "Save export";
    const char *hint = done ? "Enter Close  Esc" : saving ? "Esc Hide" : "Enter Save  Esc Back";
    mux_draw_frame(m, y, x, 8, w, title, hint);
    mux_put(m, y + 1, x + 2, width, export_choices[kind].label, &ST_HEAD);
    mux_put(m, y + 2, x + 2, width, done ? "Saved file" : "Filename", &ST_BOX);
    const char *path = manager->input[0] ? manager->input : export_choices[kind].filename;
    size_t len = strlen(path);
    if (len >= (size_t)width) {
        path += len - (size_t)width + 1;
        while ((*path & 0xc0) == 0x80) path++;
    }
    if (!saving && !done) comp_fill(m->comp, y + 3, x + 2, width, &ST_NB_EDIT);
    int used = mux_put(m, y + 3, x + 2, width, path, saving || done ? &ST_BOX : &ST_NB_EDIT);
    char cwd[BACKMUX_PATH_MAX], folder[BACKMUX_PATH_MAX + 22];
    if (manager->input[0] != '/' && getcwd(cwd, sizeof(cwd))) {
        snprintf(folder, sizeof(folder), "Current folder: %s", cwd);
        mux_put(m, y + 4, x + 2, width, folder, &ST_BOX_DIM);
    }
    if (saving || done) {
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
    } else {
        const char *detail = manager->status[0] ? manager->status : kind == EXPORT_VIDEO ? "Requires FFmpeg with libx264." : "Type a filename or press Enter for the suggestion.";
        mux_put(m, y + 6, x + 2, width, detail, &ST_BOX_DIM);
        want->cursor_row = y + 3;
        want->cursor_col = x + 2 + (manager->input[0] ? used : 0);
        want->cursor_style = 0;
        want->cursor_visible = true;
    }
}

void mux_manager_draw(struct mux *m, struct comp_want *want) {
    struct mux_manager *manager = m->manager;
    want->cursor_visible = false;
    if (manager->export_step) {
        draw_export(m, want);
        return;
    }
    if (manager->player) {
        if (recording_player_draw(manager->player, m->comp, want, m->arows, m->tcols, m->now,
                                  !manager->playback_only) == 0) return;
        recording_player_close(manager->player);
        manager->player = NULL;
        if (manager->playback_only) { m->fl = FL_NONE; return; }
        snprintf(manager->status, sizeof(manager->status), "Could not read the recording.");
    }
    int w = m->tcols > 92 ? 90 : m->tcols - 2, h = m->arows - 2;
    if (w < 22 || h < 7) return;
    int x = (m->tcols - w) / 2;
    if (!manager->count) {
        int y = (m->arows - 4) / 2;
        mux_draw_frame(m, y, x, 4, w, "Record Manager", "Esc Close");
        mux_put(m, y + 1, x + 2, w - 4, manager->status[0] ? manager->status : "No sessions", &ST_BOX_DIM);
        return;
    }
    bool compact = w < 66 || h < 15, show_legend = compact && h >= 8;
    int reserved = compact ? 6 + show_legend : 5;
    int minimum = compact ? reserved + 1 : h < 16 ? h : 16;
    if (manager->count < (size_t)(h - reserved)) {
        int needed = (int)manager->count + reserved;
        h = needed < minimum ? minimum : needed;
    }
    int y = (m->arows - h) / 2;
    const char *hint = !compact ? "Up/Down Select  Esc Close" : w >= 38 ? "Up/Down Select  Enter Play  Esc" : "Enter Play  Esc";
    mux_draw_frame(m, y, x, h, w, "Record Manager", hint);
    if (compact) {
        draw_sessions(m, y + 1, x + 2, h - reserved, w - 4, true);
        if (show_legend) {
            const char *legend = w >= 36 ? "+ Keep  - Purge allowed  * Saved" : w >= 27 ? "+ Keep  - Purge allowed" : "+ Keep  - Purge";
            mux_put(m, y + h - 5, x + 2, w - 4, legend, &ST_BOX_DIM);
        }
        mux_put(m, y + h - 4, x + 2, w - 4, "p Proc l Log t Rec s Save/unsave", &ST_BOX);
    } else {
        int list_width = (w - 4) * 2 / 5, separator = x + 3 + list_width;
        draw_sessions(m, y + 1, x + 2, h - 5, list_width, false);
        for (int row = y + 1; row <= y + h - 4; row++)
            comp_put(m->comp, row, separator, 0x2502, &ST_FRAME);
        draw_selected(m, y + 1, separator + 2, w - 7 - list_width);
    }
    const struct backmux_session_item *item = &manager->items[manager->selected];
    const char *export = item->recording || item->log ? "x Export" : "";
    char actions[96];
    const char *save = item->saved ? "s Unsave session" : "s Save session";
    if (compact) snprintf(actions, sizeof(actions), "%s%s", item->has_record ? "r Relaunch  e Edit  " : "", export);
    else if (item->has_record) snprintf(actions, sizeof(actions), "%s  r Relaunch  e Edit settings  %s", save, export);
    else snprintf(actions, sizeof(actions), "%s", export);
    mux_put(m, y + h - 3, x + 2, w - 4, actions, &ST_BOX);
    if (manager->editing) {
        int used = mux_put(m, y + h - 2, x + 2, w - 4, "Setting", &ST_HEAD) + 1;
        used += mux_put(m, y + h - 2, x + 2 + used, w - 4 - used, manager->input, &ST_NB_EDIT);
        want->cursor_row = y + h - 2;
        want->cursor_col = x + 2 + used;
        want->cursor_style = 0;
        want->cursor_visible = want->cursor_col < x + w - 1;
    } else if (manager->status[0]) {
        mux_put(m, y + h - 2, x + 2, w - 4, manager->status, &ST_BOX_DIM);
    } else if (compact) {
        char text[80];
        run_summary(manager, text, sizeof(text));
        mux_put(m, y + h - 2, x + 2, w - 4, text, &ST_BOX_DIM);
    }
}

void mux_manager_mouse(struct mux *m, int b, int col, int row, bool release) {
    struct mux_manager *manager = m->manager;
    if (!manager || manager->export_step || !manager->player || (b & 64) != 0) return;
    if (!manager->dragging && !release && row == m->arows - 1 && (b & 35) == 0) manager->dragging = true;
    if (manager->dragging) {
        recording_player_seek(manager->player, col, m->tcols);
        m->dirty = true;
    }
    if (release) manager->dragging = false;
}
