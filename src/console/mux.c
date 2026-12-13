/* console/mux.c - the compositor's loop: panes read, input dispatched,
 * frames drawn, until the last pane goes. The rest of the compositor is the
 * mux_*.c files; mux.h says which does what. */
#include "mux.h"
#include "mux_export.h"
#include "bus.h"
#include "mux_share.h"
#include "mux_approval.h"
#include "mux_links.h"
#include "mux_fx.h"

bool g_bar = true;  /* prefix f: the bar along the bottom */
bool g_info = true; /* prefix i, or Info on the bar: every pane's name bar and stats */
bool g_slide = true; /* pane slides and movements; config slide off or Bar Slide turns them off */
double g_motion_scale = 1.0; /* motion.h speed multiplier (fx-speed: slow=2.0, medium=1.0, fast=0.5) */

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
                /* the last pane let go: the terminal is left, and says so */
                mux_fx_on_last_detach(m);
                backmux_console_note_detached(NULL);
                backmux_console_note_detached(p->name);
            } else if (detached) {
                mux_fx_on_pane_detach(m, p);
            } else {
                if (p->detach_ms == 0 && p->visible && m->fx && m->fx->fx_enabled && m->fx->fx_kill)
                    mux_fx_on_close(m, p);
                /* A missing endpoint confirms console closure, not process exit.
                 * An existing endpoint may belong to a replacement attach. A
                 * linked machine's process says only that its connection ended:
                 * it ended, or a terminal there or on another machine took it. */
                if (p->machine[0]) mux_notice(m, "%s: the connection to %s ended", p->name, p->machine);
                else if (!backmux_path_exists(p->sock)) mux_notice(m, "%s: console closed", p->name);
            }
            if (!detached && !p->machine[0]) mux_links_note_place(m, p->id, i, p->name); /* another machine took it */
            mux_fx_on_pane_gone(m, p->id);
            mux_base_remove(m, p);
            mux_pane_forget(m, p);
            mux_pane_free(p);
            any = true;
            i = -1; /* the window may have closed up: look again from the start */
        }
    }
    if (any) mux_settle(m);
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

static bool is_dir_path(const char *path) {
    struct stat st;
    return path && path[0] && stat(path, &st) == 0 && S_ISDIR(st.st_mode);
}

/* Arm a fresh watch on ~/.config/backmux (and config if present), or on the
 * nearest existing parent directory for subdir creation only so normal $HOME
 * file writes (e.g. shell history) never wake mux, and old macOS vnodes are
 * released before re-arming. */
static void arm_config_watch(struct mux *m, const char *home) {
    if (!m) return;
    backmux_event_watch_close(&m->cfg_watch);
    if (!home || !*home) return;
    char bm_dir[BACKMUX_PATH_MAX], cfg_dir[BACKMUX_PATH_MAX], cfg_file[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(bm_dir, sizeof(bm_dir), "%s/.config/backmux", home) == 0 && is_dir_path(bm_dir)) {
        (void)backmux_event_watch_add_dir_create(&m->cfg_watch, bm_dir);
        if (backmux_checked_snprintf(cfg_file, sizeof(cfg_file), "%s/config", bm_dir) == 0)
            (void)backmux_event_watch_add_file(&m->cfg_watch, -1, cfg_file);
        return;
    }
    if (backmux_checked_snprintf(cfg_dir, sizeof(cfg_dir), "%s/.config", home) == 0 && is_dir_path(cfg_dir)) {
        (void)backmux_event_watch_add_dir_subdirs(&m->cfg_watch, cfg_dir, "backmux");
        return;
    }
    if (is_dir_path(home)) {
        (void)backmux_event_watch_add_dir_subdirs(&m->cfg_watch, home, ".config");
    }
}

static void on_config_watch_event(struct mux *m) {
    if (!m->first_run_hint) {
        backmux_event_watch_close(&m->cfg_watch);
        return;
    }
    const char *home = backmux_console_home();
    /* Re-arm FIRST, then check the setting, so no write between check and arm is missed. */
    arm_config_watch(m, home);
    if (!backmux_setup_is_pending(home)) {
        m->first_run_hint = false;
        m->dirty = true;
        backmux_event_watch_close(&m->cfg_watch);
    }
}

