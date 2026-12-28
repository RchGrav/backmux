/* Console operations for the Rust compositor loop in backmux-app. */
#include "mux.h"
#include "backmux/app.h"
#include "backmux/app_web.h"
#include "backmux/app_launcher.h"
#include "mux_export.h"
#include "bus.h"
#include "mux_share.h"
#include "mux_approval.h"
#include "mux_links.h"
#include "mux_fx.h"

bool g_bar = true;  /* prefix b: the bar along the bottom */
bool g_info = true; /* prefix i, or Info on the bar: every pane's name bar and stats */
bool g_slide = true; /* pane slides and movements; config slide off or Bar Slide turns them off */
int g_motion_percent = 100;

void backmux_console_set_slide(bool on) {
    g_slide = on;
}
char g_locked[MUX_MAX_PANES][ID_STR_LEN];

/* ---- the loop ---------------------------------------------------------- */

/* The connection closing just after the detach keys is the detach (as in
 * plain attach, attach.c). */
#define MUX_DETACH_MS 2000

static bool detaching(const struct mux *m, const struct pane *p) {
    return p->detach_ms && m->now - p->detach_ms < MUX_DETACH_MS;
}

static void drop_ended(struct mux *m) {
    bool any = false;
    char back[ID_STR_LEN] = "";
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (p && p->ended) {
            struct pane *to = m->active == p ? mux_back_of(m, p) : NULL;
            if (to) snprintf(back, sizeof(back), "%s", to->id);
            bool detached = detaching(m, p);
            if (!detached && mux_play_on(m, p)) continue;
            if (detached && mux_pane_here(m) == 1) {
                /* the last pane let go: leave the terminal cleanly */
                mux_fx_on_last_detach(m);
                backmux_console_note_detached(NULL);
            } else if (detached) {
                mux_fx_on_pane_detach(m, p);
            } else {
                /* A missing endpoint confirms console closure, not process exit.
                 * An existing endpoint may belong to a replacement attach. A
                 * linked machine's process says only that its connection ended:
                 * it ended, or a terminal there or on another machine took it. */
                if (p->machine[0]) mux_notice(m, "%s: the connection to %s ended", p->name, p->machine);
                else if (!backmux_path_exists(p->sock)) mux_notice(m, "%s: console closed", p->name);
            }
            if (!detached && !p->machine[0]) mux_links_note_place(m, p->id, i, p->name); /* another machine took it */
            char restore[ID_STR_LEN] = "";
            if (p->id[0] && bm_zoom_on_pane_gone(m->zoom_peek, p->id, restore, sizeof(restore)) && restore[0])
                snprintf(back, sizeof(back), "%s", restore);
            mux_fx_on_pane_gone(m, p->id);
            mux_base_remove(m, p);
            mux_pane_forget(m, p);
            mux_pane_free(p);
            any = true;
            i = -1; /* the window may have closed up: look again from the start */
        }
    }
    if (any) {
        mux_settle(m);
        m->last_pane_closed = mux_pane_here(m) == 0;
    }
    for (int i = 0; back[0] && i < MUX_SLOTS; i++) /* the pane it was opened from, by backmux NAME */
        if (m->base[i] && !m->base[i]->ended && !strcmp(m->base[i]->id, back)) mux_set_focus(m, m->base[i]), back[0] = '\0';
}

/* The one pane left is a linked machine's process: plain attach cannot
 * reach it, so the terminal stays. */
static bool last_is_linked(const struct mux *m) {
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i] && m->base[i]->rfd >= 0) return m->base[i]->machine[0] != '\0';
    return false;
}

struct bm_console {
    struct mux mux;
    struct backmux_term_signals signals;
    int input, requests, changes_fd, web_fd, scroll_fd, todo_start, todo_count, link_start, link_count, chat_start, chat_count, bus_start, bus_count;
    int activity, activity_guard, icons, image;
    bool input_handed_off;
};

