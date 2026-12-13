#include "mux_manager.h"
#include "mux_export.h"

static int panel_loop(struct mux *m) {
    struct backmux_term_saved terminal;
    if (backmux_term_input_enter(STDIN_FILENO, BACKMUX_TERM_INPUT_RAW, &terminal) != 0) return -1;
    struct backmux_term_signals signals;
    backmux_term_signals_install(&signals, false);
    static const char enter[] = "\033[?1049h", leave[] = "\033[?1002l\033[?1006l\033[0 q\033[?25h\033[?1049l";
    (void)backmux_write_all(STDOUT_FILENO, enter, sizeof(enter) - 1);
    char *buffer = NULL;
    size_t capacity = 0;
    int rc = 0;
    while (m->fl == FL_MANAGER && !backmux_term_stop_signal()) {
        struct winsize ws;
        if (backmux_term_size(&ws) != 0) ws = (struct winsize){.ws_row = 24, .ws_col = 80};
        m->arows = m->trows = ws.ws_row;
        m->tcols = ws.ws_col;
        struct comp_want want = {0};
        size_t len = 0;
        m->now = mux_mono_ms();
        mux_export_tick(m);
        /* a process that started or ended while the list is up */
        if (m->manager) mux_manager_look(m);
        if (comp_set_size(m->comp, m->trows, m->tcols) != 0) { rc = -1; break; }
        comp_begin(m->comp, NULL);
        mux_manager_draw(m, &want);
        if (comp_flush(m->comp, &want, &buffer, &len, &capacity) != 0 ||
            (len && backmux_write_all(STDOUT_FILENO, buffer, len) != 0)) { rc = -1; break; }
        if (m->fl != FL_MANAGER) { rc = -1; break; }

        struct pollfd input[] = {{.fd = STDIN_FILENO, .events = POLLIN},
                                 {.fd = mux_manager_search_fd(m), .events = POLLIN},
                                 {.fd = mux_manager_watch_fd(m), .events = POLLIN}};
        int ready = poll(input, 3, mux_manager_moving(m) ? MUX_FRAME_MS : MUX_LOOK_MS);
        if (ready < 0 && errno != EINTR) { rc = -1; break; }
        if (ready <= 0) continue;
        if (input[2].revents) mux_manager_growth(m);
        if (!input[0].revents) continue;
        unsigned char key[4096];
        ssize_t size = read(STDIN_FILENO, key, sizeof(key));
        if (size <= 0) break;
        m->now = mux_mono_ms();
        if (mux_handle_input(m, key, (size_t)size)) break;
    }
    free(buffer);
    (void)backmux_write_all(STDOUT_FILENO, leave, sizeof(leave) - 1);
    backmux_term_input_restore(&terminal);
    backmux_term_reraise_stop();
    backmux_term_signals_restore(&signals);
    return rc;
}

static int open_panel(const struct backmux_store *store, const char *path, uint64_t run, uint64_t line) {
    if (!isatty(STDIN_FILENO) || !isatty(STDOUT_FILENO)) { errno = ENOTTY; return -1; }
    struct mux *m = calloc(1, sizeof(*m));
    if (!m) return -1;
    m->store = store;
    m->fl = FL_MANAGER;
    m->panel = true;
    m->now = mux_mono_ms();
    m->comp = comp_new();
    bool ready = false;
    if (path) ready = mux_manager_open_player(m, path, run);
    else { mux_manager_open(m); ready = m->manager != NULL; }
    if (ready && line) ready = recording_player_line(m->manager->player, line);
    int rc = ready && m->comp ? panel_loop(m) : -1;
    mux_manager_close(m);
    mux_export_forget(m);
    comp_free(m->comp);
    free(m);
    return rc;
}

int backmux_play_recording(const char *path, uint64_t run) {
    return open_panel(NULL, path, run, 0);
}

int backmux_play_line(const char *path, uint64_t run, uint64_t line) {
    return open_panel(NULL, path, run, line);
}

int backmux_open_record_manager(const struct backmux_store *store) {
    return open_panel(store, NULL, 0, 0);
}
