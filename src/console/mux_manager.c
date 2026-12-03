/* console/mux_manager.c - the Record Manager: every process record, log,
 * and recording in one list. It attaches a running terminal as a pane,
 * opens a running process without a terminal in a viewer pane, relaunches
 * an ended process, plays recorded runs, exports, and sets purge
 * protection. Drawing is in mux_manager_draw.c. */
#include "mux_manager.h"

#define MANAGER_KINDS_MS 1000 /* how often the list reads again which processes run */

const struct export_choice export_choices[] = {
    [EXPORT_HTML] = {"html", "HTML page", "recording.html"},
    [EXPORT_VIDEO] = {"video", "MP4 video", "recording.mp4"},
    [EXPORT_ARCHIVE] = {"archive", "Archive (all runs)", "recording.thst"},
    [EXPORT_LOG] = {"log", "Output log", "output.log"},
};

static bool recording_path(const struct mux *m, const struct backmux_session_item *item, char *path, size_t size) {
    return item->recording && backmux_checked_snprintf(path, size, "%s/%s.thst", m->store->log_dir, item->id) == 0;
}

static void read_selected_runs(struct mux *m) {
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
    size_t order;
};

/* Running terminals first, then running processes without a terminal, then
 * ended processes, then logs and recordings with no process record; within
 * each, the order the store gave (newest first). */
static int by_kind(const void *a, const void *b) {
    const struct listed *x = a, *y = b;
    int kx = x->kind < 0 ? PK_CATS : x->kind, ky = y->kind < 0 ? PK_CATS : y->kind;
    if (kx != ky) return kx - ky;
    return (x->order > y->order) - (x->order < y->order);
}

/* Reads the list again. The entry `selected` (an ID) stays selected, or
 * else the one selected now. */
static void refresh(struct mux *m, const char *selected) {
    struct mux_manager *manager = m->manager;
    struct backmux_session_item *items;
    size_t count;
    char current[ID_STR_LEN] = "";
    if (!selected && manager->selected < manager->count) {
        snprintf(current, sizeof(current), "%s", manager->items[manager->selected].id);
        selected = current;
    }
    if (backmux_session_list(m->store, &items, &count) != 0) {
        snprintf(manager->status, sizeof(manager->status), "Could not read sessions.");
        return;
    }
    struct listed *list = calloc(count ? count : 1, sizeof(*list));
    int *kinds = calloc(count ? count : 1, sizeof(*kinds));
    if (!list || !kinds) {
        free(list);
        free(kinds);
        free(items);
        return;
    }
    for (size_t i = 0; i < count; i++)
        list[i] = (struct listed){items[i], items[i].has_record ? mux_record_pick(m, items[i].id, NULL) : -1, i};
    qsort(list, count, sizeof(*list), by_kind);
    for (size_t i = 0; i < count; i++) {
        items[i] = list[i].item;
        kinds[i] = list[i].kind;
    }
    free(list);
    mux_manager_add_layouts(m, &items, &kinds, &count);
    manager->selected = count && manager->selected >= count ? count - 1 : manager->selected;
    for (size_t i = 0; selected && *selected && i < count; i++)
        if (!strcmp(items[i].id, selected)) { manager->selected = i; break; }
    free(manager->items);
    free(manager->kinds);
    manager->items = items;
    manager->kinds = kinds;
    manager->count = count;
    manager->kinds_at = m->now;
    read_selected_runs(m);
}

/* A process started or ended while the list was up: read it again, at most
 * once every MANAGER_KINDS_MS. Not while a name or setting is typed. */
void mux_manager_look(struct mux *m) {
    struct mux_manager *manager = m->manager;
    if (!manager || manager->playback_only || manager->player || manager->export_step || manager->editing || manager->naming) return;
    if (m->now - manager->kinds_at < MANAGER_KINDS_MS) return;
    refresh(m, NULL);
}

void mux_manager_reread(struct mux *m) {
    refresh(m, NULL);
}

void mux_manager_open(struct mux *m) {
    mux_manager_close(m);
    m->manager = calloc(1, sizeof(*m->manager));
    if (m->manager) refresh(m, m->active ? m->active->id : NULL);
    else m->fl = FL_NONE;
}

/* Select the first entry of a kind (enum pick_cat): a counter on the bar
 * opens the list there. */