static void fold_due(int64_t *slot, int64_t due) {
    if (due >= 0 && (*slot < 0 || due < *slot)) *slot = due;
}

int bm_console_open(struct bm_console **out, struct bm_windows *windows, size_t *fd_cap, size_t *pane_cap,
                    const struct backmux_store *store, const char *chat_name, const char *first_sock,
                    unsigned char cmd, const unsigned char *rest, size_t rest_len) {
    *out = NULL;
    struct bm_console *console = calloc(1, sizeof(*console));
    if (!console) return 1;
    struct mux *m = &console->mux;
    m->windows = windows;
    m->store = store;
    m->workspace_started = mux_mono_ms();
    backmux_event_watch_init(&m->requests);
    snprintf(m->me, sizeof(m->me), "%s", chat_name ? chat_name : "");
    unsigned char keys[8];
    bool two = backmux_console_get_detach_keys(keys, sizeof(keys)) == 2;
    m->prefix = two ? keys[0] : KEY_PREFIX;
    m->detach_key = two ? keys[1] : BACKMUX_DETACH_KEY_DEFAULT;
    m->comp = comp_new();
    m->feedback = bm_feedback_new();
    m->chat_hist = bm_chat_history_open();
    m->zoom_peek = bm_zoom_peek_open();
    mux_ui_managers_open(m);
    m->fx = mux_fx_new(m);
    m->now = mux_mono_ms();
    m->resident = backmux_console_is_resident();
    m->sys_cpu = -1;
    struct winsize ws;
    if (backmux_term_size(&ws) == 0 && ws.ws_row && ws.ws_col) {
        m->trows = ws.ws_row;
        m->tcols = ws.ws_col;
    } else {
        m->trows = 24;
        m->tcols = 80;
    }
    m->arows = m->trows;
    comp_set_size(m->comp, m->trows, m->tcols);
    comp_invalidate(m->comp);
    mux_arm_requests(m); /* watch chat/inbox/links before any initial read */
    m->chat_dirty = true;
    if (m->me[0]) m->inbox_off = backmux_inbox_size(store, m->me);
    if (m->me[0]) {
        struct chat_host host = {
            .screen = NULL, .master = -1, .store = store, .run_id = NULL, .program = true,
            .person = m->me, .app = m, .to_app = mux_chat_to_app, .app_pointer = mux_chat_pointer,
            .lead = m->prefix, .key = 'c', /* what its tips name: Ctrl-Space c */
        };
        m->chat = chat_new(&host);
        if (m->chat) {
            chat_set_on_sent(m->chat, mux_on_sent);
            chat_set_float_mgr(m->chat, m->floats);
            chat_ready(m->chat, m->trows, m->tcols, m->now);
        }
    }

    /* the process this started on: its record names it */
    char first_id[ID_STR_LEN] = "", first_name[ALIAS_MAX_LEN + 1] = "";
    mux_identify_first_sock(store->record_dir, first_sock, first_id, sizeof(first_id),
                            first_name, sizeof(first_name));
    const char *why = NULL;
    backmux_term_signals_install(&console->signals, true);
    mux_share_open(m); /* joins the machine's map first: the first pane opens in this terminal's zone */
    mux_approval_scan(m); /* startup scan only; live updates arrive over the bus */
    struct pane *first = mux_pane_open(first_id[0] ? first_id : "", first_name[0] ? first_name : "process", first_sock, m->trows, m->tcols, &why);
    if (!first) {
        mux_share_close(m);
        backmux_term_signals_restore(&console->signals);
        chat_free(m->chat);
        bm_chat_history_close(m->chat_hist);
        bm_zoom_peek_close(m->zoom_peek);
        mux_ui_managers_close(m);
        mux_fx_free(m->fx);
        comp_free(m->comp);
        bm_feedback_free(m->feedback);
        for (int z = 0; z < MUX_ZONES; z++) mux_split_clear(&m->splits[z]);
        mux_approval_free(m);
        free(console);
        return 3;
    }
    console->activity = m->bus ? -1 : bus_activity_open(store, &console->activity_guard);
    *out = console;
    m->watermarks = bm_watermarks_new();
    *fd_cap = 19 + 8 + CHAT_MAX_OUTBOUND + BUS_POLL_FDS;
    *pane_cap = MUX_MAX_PANES;
    m->changes = bm_changes_open(store->base);
    char init_cwd[BACKMUX_PATH_MAX] = "";
    if (first && first->pid > 0) (void)backmux_proc_cwd(first->pid, init_cwd, sizeof(init_cwd));
    m->todo = bm_todo_open(store->base, init_cwd[0] ? init_cwd : NULL);
    m->web = bm_web_open(store->base, init_cwd[0] ? init_cwd : NULL);
    m->launcher = bm_launcher_open(store->base, init_cwd[0] ? init_cwd : NULL);
    if (m->todo) {
        char note[192];
        if (bm_todo_take_notice(m->todo, note, sizeof(note)) > 0) mux_notice(m, "%s", note);
    }
    m->comp_cap = bm_comp_capture_open(store->base, backmux_console_home(), m->trows, m->tcols);
    (void)mux_add_pane(m, first);
    mux_pane_identify(m, first);
    mux_refresh_stats(m);
    mux_relayout(m); /* resident: the bar and the name bar from the first frame */
    if (!first->agent[0]) m->app = first;
    if (m->chat) chat_set_screen(m->chat, first->scr, first->name);
    /* Inline, the terminal shows this pane's screen already (and the
     * person's lines above where the launch began): start from that, so
     * chat paints only its own window instead of wiping the screen. */
    if (backmux_console_was_inline()) {
        struct backmux_snapshot snap;
        if (backmux_screen_snapshot(first->scr, &snap) == 0) {
            comp_assume(m->comp, &snap);
            backmux_snapshot_free(&snap);
            m->assumed = true;
        }
    }
    if (cmd == BACKMUX_MUX_CMD_SCROLLBACK) mux_scroll_enter(m, -1); /* handed over by Shift-PgUp or the prefix then PgUp */
    else if (cmd && !(m->resident && cmd == 'c') && mux_command(m, cmd) == 1) return BM_DETACH;
    /* The first terminal's shell joins its zone's default layout, if any. */
    if (m->resident && mux_share_first(m)) mux_layout_autoload(m, first);
    mux_links_start(m); /* the links to linked machines run while any terminal does (one each) */
    if (m->resident && m->chat) chat_put_away(m->chat);
    if (rest_len && mux_handle_input(m, rest, rest_len) == 1) return BM_DETACH;
    if (m->fx && m->fx->fx_enabled) mux_fx_ask_colors(m);
    if (m->resident || !cmd) mux_fx_on_attach(m, first->machine[0] != '\0');
    return BM_WAIT;
}