int backmux_mux_run(const struct backmux_store *store, const char *chat_name, const char *first_sock,
                 unsigned char cmd, const unsigned char *rest, size_t rest_len, char *handback, size_t hn,
                 bool *handed_back) {
    *handed_back = false;
    struct mux *m = calloc(1, sizeof(*m));
    if (!m) return 1;
    m->store = store;
    backmux_event_watch_init(&m->requests);
    backmux_event_watch_init(&m->cfg_watch);
    snprintf(m->me, sizeof(m->me), "%s", chat_name ? chat_name : "");
    unsigned char keys[8];
    bool two = backmux_console_get_detach_keys(keys, sizeof(keys)) == 2;
    m->prefix = two ? keys[0] : KEY_PREFIX;
    m->detach_key = two ? keys[1] : BACKMUX_DETACH_KEY_DEFAULT;
    m->comp = comp_new();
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
            chat_ready(m->chat, m->trows, m->tcols, m->now);
        }
    }
    int rc = 0;

    /* the process this started on: its record names it */
    struct find_first {
        const char *sock;
        char id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1];
    } ff = {.sock = first_sock};
    struct backmux_run_record r;
    char dir_path[BACKMUX_PATH_MAX];
    (void)dir_path;
    {
        DIR *d = opendir(store->record_dir);
        struct dirent *e;
        while (d && (e = readdir(d))) {
            size_t l = strlen(e->d_name);
            if (l < 6 || strcmp(e->d_name + l - 5, ".json") || l - 5 >= sizeof(ff.id)) continue;
            char id[ID_STR_LEN];
            snprintf(id, sizeof(id), "%.*s", (int)(l - 5), e->d_name);
            char path[BACKMUX_PATH_MAX];
            if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) continue;
            if (r.has_console && !strcmp(r.console_sock, first_sock)) {
                snprintf(ff.id, sizeof(ff.id), "%s", r.id);
                snprintf(ff.name, sizeof(ff.name), "%s", r.has_name ? r.name : "");
                if (!ff.name[0]) snprintf(ff.name, sizeof(ff.name), "%.12s", r.id);
            }
            backmux_free_run_record(&r);
            if (ff.id[0]) break;
        }
        if (d) closedir(d);
    }
    const char *why = NULL;
    struct backmux_term_signals sig;
    backmux_term_signals_install(&sig, true);
    mux_share_open(m); /* joins the machine's map first: the first pane opens in this terminal's zone */
    mux_approval_scan(m); /* startup scan only; live updates arrive over the bus */
    struct pane *first = mux_pane_open(ff.id[0] ? ff.id : "", ff.name[0] ? ff.name : "process", first_sock, m->trows, m->tcols, &why);
    if (!first) {
        backmux_event_watch_close(&m->cfg_watch);
        mux_share_close(m);
        backmux_term_signals_restore(&sig);
        chat_free(m->chat);
        mux_fx_free(m->fx);
        comp_free(m->comp);
        for (int z = 0; z < MUX_ZONES; z++) mux_split_clear(&m->splits[z]);
        free(m);
        return 3;
    }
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
    else if (cmd && mux_command(m, cmd) == 1) goto detach;
    /* A terminal starts with its own shell. Only the machine's first
     * terminal loads into each zone the layout last loaded or saved there;
     * its shell joins the one in its zone. */
    if (m->resident && mux_share_first(m)) mux_layout_autoload(m, first);
    mux_links_start(m); /* the links to linked machines run while any terminal does (one each) */
    if (m->resident && m->chat) chat_put_away(m->chat);
    /* First start (setup pending): arm config watch BEFORE checking state so no
     * write between check and poll is missed, and show the setup hint. */
    if (m->resident) {
        const char *home = backmux_console_home();
        arm_config_watch(m, home);
        m->first_run_hint = backmux_setup_is_pending(home);
        if (!m->first_run_hint) backmux_event_watch_close(&m->cfg_watch);
    }
    if (rest_len && mux_handle_input(m, rest, rest_len) == 1) goto detach;
    mux_fx_ask_colors(m);
    char requests[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(requests, sizeof(requests), "%s/chat", store->base) == 0)
        (void)backmux_event_watch_add_dir_create(&m->requests, requests);
    bool request_pending = true;
    if (m->resident || !cmd) mux_fx_on_attach(m, first->machine[0] != '\0');

    for (;;) {
        m->now = mux_mono_ms();
        if (backmux_term_stop_signal()) {
            rc = 128 + backmux_term_stop_signal();
            break;
        }
        if (backmux_term_take_resized() && backmux_term_size(&ws) == 0 && ws.ws_row && ws.ws_col) {
            mux_motion_cancel(m);
            m->trows = ws.ws_row;
            m->tcols = ws.ws_col;
            comp_set_size(m->comp, m->trows, m->tcols);
            mux_relayout(m); /* chat too, clear of the bar */
            mux_fx_on_resize(m);
        }
        (void)backmux_term_take_interrupt(); /* Ctrl-C arrives as a key for the focused pane */
        drop_ended(m);
        mux_export_tick(m);
        if (mux_fx_detach_ready(m)) goto detach;
        if (mux_pane_here(m) == 0 && m->fl != FL_MANAGER && !mux_share_keeps_open(m) && !mux_fx_close_holding(m)) break;
        /* One pane left and nothing floating: back to plain attach, the
         * screen exactly as it is without panes - unless the compositor is
         * here for good (backmux shell). */
        if (!m->resident && !m->export_job && mux_pane_here(m) == 1 && !last_is_linked(m) && m->fl == FL_NONE && !m->lead && m->mode == MODE_NONE && !m->help && !m->dismiss_press &&
            m->prompt == PROMPT_NONE && m->now >= m->notice_until && !m->zoom && !m->play && !m->scroll && !mux_panels_shown(m) &&
            !mux_approval_active(m) && !mux_fx_keeps_mux(m) && !(m->chat && chat_on_screen(m->chat, m->now))) {
            /* the one pane left: windows keep their numbers, so it need not
             * be in the first */
            struct pane *p = NULL;
            for (int i = 0; i < MUX_SLOTS && !p; i++)
                if (m->base[i] && m->base[i]->rfd >= 0) p = m->base[i];
            if (!p) break;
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
                (void)backmux_write_all(STDOUT_FILENO, "\033[?1000l\033[?1002l\033[?1003l\033[?1006l", 32);
                (void)mux_pane_frame(p, CONSOLE_FRAME_DETACH, NULL, 0);
                mux_share_hand_back(m, p);
                *handed_back = true;
                break;
            }
        }
        /* Fall back to the existing chat refresh on filesystems without
         * directory events. Subscribe before the first request check. */
        mux_motion_tick(m);
        if (!m->motion.active && (request_pending || !m->requests.watching_path)) {
            mux_serve_requests(m);
            request_pending = false;
        }
        mux_chat_look(m);
        mux_links_follow(m);
        if (!m->first_run_hint && m->cfg_watch.watch_fd >= 0) backmux_event_watch_close(&m->cfg_watch);
        if (mux_decorated(m) && (mux_bar_on(m) || mux_info_on(m))) mux_refresh_stats(m);
        mux_fx_weather_tick(m);
        int hold = mux_sync_wait(m); /* a program is part-way through a frame: draw it whole */
        mux_share_sync(m);
        if (!hold) mux_render(m);

        struct pollfd pfds[7 + 2 * MUX_MAX_PANES + CHAT_MAX_OUTBOUND + BUS_POLL_FDS];
        int idx[MUX_SLOTS], write_idx[MUX_SLOTS];
        nfds_t nf = 0;
        pfds[nf++] = (struct pollfd){.fd = mux_play_search_fd(m), .events = POLLIN};
        pfds[nf++] = (struct pollfd){.fd = mux_manager_search_fd(m), .events = POLLIN};
        pfds[nf++] = (struct pollfd){.fd = mux_play_watch_fd(m), .events = POLLIN};
        pfds[nf++] = (struct pollfd){.fd = mux_manager_watch_fd(m), .events = POLLIN};
        int stdin_idx = -1;
        if (!mux_fx_exiting(m)) { /* preserve stdin for the outer shell during exit animations */
            stdin_idx = (int)nf;
            pfds[nf++] = (struct pollfd){.fd = STDIN_FILENO, .events = POLLIN};
        }
        int request_idx = -1;
        if (m->requests.watch_fd >= 0) {
            request_idx = (int)nf;
            pfds[nf++] = (struct pollfd){.fd = m->requests.watch_fd, .events = POLLIN};
        }
        int cfg_idx = -1;
        if (m->first_run_hint && m->cfg_watch.watch_fd >= 0) {
            cfg_idx = (int)nf;
            pfds[nf++] = (struct pollfd){.fd = m->cfg_watch.watch_fd, .events = POLLIN};
        }
        for (int i = 0; i < MUX_SLOTS; i++) {
            idx[i] = write_idx[i] = -1;
            struct pane *p = m->base[i];
            if (p && !p->ended && p->rfd >= 0) { /* a pane held in another terminal has no connection here */
                idx[i] = (int)nf;
                pfds[nf++] = (struct pollfd){.fd = p->rfd, .events = POLLIN};
                if (mux_pane_writing(p)) {
                    if (p->wfd == p->rfd) {
                        write_idx[i] = idx[i];
                        pfds[idx[i]].events |= POLLOUT;
                    } else {
                        write_idx[i] = (int)nf;
                        pfds[nf++] = (struct pollfd){.fd = p->wfd, .events = POLLOUT};
                    }
                }
            }
        }
        /* chat's sends in flight, and its timers (a lone Esc, a hint) */
        int sidx = (int)nf, snf = m->chat ? chat_poll_fds(m->chat, pfds + nf, CHAT_MAX_OUTBOUND) : 0;
        nf += (nfds_t)snf;
        int bidx = (int)nf, bnf = bus_poll_fds(m->bus, pfds + nf, BUS_POLL_FDS);
        nf += (nfds_t)bnf;
        int timeout = m->dirty || mux_play_moving(m) || mux_manager_moving(m) || (m->chat && chat_moving(m->chat)) ? MUX_FRAME_MS : MUX_LOOK_MS;
        int64_t bar = mux_scroll_due(m); /* the scrollback's bar hides then */
        if (bar >= 0 && bar < timeout) timeout = (int)bar + 1;
        int64_t waits = mux_link_wait_due(m); /* attaches waiting for another machine's stream */
        if (waits >= 0 && waits < timeout) timeout = (int)waits;
        int64_t flash = mux_zone_panel_due(m); /* a free quad under the magnifier's pointer flashes */
        if (flash >= 0 && flash < timeout) timeout = (int)flash + 1;
        if (m->chat) {
            int64_t due = chat_due_in(m->chat, m->now);
            if (due >= 0 && due < timeout) timeout = (int)due;
        }
        if (hold && hold < timeout) timeout = hold;
        int64_t bus_due = bus_due_in(m->bus, m->now);
        if (bus_due >= 0 && bus_due < timeout) timeout = (int)bus_due + 1;
        int64_t appr_due = mux_approval_due(m);
        if (appr_due >= 0 && appr_due < timeout) timeout = (int)appr_due + 1;
        int64_t fx_due = hold ? -1 : mux_fx_due_in(m);
        if (fx_due >= 0 && fx_due < timeout) timeout = (int)fx_due;
        if (m->motion.active && m->motion.next - m->now < timeout)
            timeout = m->motion.next > m->now ? (int)(m->motion.next - m->now) : 0;
        int pr = poll(pfds, nf, timeout);
        if (pr < 0 && errno != EINTR) {
            rc = 1;
            break;
        }
        m->now = mux_mono_ms();
        if (pr > 0 && pfds[2].revents) mux_play_growth(m);
        if (pr > 0 && pfds[3].revents) mux_manager_growth(m);
        if (pr > 0 && (pfds[0].revents || pfds[1].revents)) m->dirty = true;
        bus_poll_done(m->bus, pfds + bidx, pr > 0 ? bnf : 0, m->now);
        if (pr > 0 && request_idx >= 0 && pfds[request_idx].revents) {
            (void)backmux_event_watch_drain(&m->requests);
            request_pending = true;
        }
        if (pr > 0 && cfg_idx >= 0 && (pfds[cfg_idx].revents & (POLLIN | POLLERR | POLLHUP))) {
            if (backmux_event_watch_drain(&m->cfg_watch) & BACKMUX_EVENT_PATH) {
                on_config_watch_event(m);
            }
        }
        mux_play_tick(m);
        mux_link_wait_tick(m);
        if (m->chat) {
            if (pr > 0 && snf > 0) chat_poll_done(m->chat, pfds + sidx, snf, m->now);
            chat_tick(m->chat, m->now);
            if (chat_wants_frame(m->chat)) m->dirty = true;
        }
        bool probe = m->now >= m->fifo_probe_at;
        if (probe) m->fifo_probe_at = m->now + MUX_FIFO_PROBE_MS;
        if (pr <= 0) m->dirty = true; /* timers: names that expire, notices */
        for (int i = 0; i < MUX_SLOTS; i++) {
            struct pane *p = m->base[i];
            /* the bus may have changed the map since the poll: a place's
             * entry is read only for the pane that was polled there */
            if (idx[i] < 0 || !p || pfds[idx[i]].fd != p->rfd) continue;
            if (write_idx[i] >= 0 && (pfds[write_idx[i]].revents & (POLLOUT | POLLHUP | POLLERR | POLLNVAL)))
                mux_pane_flush(p);
            /* a FIFO pane (separate read and write ends) is read on the probe
             * too: the rfd is non-blocking, so nothing there is EAGAIN */
            bool fifo_probe = probe && p->rfd != p->wfd;
            if (!(pfds[idx[i]].revents & (POLLIN | POLLHUP | POLLERR)) && !fifo_probe) continue;
            char buf[16384];
            ssize_t k = read(p->rfd, buf, sizeof(buf));
            if (k > 0) {
                struct mux_fx_pre_feed pre;
                mux_fx_before_feed(m, p, buf, (size_t)k, &pre);
                backmux_screen_feed(p->scr, buf, (size_t)k);
                mux_fx_after_feed(m, p, (size_t)k, &pre);
                mux_pane_sync_scan(p, buf, (size_t)k, m->now);
                backmux_screen_discard_output(p->scr); /* its broker answers queries */
                (void)backmux_screen_take_bells(p->scr);
                mux_pane_take_clipboard(m, p);
                if (p->visible) m->dirty = true;
            } else if (k == 0 || (errno != EAGAIN && errno != EINTR)) {
                p->ended = true;
            }
        }
        if (pr <= 0) continue;
        if (stdin_idx >= 0 && (pfds[stdin_idx].revents & (POLLIN | POLLHUP | POLLERR))) {
            unsigned char buf[4096];
            ssize_t k = read(STDIN_FILENO, buf, sizeof(buf));
            if (k > 0) {
                mux_motion_cancel(m);
                if (m->pointer_on) m->pointer_on = false, m->dirty = true;
                if (mux_handle_input(m, buf, (size_t)k) == 1) goto detach;
            } else if (k == 0) {
                goto detach;
            }
        }
    }
    goto out;
