#include "mux.h"
#include "recording_player.h"
#include "backmux/recording.h"

struct mux_manager {
    struct backmux_session_item *items;
    size_t count, selected;
    struct recording_player *player;
    bool dragging, playback_only, runs_known;
    char prompt, input[BACKMUX_PATH_MAX];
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
    return m->fl == FL_MANAGER && m->manager && recording_player_moving(m->manager->player);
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

static void open_prompt(struct mux_manager *manager, char prompt, uint64_t run) {
    manager->prompt = prompt;
    manager->export_run = run;
    manager->length = 0;
    manager->input[0] = '\0';
}

static void submit(struct mux *m, const char *id) {
    struct mux_manager *manager = m->manager;
    if (!*manager->input) return;
    if (manager->prompt == 'e') {
        char *args[] = {"manager", strchr(manager->input, '=') ? "set" : "unset", (char *)id, manager->input, NULL};
        run_action(m, args, id, "Saved launch settings.");
    } else if (manager->prompt == 'x') {
        char *path = strchr(manager->input, ' ');
        if (!path || !path[1]) {
            snprintf(manager->status, sizeof(manager->status), "Enter a format and destination path.");
            return;
        }
        *path++ = '\0';
        char run[32], *selected_run = NULL;
        if (manager->export_run && (!strcmp(manager->input, "html") || !strcmp(manager->input, "video"))) {
            snprintf(run, sizeof(run), "%" PRIu64, manager->export_run);
            selected_run = run;
        }
        char *args[] = {"manager", "export", (char *)id, manager->input, path, selected_run, NULL};
        run_action(m, args, id, "Exported.");
    }
}

void mux_manager_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    m->dirty = true;
    if (manager->player) {
        if (!manager->playback_only && len == 1 && key[0] == 'x') {
            open_prompt(manager, 'x', recording_player_run(manager->player));
            recording_player_close(manager->player);
            manager->player = NULL;
            manager->dragging = false;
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
        if (manager->prompt) manager->prompt = 0;
        else m->fl = FL_NONE;
        return;
    }
    if (len == 1 && (key[0] == 'q' || key[0] == 3) && !manager->prompt) { m->fl = FL_NONE; return; }
    if (!manager->count) return;
    const struct backmux_session_item *item = &manager->items[manager->selected];
    char id[ID_STR_LEN];
    snprintf(id, sizeof(id), "%s", item->id);
    if (manager->prompt) {
        if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
            submit(m, id);
            manager->prompt = 0;
        } else if (len == 1 && (key[0] == 8 || key[0] == 127) && manager->length) {
            do manager->length--; while (manager->length && (manager->input[manager->length] & 0xc0) == 0x80);
            manager->input[manager->length] = '\0';
        } else if (key[0] >= ' ' && key[0] != 127 && len < sizeof(manager->input) - manager->length) {
            memcpy(manager->input + manager->length, key, len);
            manager->length += len;
            manager->input[manager->length] = '\0';
        }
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
    } else if (key[0] == 'e' || key[0] == 'x') {
        open_prompt(manager, (char)key[0], 0);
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

void mux_manager_draw(struct mux *m, struct comp_want *want) {
    struct mux_manager *manager = m->manager;
    want->cursor_visible = false;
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
    if (manager->prompt) {
        const char *label = manager->prompt == 'e' ? "Setting" : "Format and path";
        char run_label[64];
        if (manager->export_run) {
            snprintf(run_label, sizeof(run_label), "Run %" PRIu64 " format and path", manager->export_run);
            label = run_label;
        }
        int used = mux_put(m, y + h - 2, x + 2, w - 4, label, &ST_HEAD) + 1;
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
    if (!manager || !manager->player || (b & 64) != 0) return;
    if (!manager->dragging && !release && row == m->arows - 1 && (b & 35) == 0) manager->dragging = true;
    if (manager->dragging) {
        recording_player_seek(manager->player, col, m->tcols);
        m->dirty = true;
    }
    if (release) manager->dragging = false;
}