int bm_console_prepare(struct bm_console *console, struct bm_wait *wait, struct pollfd *pfds,
                       struct bm_pane_io *panes, char *handback, size_t hn) {
    struct mux *m = &console->mux;
    struct winsize ws;
    m->now = mux_mono_ms();
    bool was_dirty = m->dirty;
    bool pace_output = m->dirty && m->output_only_dirty;
    m->dirty = false;
    m->output_only_dirty = false;
    int stop = backmux_term_stop_signal();
    if (stop) return 128 + stop;
    if (backmux_term_take_resized() && backmux_term_size(&ws) == 0 && ws.ws_row && ws.ws_col) {
        mux_motion_cancel(m);
        mux_slide_stop(m);
        m->trows = ws.ws_row;
        m->tcols = ws.ws_col;
        comp_set_size(m->comp, m->trows, m->tcols);
        mux_fit_zoom_on_resize(m);
        mux_relayout(m); /* chat too, clear of the bar */
        mux_fx_on_resize(m);
    }
    (void)backmux_term_take_interrupt(); /* Ctrl-C arrives as a key for the focused pane */
    drop_ended(m);
    if (mux_fx_detach_ready(m)) return BM_DETACH;
    if (m->last_pane_closed && mux_pane_here(m)) m->last_pane_closed = false;
    bool leaving = m->fl != FL_MANAGER && !mux_pane_here(m) && (m->last_pane_closed || !mux_share_keeps_open(m));
    if (leaving && !mux_fx_close_holding(m)) return 0;
    /* Only a terminal exit hands input to the caller. A pane closing in a
     * resident console or another shared zone must leave raw input intact. */
    bool handoff = leaving || (m->fx && m->fx->screen.role == MUX_FX_DETACH);
    if (console->input_handed_off != handoff) {
        backmux_term_input_handoff(&g_console_term.saved, handoff);
        console->input_handed_off = handoff;
    }
    /* One pane left and nothing floating: back to plain attach, unless resident. */
    if (!m->resident && !m->export_job && (!m->comp_cap || bm_comp_capture_mode(m->comp_cap) == 0) && mux_pane_here(m) == 1 && !last_is_linked(m) && m->fl == FL_NONE && !m->lead && m->mode == MODE_NONE && !m->help && !m->settings_ui.open && !m->dismiss_press &&
        m->prompt == PROMPT_NONE && m->now >= m->notice_until && !mux_is_zoomed(m) && !m->play && !m->scroll && !mux_panels_shown(m) &&
        !mux_changes_open(m) && !mux_todo_open(m) && !mux_web_open(m) && !mux_launcher_open(m) && bm_float_shelf_count(m->floats) == 0 && !mux_approval_active(m) && !mux_fx_keeps_mux(m) && !(m->chat && chat_on_screen(m->chat, m->now))) {
        /* the one pane left: windows keep their numbers, so it need not
         * be in the first */
        struct pane *p = NULL;
        for (int i = 0; i < MUX_SLOTS && !p; i++)
            if (m->base[i] && m->base[i]->rfd >= 0) p = m->base[i];
        if (!p) return 0;
        /* Not while its detach keys are with its broker: its closing
         * then ends the attach (drop_ended). */
        if (!detaching(m, p)) {
            /* the last frame, with nothing over the program: inline
             * nothing repaints after this, so nothing of chat may be
             * left on it */
            m->dirty = true;
            mux_render(m);
            snprintf(handback, hn, "%s", p->sock);
            backmux_console_set_attached_name(p->name); /* a detach names it */
            /* The mouse reporting this compositor asked for goes off
             * before plain attach takes over: until the program's own
             * repaint arrives, every movement would be typed into it. */
            struct backmux_screen_modes pmodes = {0};
            backmux_screen_modes(p->scr, &pmodes);
            (void)backmux_write_all(STDOUT_FILENO, "\033[?1000l\033[?1002l\033[?1003l\033[?1006l", 32);
            if (!pmodes.focus_report) (void)backmux_write_all(STDOUT_FILENO, "\033[?1004l", 8);
            (void)mux_pane_frame(p, CONSOLE_FRAME_DETACH, NULL, 0);
            mux_share_hand_back(m, p);
            return BM_HANDBACK;
        }
    }
    /* Fall back to the existing chat refresh on filesystems without
     * directory events. Subscribe before the first request check. */
    mux_motion_tick(m);
    if (!bm_feedback_busy(m->feedback) && !wait->requested_zone && (wait->request_pending || !m->requests.watching_path)) {
        mux_serve_requests(m, &wait->requested_zone);
        if (wait->requested_zone) wait->zone_deadline = m->now + 10000;
        wait->request_pending = false;
    }
#ifdef __APPLE__
    if (m->requests.paths_changed) mux_arm_requests(m);
#endif
    mux_chat_look(m);
    mux_links_follow(m);
    m->chat_dirty = false;
    if (mux_decorated(m) && (mux_bar_on(m) || mux_info_on(m)) && !mux_selecting(m)) mux_refresh_stats(m);
    if (!mux_selecting(m)) mux_fx_weather_tick(m);
    int hold = 0;
    if (!m->dirty && was_dirty) {
        m->dirty = true;
        if (pace_output && !mux_play_moving(m) && m->last_render_ms > 0 && m->now - m->last_render_ms < MUX_FRAME_MS) {
            hold = (int)(MUX_FRAME_MS - (m->now - m->last_render_ms));
            m->output_only_dirty = true;
        }
    }
    mux_share_sync(m);
    if (wait->requested_zone) {
        int z = wait->requested_zone - 1;
        bool changed = mux_view_zone(m) != z;
        bool confirmed = !changed && mux_share_zone_confirmed(m, z);
        if (confirmed || changed || !m->bus || m->now >= wait->zone_deadline) {
            bm_workspace_zone_reply(m, m->workspace_started, confirmed);
            wait->requested_zone = 0;
        }
    }
    if (hold && mux_fx_needs_frame(m)) hold = 0;
    if (!hold) mux_render(m);

    size_t nf = 0;
    pfds[nf++] = (struct pollfd){.fd = mux_play_search_fd(m), .events = POLLIN};
    pfds[nf++] = (struct pollfd){.fd = mux_manager_search_fd(m), .events = POLLIN};
    pfds[nf++] = (struct pollfd){.fd = mux_play_watch_fd(m), .events = POLLIN};
    pfds[nf++] = (struct pollfd){.fd = mux_manager_watch_fd(m), .events = POLLIN};
    /* A resize during rendering has already interrupted the compositor
     * before it starts waiting. The pipe keeps that notification pending. */
    pfds[nf++] = (struct pollfd){.fd = backmux_term_signal_fd(&console->signals), .events = POLLIN};
    mux_export_fds(m, pfds + nf);
    nf += 2;
    pfds[nf++] = (struct pollfd){.fd = m->fx && m->fx->monitoring ? bm_weather_fd() : -1, .events = POLLIN};
    console->image = (int)nf;
    pfds[nf++] = (struct pollfd){.fd = bm_image_fd(m->image), .events = POLLIN};
    console->icons = (int)nf;
    pfds[nf++] = (struct pollfd){.fd = bm_watermarks_fd(m->watermarks), .events = POLLIN};
    console->input = -1;
    if (!mux_fx_exiting(m)) { /* preserve stdin for the outer shell during exit animations */
        console->input = (int)nf;
        pfds[nf++] = (struct pollfd){.fd = STDIN_FILENO, .events = POLLIN};
    }
    console->requests = -1;
    if (m->requests.watch_fd >= 0) {
        console->requests = (int)nf;
        pfds[nf++] = (struct pollfd){.fd = m->requests.watch_fd, .events = POLLIN};
    }
    console->changes_fd = -1;
    int cfd = m->changes ? bm_changes_watch_fd(m->changes) : -1;
    if (cfd >= 0) {
        console->changes_fd = (int)nf;
        pfds[nf++] = (struct pollfd){.fd = cfd, .events = POLLIN};
    }
    console->todo_start = (int)nf;
    console->todo_count = m->todo ? (int)bm_todo_poll_fds(m->todo, pfds + nf, 2) : 0;
    nf += console->todo_count;
    console->web_fd = -1;
    int wfd = m->web ? bm_web_watch_fd(m->web) : -1;
    if (wfd >= 0) { console->web_fd = (int)nf; pfds[nf++] = (struct pollfd){.fd = wfd, .events = POLLIN}; }
    console->scroll_fd = -1;
    int sfd = mux_scroll_watch_fd(m);
    if (sfd >= 0) { console->scroll_fd = (int)nf; pfds[nf++] = (struct pollfd){.fd = sfd, .events = POLLIN}; }
    console->link_start = (int)nf;
    console->link_count = mux_link_wait_poll_fds(m, pfds + nf, 8);
    nf += console->link_count;
    wait->pane_count = 0;
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (!p || p->ended || p->rfd < 0) continue;
        if (wait->pane_count == MUX_MAX_PANES) return 1;
        panes[wait->pane_count++] = (struct bm_pane_io){
            .slot = i, .read_fd = p->rfd, .write_fd = mux_pane_writing(p) ? p->wfd : -1,
        };
    }
    console->chat_start = (int)nf;
    console->chat_count = m->chat ? chat_poll_fds(m->chat, pfds + nf, CHAT_MAX_OUTBOUND + 1) : 0;
    nf += console->chat_count;
    console->bus_start = (int)nf;
    console->bus_count = bus_poll_fds(m->bus, pfds + nf, BUS_POLL_FDS);
    if (console->activity >= 0) {
        pfds[nf] = (struct pollfd){.fd = console->activity, .events = POLLIN};
        console->bus_count = 1;
    }
    wait->fd_count = nf + console->bus_count;
    bool play_moving = mux_play_moving(m);
    bool moving = (!hold && m->dirty) || mux_floats_step(m) || play_moving || mux_manager_moving(m) || (m->chat && chat_moving(m->chat));
    wait->refresh = play_moving ? MUX_PLAY_FRAME_MS : moving ? MUX_FRAME_MS : (!m->requests.watching_path ? MUX_LOOK_MS : -1);
    if (mux_export_needs_probe(m)) fold_due(&wait->refresh, MUX_LOOK_MS);
    if (m->todo) fold_due(&wait->refresh, bm_todo_due_ms(m->todo));
    fold_due(&wait->refresh, mux_play_due(m));
    if (m->me[0]) fold_due(&wait->refresh, m->next_look > m->now ? m->next_look - m->now : 0);
    if (mux_decorated(m) && (mux_bar_on(m) || mux_info_on(m)) && !mux_selecting(m))
        fold_due(&wait->refresh, m->next_stats > m->now ? m->next_stats - m->now : 0);
    for (int i = 0; i < MUX_SLOTS; i++) {
        const struct pane *p = m->base[i];
        if (p && p->ended && detaching(m, p))
            fold_due(&wait->refresh, p->detach_ms + MUX_DETACH_MS - m->now);
    }
    wait->scroll = mux_scroll_due(m);
    wait->link = mux_link_wait_due(m);
    wait->flash = mux_zone_panel_due(m);
    if (m->now < m->notice_until) fold_due(&wait->flash, m->notice_until - m->now);
    wait->chat = m->chat ? chat_due_in(m->chat, m->now) : -1;
    wait->hold = hold ? hold : -1;
    wait->bus = bus_due_in(m->bus, m->now);
    wait->approval = mux_approval_due(m);
    wait->effect = mux_fx_due_in(m);
    /* Deadlines start at frame preparation. Rendering already spent part
     * of that interval. Pane output batching must not delay animation. */
    if (wait->effect > 0) {
        int64_t elapsed = mux_mono_ms() - m->now;
        wait->effect = elapsed < wait->effect ? wait->effect - elapsed : 0;
    }
    wait->motion = bm_feedback_due(m->feedback, m->now);
    return BM_WAIT;
}