detach:
    /* Detach: every pane lets go; every process keeps running. Which ones
     * is said once the terminal is the person's again. */
    backmux_console_note_detached(NULL);
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i] && m->base[i]->rfd >= 0) { /* a pane of another terminal's zone was not shown here */
            (void)mux_pane_frame(m->base[i], CONSOLE_FRAME_DETACH, NULL, 0);
            backmux_console_note_detached(m->base[i]->name);
        }
    rc = 0;
out:
    mux_motion_cancel(m);
    backmux_term_signals_restore(&sig);
    mux_play_leave(m);
    mux_manager_close(m);
    mux_export_forget(m);
    mux_slide_stop(m);
    mux_scroll_leave(m);
    mux_link_wait_drop(m);
    for (int i = 0; i < MUX_SLOTS; i++) mux_pane_free(m->base[i]);
    mux_chat_release(m);
    chat_free(m->chat);
    mux_approval_free(m);
    mux_fx_free(m->fx);
    backmux_event_watch_close(&m->cfg_watch);
    backmux_event_watch_close(&m->requests);
    mux_share_close(m);
    comp_free(m->comp);
    char mux_path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(mux_path, sizeof(mux_path), "%s/chat/mux.%d", store->base, (int)getpid()) == 0)
        unlink(mux_path);
    if (backmux_checked_snprintf(mux_path, sizeof(mux_path), "%s/chat/mux.%d.lock", store->base, (int)getpid()) == 0)
        unlink(mux_path);
    free(m->borders.cell);
    for (int z = 0; z < MUX_ZONES; z++) mux_split_clear(&m->splits[z]);
    free(m);
    if (rc > 128 && !*handed_back) {
        backmux_console_term_release();
        backmux_term_reraise_stop();
    }
    return rc;
}