void mux_manager_select_kind(struct mux *m, int kind) {
    struct mux_manager *manager = m->manager;
    for (size_t i = 0; manager && i < manager->count; i++)
        if (manager->kinds[i] == kind) {
            manager->selected = i;
            read_selected_runs(m);
            return;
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
    recording_player_close(m->manager->player);
    free(m->manager->items);
    free(m->manager->kinds);
    free(m->manager);
    m->manager = NULL;
}

bool mux_manager_moving(const struct mux *m) {
    return m->fl == FL_MANAGER && m->manager && !m->manager->export_step && recording_player_moving(m->manager->player);
}

static bool run_action(struct mux *m, char *const args[], const char *id, const char *done) {
    char error[160];
    struct mux_manager *manager = m->manager;
    char *system_args[12] = {args[0], "--system"};
    if (m->store->kind == STORE_SYSTEM_MANAGED) {
        for (size_t i = 1; args[i] && i + 2 < sizeof(system_args) / sizeof(*system_args); i++) system_args[i + 1] = args[i];
        args = system_args;
    }
    if (mux_run_self(args, error, sizeof(error), NULL, 0) != 0) {
        snprintf(manager->status, sizeof(manager->status), "%s", *error ? error : "Operation failed.");
        return false;
    }
    snprintf(manager->status, sizeof(manager->status), "%s", done);
    refresh(m, id);
    return true;
}

bool mux_manager_enter_opens(const struct mux *m) {
    const struct mux_manager *manager = m->manager;
    if (m->panel || !manager->count) return false;
    int kind = manager->kinds[manager->selected];
    return kind == PK_TTY || kind == PK_SCROLL || kind == PK_ENDED || kind == MUX_MANAGER_LAYOUT;
}

static void play_selected(struct mux *m) {
    struct mux_manager *manager = m->manager;
    char path[BACKMUX_PATH_MAX];
    if (recording_path(m, &manager->items[manager->selected], path, sizeof(path)))
        manager->player = recording_player_open(path, 0, m->now);
    if (!manager->player) snprintf(manager->status, sizeof(manager->status), "No playable recording for this session.");
}

/* A pane was attached or selected from the list: the list closes so the
 * pane shows, and the bar's counters are read again at once. */
static void close_for_pane(struct mux *m) {
    m->fl = FL_NONE;
    m->next_stats = 0;
}

/* Enter on a running process: a terminal is attached as a pane (or its
 * pane selected), a process without a terminal opens in a viewer pane. */
static void open_selected(struct mux *m) {
    struct mux_manager *manager = m->manager;
    const char *id = manager->items[manager->selected].id, *here = getenv("BACKMUX_ID");
    struct pick pick;
    int kind = mux_record_pick(m, id, &pick);
    if (here && !strcmp(here, id)) {
        /* shown inside itself, it would draw itself forever */
        snprintf(manager->status, sizeof(manager->status), "This terminal runs inside that process.");
    } else if (kind != PK_TTY && kind != PK_SCROLL) {
        refresh(m, id);
        snprintf(manager->status, sizeof(manager->status), "The process has ended. Press r to relaunch it.");
    } else if (mux_launch_pick(m, &pick, kind)) {
        close_for_pane(m);
    } else {
        snprintf(manager->status, sizeof(manager->status), "%s", m->notice);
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
        if (manager->editing || manager->naming) manager->editing = manager->naming = false;
        else m->fl = FL_NONE;
        return;
    }
    if (manager->naming || !manager->count) {
        (void)mux_manager_layout_key(m, key, len);
        return;
    }
    if (len == 1 && (key[0] == 'q' || key[0] == 3) && !manager->editing) { m->fl = FL_NONE; return; }
    const struct backmux_session_item *item = &manager->items[manager->selected];
    char id[ID_STR_LEN];
    snprintf(id, sizeof(id), "%s", item->id);
    if (manager->editing) {
        if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
            char *args[] = {"manager", strchr(manager->input, '=') ? "set" : "unset", id, manager->input, NULL};
            if (*manager->input) (void)run_action(m, args, id, "Saved launch settings.");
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
    if (len != 1 || mux_manager_layout_key(m, key, len)) return;
    bool enter = key[0] == '\r' || key[0] == '\n';
    if (enter && !(mux_manager_enter_opens(m) && manager->kinds[manager->selected] == PK_ENDED)) {
        if (mux_manager_enter_opens(m)) open_selected(m);
        else play_selected(m);
    } else if (key[0] == ',') {
        play_selected(m);
    } else if (key[0] == 'x' && (item->recording || item->log)) {
        open_export(manager, item);
    } else if (key[0] == 'e' && item->has_record) {
        clear_input(manager);
        manager->editing = true;
    } else if (key[0] == 'p' || key[0] == 'l' || key[0] == 't') {
        const char *part = key[0] == 'p' ? "session" : key[0] == 'l' ? "log" : "recording";
        bool protected = key[0] == 'p' ? item->protected : key[0] == 'l' ? item->log_protected : item->recording_protected;
        char *args[] = {"manager", protected ? "unprotect" : "protect", id, (char *)part, NULL};
        (void)run_action(m, args, id, protected ? "Purge allowed for this item." : "Purge will keep this item.");
    } else if (key[0] == 's') {
        char *args[] = {"manager", item->saved ? "unsave" : "save", id, NULL};
        (void)run_action(m, args, id, "Updated saved status.");
    } else if (key[0] == 'r' || enter) { /* Enter on an ended process relaunches it, as r does */
        char *args[] = {"manager", "relaunch", id, m->active ? m->active->id : NULL, NULL};
        /* relaunched with a terminal: it becomes a pane, as a new terminal does */
        if (run_action(m, args, id, "Relaunched process.") && !m->panel) {
            struct pick pick;
            if (mux_record_pick(m, id, &pick) == PK_TTY && mux_launch_pick(m, &pick, PK_TTY)) close_for_pane(m);
        }
    }
}

/* A click on a list row selects it; a click on the selected row does what
 * Enter does. In playback, a press on the bar's row seeks. */
void mux_manager_mouse(struct mux *m, int b, int col, int row, bool release) {
    struct mux_manager *manager = m->manager;
    if (!manager || manager->export_step || (b & 64) != 0) return;
    if (!manager->player) {
        if (release || (b & 35) != 0 || manager->editing || !manager->list_rows) return;
        size_t at = manager->list_first + (size_t)(row - manager->list_top);
        if (row < manager->list_top || row >= manager->list_top + manager->list_rows || col < manager->list_x ||
            col >= manager->list_x + manager->list_w || at >= manager->count) return;
        m->dirty = true;
        if (at == manager->selected) {
            mux_manager_key(m, (const unsigned char *)"\r", 1);
            return;
        }
        manager->selected = at;
        manager->status[0] = '\0';
        read_selected_runs(m);
        return;
    }
    m->dirty = true;
    if (manager->dragging) recording_player_seek(manager->player, col);
    else if (!release && (b & 35) == 0) manager->dragging = recording_player_press(manager->player, row, col, m->now);
    if (release) manager->dragging = false;
}