int bm_console_dispatch(struct bm_console *console, struct bm_wait *wait, struct pollfd *pfds,
                        const struct bm_pane_io *panes, bool ready, int64_t now, bool probe) {
    struct mux *m = &console->mux;
    m->now = now;
    if (ready && pfds[2].revents) mux_play_growth(m);
    if (ready && pfds[3].revents) mux_manager_growth(m);
    if (ready && pfds[4].revents) backmux_term_signal_drain(&console->signals);
    mux_export_ready(m, pfds + 5);
    if (ready && pfds[console->icons].revents && bm_watermarks_ready(m->watermarks)) {
        mux_fx_ask_colors(m);
        m->dirty = true;
    }
    if (ready && pfds[7].revents && m->fx) {
        bm_weather_received();
        m->fx->sky_at = 0;
    }
    if (ready && (pfds[0].revents || pfds[1].revents)) m->dirty = true;
    if (m->bus) bus_poll_done(m->bus, pfds + console->bus_start, ready ? console->bus_count : 0, m->now);
    else if (ready && console->activity >= 0 && (pfds[console->bus_start].revents & POLLIN)) {
        char notice[BUS_ACTIVITY_SIZE];
        if (read(console->activity, notice, sizeof(notice)) == sizeof(notice) &&
            !notice[sizeof(notice) - 1] && !strncmp(notice, "activity ", 9))
            mux_pane_activity(m, notice + 9);
    }
    if (ready && console->requests >= 0 && pfds[console->requests].revents) {
        (void)backmux_event_watch_drain(&m->requests);
        wait->request_pending = true;
        m->chat_dirty = true;
    }
    if (ready && console->changes_fd >= 0 && (pfds[console->changes_fd].revents & (POLLIN | POLLERR | POLLHUP))) {
        if (m->changes && bm_changes_on_watch_ready(m->changes)) m->dirty = true;
    }
    if (ready && console->web_fd >= 0 && (pfds[console->web_fd].revents & (POLLIN | POLLERR | POLLHUP))) {
        if (m->web && bm_web_on_ready(m->web)) m->dirty = true;
    }
    if (ready && console->scroll_fd >= 0 && (pfds[console->scroll_fd].revents & (POLLIN | POLLERR | POLLHUP)))
        mux_scroll_growth(m);
    if (ready && console->todo_count > 0 && m->todo) {
        bool hit = false;
        for (int ti = 0; ti < console->todo_count; ti++)
            if (pfds[console->todo_start + ti].revents & (POLLIN | POLLERR | POLLHUP)) hit = true;
        if (hit && bm_todo_on_ready(m->todo, m->now)) {
            char note[192];
            if (bm_todo_take_notice(m->todo, note, sizeof(note)) > 0) mux_notice(m, "%s", note);
            m->dirty = true;
        }
    }
    mux_play_tick(m);
    mux_link_wait_tick(m);
    if (m->chat) {
        if (ready && console->chat_count > 0) chat_poll_done(m->chat, pfds + console->chat_start, console->chat_count, m->now);
        chat_tick(m->chat, m->now);
        if (chat_wants_frame(m->chat)) m->dirty = true;
    }
    if (!ready && !mux_selecting(m)) {
        m->dirty = true;
        m->output_only_dirty = false;
    }
    bool ui_dirty = m->dirty && !m->output_only_dirty;
    bool pane_dirty = false;
    for (size_t i = 0; i < wait->pane_count; i++) {
        const struct bm_pane_io *io = &panes[i];
        struct pane *p = m->base[io->slot];
        /* A bus message may have moved the pane since prepare. */
        if (!p || io->read_fd != p->rfd) continue;
        if (io->writable && io->write_fd == p->wfd) mux_pane_flush(p);
        if (!io->readable && !(probe && p->rfd != p->wfd)) continue;
        if (mux_pane_drain(m, p)) pane_dirty = true;
        if (p->ended) ui_dirty = true;
    }
    if (ready) {
        if (console->input >= 0 && (pfds[console->input].revents & (POLLIN | POLLHUP | POLLERR))) {
            unsigned char buf[4096];
            ssize_t k = read(STDIN_FILENO, buf, sizeof(buf));
            if (k > 0) {
                mux_motion_cancel(m);
                ui_dirty = true;
                if (mux_handle_input(m, buf, (size_t)k) == 1) return BM_DETACH;
            } else if (k == 0) {
                return BM_DETACH;
            }
        }
        if (pfds[console->image].revents && pfds[console->image].fd == bm_image_fd(m->image)) {
            mux_image_done(m, false);
            ui_dirty = true;
        }
    }
    if (ui_dirty) {
        m->dirty = true;
        m->output_only_dirty = false;
    } else if (pane_dirty) {
        m->dirty = true;
        m->output_only_dirty = true;
    }
    return BM_WAIT;
}

