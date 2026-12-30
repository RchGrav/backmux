#include "mux_manager.h"
#include "compose_internal.h"
#include "backmux/app.h"
#include "mux_export.h"

static bool watch_inventory(struct backmux_event_watch *events, const struct backmux_store *store) {
    backmux_event_watch_init(events);
    if (!store) return true;
    if (!backmux_event_watch_add_dir(events, store->record_dir)) return false;
    return !strcmp(store->record_dir, store->log_dir) || backmux_event_watch_add_dir(events, store->log_dir);
}

static bool list_visible(const struct mux_manager *g) {
    return g && !g->playback_only && !g->player && !g->export_step && !g->editing && !g->naming;
}

static int live_commands(struct mux *m) {
    /* Neither a foreground process group change nor an argv change generates
     * a store event. Recheck only running rows on the visible tab. */
    struct mux_manager *g = m->manager;
    int64_t due = g->kinds_at + 1000 - m->now;
    bool live = false;
    for (size_t i = 0; i < g->count; i++) {
        if (g->kinds[i] != PK_TTY && g->kinds[i] != PK_SCROLL) continue;
        if (due > 0) return (int)due;
        live = true;
        char *command = g->command ? g->command[i] : NULL;
        if (mux_record_look(m, g->items[i].id, command, MANAGER_COMMAND_MAX) != g->kinds[i]) {
            mux_manager_reread(m);
            return 1000;
        }
    }
    if (!live) return -1;
    g->kinds_at = m->now;
    return 1000;
}

static int panel_loop(struct mux *m, struct backmux_event_watch *inventory, bool armed) {
    struct backmux_term_saved terminal;
    if (backmux_term_input_enter(STDIN_FILENO, BACKMUX_TERM_INPUT_RAW, &terminal) != 0) return -1;
    struct backmux_term_signals signals;
    backmux_term_signals_install(&signals, false);
    static const char enter[] = "\033[?1049h", leave[] = "\033[?1002l\033[?1006l\033[?1004l\033[0 q\033[?25h\033[?1049l";
    (void)backmux_write_all(STDOUT_FILENO, enter, sizeof(enter) - 1);
    int rc = 0;
    bool opening = true;
    while (m->fl == FL_MANAGER && !backmux_term_stop_signal()) {
        struct winsize ws;
        if (backmux_term_size(&ws) != 0) ws = (struct winsize){.ws_row = 24, .ws_col = 80};
        m->arows = m->trows = ws.ws_row;
        m->tcols = ws.ws_col;
        struct comp_want want = {.mouse = BACKMUX_MOUSE_DRAG};
        m->now = mux_mono_ms();
        bool list = list_visible(m->manager);
        int timeout = -1;
        if (list && armed) timeout = live_commands(m);
        if (list && !armed) mux_manager_look(m);
        if (comp_set_size(m->comp, m->trows, m->tcols) != 0) { rc = -1; break; }
        comp_begin(m->comp, NULL);
        m->comp->overlay = true;
        m->comp->layer = BM_RECORDS;
        mux_manager_draw(m, &want);
        /* Playback owns an immutable recorded image under the player controls. */
        if (m->manager && m->manager->player) m->comp->transient = true;
        if (mux_present_plain(m, &want) != 0) { rc = -1; break; }
        if (m->fl != FL_MANAGER) { rc = -1; break; }

        struct pollfd input[7] = {{.fd = STDIN_FILENO, .events = POLLIN},
                                  {.fd = mux_manager_search_fd(m), .events = POLLIN},
                                  {.fd = mux_manager_watch_fd(m), .events = POLLIN},
                                  {.fd = backmux_term_signal_fd(&signals), .events = POLLIN},
                                  {.fd = list ? inventory->watch_fd : -1, .events = POLLIN}};
        mux_export_fds(m, input + 5);
        /* Fall back when the filesystem lacks notifications or the signal
         * pipe could not be created. */
        if (((list && !armed) || input[3].fd < 0 || mux_export_needs_probe(m)) &&
            (timeout < 0 || timeout > MUX_LOOK_MS)) timeout = MUX_LOOK_MS;
        if (mux_manager_moving(m))
            timeout = (m->manager && m->manager->player && recording_player_moving(m->manager->player))
                          ? MUX_PLAY_FRAME_MS
                          : MUX_FRAME_MS;
        int ready = poll(input, sizeof(input) / sizeof(*input), timeout);
        if (ready < 0) {
            if (errno == EINTR) continue;
            rc = -1;
            break;
        }
        m->now = mux_mono_ms();
        mux_export_ready(m, input + 5);
        if (input[3].revents) backmux_term_signal_drain(&signals);
        if (input[4].revents) {
            (void)backmux_event_watch_drain(inventory);
            /* A new terminal's log can appear before its process record.
             * Follow the opening selection until the user takes control. */
            if (opening) m->manager->follow = true;
            mux_manager_reread(m);
        }
        if (input[2].revents) mux_manager_growth(m);
        if (!input[0].revents) continue;
        unsigned char key[4096];
        ssize_t size = read(STDIN_FILENO, key, sizeof(key));
        if (size < 0 && errno == EINTR) continue;
        if (size <= 0) break;
        opening = false;
        m->now = mux_mono_ms();
        if (mux_handle_input(m, key, (size_t)size)) break;
    }
    (void)backmux_write_all(STDOUT_FILENO, leave, sizeof(leave) - 1);
    backmux_term_input_restore(&terminal);
    backmux_term_reraise_stop();
    backmux_term_signals_restore(&signals);
    return rc;
}

static int open_panel(const struct backmux_store *store, const char *path, uint64_t run, uint64_t at, const char *text) {
    if (!isatty(STDIN_FILENO) || !isatty(STDOUT_FILENO)) { errno = ENOTTY; return -1; }
    struct mux *m = calloc(1, sizeof(*m));
    if (!m) return -1;
    m->store = store;
    m->fl = FL_MANAGER;
    m->panel = true;
    m->now = mux_mono_ms();
    m->comp = comp_new();
    struct backmux_event_watch inventory;
    bool armed = watch_inventory(&inventory, store);
    bool ready = false;
    if (path) ready = mux_manager_open_player(m, path, run);
    else { mux_manager_open(m, NULL); ready = m->manager != NULL; }
    if (ready && at) ready = recording_player_time(m->manager->player, at, text);
    int rc = ready && m->comp ? panel_loop(m, &inventory, armed) : -1;
    int error = errno;
    backmux_event_watch_close(&inventory);
    mux_manager_close(m);
    mux_export_forget(m);
    bm_present_drop(m->presenter);
    comp_free(m->comp);
    free(m);
    if (rc < 0) errno = error;
    return rc;
}

int backmux_play_recording(const char *path, uint64_t run) {
    return open_panel(NULL, path, run, 0, NULL);
}

int backmux_play_line(const char *path, uint64_t run, uint64_t at, const char *text) {
    return open_panel(NULL, path, run, at, text);
}

int backmux_open_record_manager(const struct backmux_store *store) {
    return open_panel(store, NULL, 0, 0, NULL);
}