static void detach_all(struct mux *m) {
    /* Detach: every pane lets go; every process keeps running. */
    backmux_console_note_detached(NULL);
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i] && m->base[i]->rfd >= 0) /* a pane of another terminal's zone was not shown here */
            (void)mux_pane_frame(m->base[i], CONSOLE_FRAME_DETACH, NULL, 0);
}

void bm_console_close(struct bm_console *console, int result) {
    struct mux *m = &console->mux;
    const struct backmux_store *store = m->store;
    if (result == BM_DETACH) detach_all(m);
    mux_motion_cancel(m);
    backmux_term_signals_restore(&console->signals);
    mux_play_leave(m);
    mux_image_done(m, true);
    mux_manager_close(m);
    if (m->changes) { bm_changes_close(m->changes); m->changes = NULL; }
    if (m->todo) { bm_todo_close(m->todo); m->todo = NULL; }
    if (m->web) { bm_web_close(m->web); m->web = NULL; }
    if (m->launcher) { bm_launcher_close(m->launcher); m->launcher = NULL; }
    if (m->comp_cap) { bm_comp_capture_close(m->comp_cap); m->comp_cap = NULL; }
    mux_export_forget(m);
    mux_slide_stop(m);
    mux_copy_cancel(m);
    mux_scroll_leave(m);
    mux_link_wait_drop(m);
    for (int i = 0; i < MUX_SLOTS; i++) mux_pane_free(m->base[i]);
    mux_chat_release(m);
    chat_free(m->chat);
    bm_chat_history_close(m->chat_hist);
    m->chat_hist = NULL;
    bm_zoom_peek_close(m->zoom_peek);
    m->zoom_peek = NULL;
    mux_ui_managers_close(m);
    mux_approval_free(m);
    mux_fx_free(m->fx);
    backmux_event_watch_close(&m->requests);
    mux_share_close(m);
    bus_activity_close(store, console->activity, console->activity_guard);
    comp_free(m->comp);
    bm_feedback_free(m->feedback);
    bm_watermarks_free(m->watermarks);
    char mux_path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(mux_path, sizeof(mux_path), "%s/chat/mux.%d", store->base, (int)getpid()) == 0)
        unlink(mux_path);
    if (backmux_checked_snprintf(mux_path, sizeof(mux_path), "%s/chat/mux.%d.lock", store->base, (int)getpid()) == 0)
        unlink(mux_path);
    free(m->borders.cell);
    for (int z = 0; z < MUX_ZONES; z++) mux_split_clear(&m->splits[z]);
    free(console);
    if (result > 128) {
        backmux_console_term_release();
        backmux_term_reraise_stop();
    }
}

struct bm_comp_capture *bm_console_capture(struct bm_console *console) {
    return console ? console->mux.comp_cap : NULL;
}

int bm_console_inject_input(struct bm_console *console, const unsigned char *bytes, size_t len) {
    if (!console || !bytes || !len) return 0;
    struct mux *m = &console->mux;
    mux_motion_cancel(m);
    int rc = mux_handle_input(m, bytes, len);
    m->dirty = true;
    return rc;
}

void bm_console_inject_resize(struct bm_console *console, int rows, int cols) {
    if (!console || rows <= 0 || cols <= 0) return;
    struct mux *m = &console->mux;
    if (rows > BACKMUX_TERM_MAX_DIM) rows = BACKMUX_TERM_MAX_DIM;
    if (cols > BACKMUX_TERM_MAX_DIM) cols = BACKMUX_TERM_MAX_DIM;
    mux_motion_cancel(m);
    mux_slide_stop(m);
    m->trows = rows;
    m->tcols = cols;
    comp_set_size(m->comp, m->trows, m->tcols);
    mux_fit_zoom_on_resize(m);
    mux_relayout(m);
    mux_fx_on_resize(m);
    m->dirty = true;
}
