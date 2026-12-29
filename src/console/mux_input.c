/* console/mux_input.c - the terminal's input: keys split from escape
 * sequences, the prefix, the mouse, and keys passed to the focused pane. */
#include "mux.h"
#include "backmux/app_fluitty.h"
#include "mux_utf8.h"
#include "mux_approval.h"

/* The bar item drawn at a cell, or NULL. */
static const struct bar_hit *bar_item_at(const struct mux *m, int row, int col) {
    if (!mux_bar_on(m) || row != m->trows - 1) return NULL;
    for (int i = 0; i < m->nhits; i++)
        if (col >= m->hits[i].x0 && col < m->hits[i].x1) return &m->hits[i];
    return NULL;
}

/* A pointer report, SGR form: b;x;y then M (press, motion) or m (release). */
void mux_handle_mouse(struct mux *m, int b, int x, int y, bool release) {
    int row = y - 1, col = x - 1;
    bool motion = (b & 32) != 0;
    bool wheel = (b & 64) != 0;
    int button = b & 3;
    bool press = !motion && !release && !wheel;
    if (m->scene.grabbed && button == 2 && !wheel && (motion || release)) {
        bm_scene_pointer(m->presenter, release ? 2 : 1, col, row, m->now);
        if (release) m->scene.grabbed = false;
        m->dirty = true;
        return;
    }
    if (m->scene.mode && motion && !wheel && button == 3 && m->fl == FL_NONE &&
        m->prompt == PROMPT_NONE && row >= 0 && row < m->arows && col >= 0 && col < m->tcols)
        bm_scene_pointer(m->presenter, 3, col, row, m->now);
    /* A divider owns its drag even when the pointer crosses a history
     * view, playback controls or a floating panel. */
    if (m->adj_drag && (motion || release) && mux_adjust_mouse(m, b, row, col, release)) return;
    if (m->copying.pane && (motion || release) && mux_copy_mouse(m, NULL, b, row, col, release)) return;
    if (press) mux_copy_cancel(m);
    /* a press ends the arrows selecting panes, as any key but an arrow does:
     * after a click, the arrows are the program's again */
    if (press && m->mode == MODE_NAV) m->mode = MODE_NONE, m->dirty = true;
    /* the map panels (mux_panels.c): a press on one, and what follows it
     * wherever the pointer goes, over the bar too (a drag to the zone map) */
    if (m->prompt == PROMPT_NONE && mux_panels_mouse(m, b, row, col, release)) return;
    if (m->prompt == PROMPT_NONE && mux_records_pointer(m, b, row, col, release)) return;
    if (m->fl == FL_NONE && m->prompt == PROMPT_NONE &&
        (mux_play_mouse(m, b, row, col, release) || mux_scroll_mouse(m, b, row, col, release))) return;
    /* the bar: a press on a button does what its key does, whatever else is up */
    if (mux_bar_on(m) && row == m->trows - 1) {
        const struct bar_hit *hit = press ? bar_item_at(m, row, col) : NULL;
        /* a right-click on the person's chat name types a new one over it;
         * a click in it while that is typed keeps typing */
        if (hit && hit->act == BA_CHAT && (button == 2 || m->prompt == PROMPT_CHAT)) {
            if (m->prompt != PROMPT_CHAT) mux_prompt_open(m, PROMPT_CHAT);
            return;
        }
        if (hit) {
            m->prompt = PROMPT_NONE; /* a click elsewhere keeps the name as it was */
            if (hit->act == BA_LAYOUT) {
                if (button == 2) mux_slot_delete(m, hit->payload);
                else if (button == 0) mux_slot_select(m, hit->payload);
            } else mux_bar_click(m, hit->act, hit->payload);
        }
        return;
    }
    if (m->prompt != PROMPT_NONE) {
        struct pane *pp = m->prompt_pane;
        bool in_box = pp && row == pp->brow && col >= pp->box_col && col < pp->box_col + pp->box_w;
        if (press && !in_box) {
            m->prompt = PROMPT_NONE;
            m->prompt_pane = NULL;
            m->dirty = true;
        }
        return;
    }
    if (m->fl == FL_MANAGER) {
        mux_manager_mouse(m, b, col, row, release);
        return;
    }
    if (m->fl == FL_WEATHER) {
        if (press && button == 0) mux_weather_mouse(m, col, row);
        return;
    }
    if (m->fl == FL_SCENE) {
        if (press && button == 0) mux_scene_mouse(m, col, row);
        return;
    }
    if (m->fl == FL_SPEED) {
        mux_speed_mouse(m, b, col, row, release);
        return;
    }
    if (m->fl == FL_MENU) {
        mux_menu_mouse(m, b, row, col, release);
        return;
    }
    if (m->fl == FL_BUTTONS) {
        mux_buttons_mouse(m, b, row, col, release);
        return;
    }
    if (m->fl == FL_SHELF) {
        mux_shelf_mouse(m, b, row, col, release);
        return;
    }
    if (m->fl == FL_JUMP) {
        /* a click anywhere puts the list away */
        if (!motion && !release) {
            m->fl = FL_NONE;
            m->dirty = true;
        }
        return;
    } else if (m->fl != FL_NONE) {
        return;
    }
    if (mux_adjust_mouse(m, b, row, col, release)) return; /* a line is being dragged */
    /* A click changes focus; pointer motion alone does not. A click on a
     * name box types a new name over it. */
    struct pane *p = mux_pane_at(m, row, col);
    if (press && p && mux_info_on(m) && row == p->brow && p->brow == p->row - 1) {
        if (p->close_col >= 0 && col >= p->close_col - 1 && col <= p->close_col + 1) { /* the x: end its process */
            mux_end_ask(m, p);
            return;
        }
        if (p->mark_col >= 0 && col >= p->mark_col && col < p->mark_col + 3) { /* [|] or [-]: the window's H or V changes */
            int w = mux_slot_window(mux_display_slot(m, p));
            mux_change_edges(m, w);
            return;
        }
        if (p != m->active) mux_set_focus(m, p);
        if (col >= p->box_col && col < p->box_col + p->box_w && p->id[0]) mux_prompt_open(m, PROMPT_RENAME);
        return; /* the name bar is not the program's */
    }
    /* Native controls and mouse-aware programs keep first refusal. */
    if (press && b == 2 && m->scene.percent && p && !mux_scroll_on(m, p)) {
        struct backmux_screen_modes mouse;
        backmux_screen_modes(p->scr, &mouse);
        if (mouse.mouse == BACKMUX_MOUSE_NONE && bm_scene_pointer(m->presenter, 0, col, row, m->now)) {
            m->scene.grabbed = m->dirty = true;
            return;
        }
    }
    bool changed_focus = press && p && p != m->active;
    if (changed_focus) mux_set_focus(m, p);
    else if (press && p) mux_floats_on_pane_focus(m, p);
    if (!p || p != m->active) return;
    if (row < p->row || row >= p->row + p->rows) return; /* its name bar is not the program's */
    /* Ctrl-click on a web address opens it, whatever the program asked of
     * the mouse; its release goes with it */
    if (release && m->link_click) {
        m->link_click = false;
        return;
    }
    if (press && !wheel && !motion && button == 0 && (b & 16) && !mux_scroll_on(m, p) &&
        mux_open_link(m, p, row - p->row, col - p->col)) {
        m->link_click = true;
        return;
    }
    struct backmux_screen_modes modes;
    backmux_screen_modes(p->scr, &modes);
    /* The wheel scrolls back through the pane's text when its program has
     * not asked for the mouse, or with Shift held (mux_scroll.c). A locked
     * pane suppresses plain wheel scrollback unless Shift is held or
     * scrollback is already open. While the past is shown the pointer is
     * not the program's. */
    bool scrolled = mux_scroll_on(m, p);
    /* The earlier scrollback handler only saw the previously active pane. */
    if (changed_focus && scrolled && mux_scroll_mouse(m, b, row, col, release)) return;
    /* Keep wheel events with a Backmux drag even if the modifier was
     * released. Sending them to the program moves a different viewport. */
    bool selecting = m->copying.pane == p;
    bool lock_wheel = mux_pane_locked(p) && !(b & 4) && !scrolled && !selecting;
    if (wheel && !lock_wheel && (modes.mouse == BACKMUX_MOUSE_NONE || (b & 4) || scrolled || selecting) && mux_scroll_wheel(m, p, button == 0)) return;
    if (!scrolled && (modes.mouse == BACKMUX_MOUSE_NONE || (b & 12)) && mux_copy_mouse(m, p, b, row, col, release)) return;
    if (changed_focus) return;
    if (scrolled || modes.mouse == BACKMUX_MOUSE_NONE) return;
    if (motion && modes.mouse == BACKMUX_MOUSE_CLICK) return;
    if (motion && modes.mouse == BACKMUX_MOUSE_DRAG && button == 3) return;
    enum backmux_mouse_event ev = wheel ? (button == 0 ? BACKMUX_MOUSE_WHEEL_UP : BACKMUX_MOUSE_WHEEL_DOWN)
                               : motion ? BACKMUX_MOUSE_MOTION : release ? BACKMUX_MOUSE_RELEASE : BACKMUX_MOUSE_PRESS;
    int mods = ((b & 4) ? BACKMUX_MOD_SHIFT : 0) | ((b & 8) ? BACKMUX_MOD_ALT : 0) | ((b & 16) ? BACKMUX_MOD_CTRL : 0);
    backmux_screen_discard_output(p->scr);
    backmux_screen_mouse_event(p->scr, ev, button == 3 ? 0 : button + 1, row - p->row, col - p->col, mods);
    char enc[64];
    size_t k = backmux_screen_take_output(p->scr, enc, sizeof(enc));
    if (k) mux_pane_send(p, enc, k);
}

static void flush_keys(struct mux *m) {
    struct pane *p = m->active;
    if (m->out_len && p) mux_pane_send(p, m->out, m->out_len);
    m->out_len = 0;
}

void mux_to_pane(struct mux *m, const unsigned char *b, size_t n) {
    if (m->active && n > 0) {
        bool focus_report = n == 3 && b[0] == 0x1b && b[1] == '[' && (b[2] == 'I' || b[2] == 'O');
        bool mouse_report = n > 3 && b[0] == 0x1b && b[1] == '[' && (b[2] == '<' || b[2] == 'M');
        if (!focus_report && !mouse_report) {
            bool prev = m->active->prompt_empty;
            for (size_t i = 0; i < n; i++) {
                if (b[i] == '\r' || b[i] == '\n' || b[i] == 0x03) m->active->prompt_empty = true;
                else m->active->prompt_empty = false;
            }
            if (m->active->prompt_empty != prev && m->chat && chat_visible(m->chat)) m->dirty = true;
        }
    }
    if (m->out_len + n > sizeof(m->out)) flush_keys(m);
    if (n > sizeof(m->out)) {
        struct pane *p = m->active;
        if (p) mux_pane_send(p, b, n);
        return;
    }
    memcpy(m->out + m->out_len, b, n);
    m->out_len += n;
}

/* Length of a recognized escape sequence, or 0 when incomplete. A lone
 * ESC at a read boundary is treated as the Esc key. */
static size_t esc_len(const unsigned char *s, size_t n, bool at_end) {
    if (n < 2) return at_end ? 1 : 0;
    if (s[1] == '[') {
        for (size_t i = 2; i < n; i++)
            if (s[i] >= 0x40 && s[i] <= 0x7e) return i + 1;
        return n >= 32 ? n : 0;
    }
    if (s[1] == 'O') return n >= 3 ? 3 : 0;
    if (s[1] == ']') { /* an OSC: the terminal answering a question, to BEL or ST */
        for (size_t i = 2; i < n; i++)
            if (s[i] == 0x07 || (s[i] == '\\' && s[i - 1] == 0x1b)) return i + 1;
        return n >= 64 ? n : 0;
    }
    if (s[1] == 0x1b && n >= 3 && (s[2] == '[' || s[2] == 'O')) {
        /* Only 4-byte Esc-prefixed arrows are Alt-arrows (mux_arrow_of).
         * Keep Escape separate from SGR mouse, focus, and paste sequences. */
        if (n < 4) return at_end ? 1 : 0;
        if (s[3] >= 'A' && s[3] <= 'D') return 4;
        return 1;
    }
    if (s[1] == 0x1b) return 1; /* two Esc keys in the same terminal read */
    return 2; /* Alt and a key */
}

static bool modal_takes_plain_esc(const struct mux *m) {
    return (m->help && m->help_ui.focused) || (m->settings_ui.open && m->settings_ui.focused) ||
           m->pn.choice.owner || m->prompt != PROMPT_NONE ||
           m->fl != FL_NONE || m->pn.keys != PANEL_NONE ||
           m->mode != MODE_NONE || m->copying.pane != NULL ||
           mux_play_on(m, m->active) || mux_scroll_on(m, m->active) ||
           (m->chat && chat_has_keyboard(m->chat)) ||
           mux_chat_quick_keys((struct mux *)m);
}

static int shortcut(struct mux *m, const unsigned char *s, size_t n) {
    if (n == 3 && s[0] == 27 && s[1] == '[' && (s[2] == 'I' || s[2] == 'O')) return 0;
    flush_keys(m);
    bool lead = m->lead;
    bool from_help = !lead && m->help && m->help_ui.focused;
    m->lead = false;
    m->dirty = true;
    int key = n == 1 ? *s : -1;
    if (n > 1 && m->prefix < 0x20 && m->prefix != 0x1b &&
        backmux_term_ctrl_chord_byte(s, n) == (int)m->prefix) {
        key = m->prefix;
    } else if (key != m->prefix && key != m->detach_key) {
        int ctrl = backmux_term_ctrl_key(s, n);
        if (ctrl >= 0) key = ctrl;
    }
    if (from_help) {
        if (key == '?' || key == 27) {
            m->help = false;
            m->help_ui.focused = false;
            return 0;
        }
        if (mux_help_key(m, s, n)) return 0;
    }
    if (key >= 0) {
        bool keep_help = m->help && (from_help || (lead && key != '?'));
        int rc = mux_command(m, (unsigned char)key);
        if (keep_help && m->fl != FL_MANAGER && m->fl != FL_JUMP && m->fl != FL_SCENE && m->fl != FL_SPEED && m->prompt == PROMPT_NONE) {
            m->help = true;
            if (from_help && mux_slot_editing(m) && key >= '1' && key <= '9') {
                m->help_ui.focused = false;
            } else if (from_help) {
                m->help_ui.focused = true;
                m->pn.keys = PANEL_NONE;
                if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
            }
        }
        return rc;
    }

    int mod;
    char arrow = mux_arrow_of(s, n, &mod, false);
    bool nav = arrow && (mod == 1 || mod == 5);
    bool page = (n == 4 && !memcmp(s, "\033[5~", 4)) || (n == 6 && !memcmp(s, "\033[5;5~", 6));
    if (!nav && !page) return 0;
    m->fl = FL_NONE;
    m->prompt = PROMPT_NONE;
    m->prompt_pane = NULL;
    m->mode = nav ? MODE_NAV : MODE_NONE;
    if (nav) {
        const unsigned char dir[] = {27, '[', (unsigned char)arrow};
        (void)mux_mode_key(m, dir, sizeof(dir));
    } else if (mux_scroll_on(m, m->active)) (void)mux_scroll_key(m, s, n);
    else mux_scroll_enter(m, -1);
    return 0;
}

/* One key, not the prefix's: whoever has the keyboard gets it. */
static void key_in(struct mux *m, const unsigned char *k, size_t n) {
    if (m->copying.pane) {
        bool focus_report = n == 3 && k[0] == 0x1b && k[1] == '[' && (k[2] == 'I' || k[2] == 'O');
        if (!focus_report) {
            mux_copy_cancel(m);
            m->dirty = true;
            if (n == 1 && k[0] == 27) return;
        }
    }
    if (m->prompt != PROMPT_NONE) {
        mux_prompt_key(m, k, n);
    } else if (m->fl != FL_NONE) {
        mux_floater_key(m, k, n);
    } else if (m->pn.keys == PANEL_TODO) {
        mux_todo_key(m, k, n);
    } else if (m->pn.keys == PANEL_WEB) {
        mux_web_key(m, k, n);
    } else if (m->pn.keys == PANEL_LAUNCHER) {
        mux_launcher_key(m, k, n);
    } else if (m->pn.keys == PANEL_AGENTS) {
        mux_changes_key(m, k, n);
    } else if (m->mode != MODE_NONE && mux_mode_key(m, k, n)) {
        /* the arrows select or move: this was one of their keys */
    } else if (m->pn.keys != PANEL_NONE && mux_panel_key(m, k, n)) {
        /* a map panel has the keyboard: 1-9 or Esc was its key */
    } else if (mux_play_on(m, m->active) && mux_play_key(m, k, n)) {
        /* the active pane is playing back: the transport has the keys */
    } else if (mux_scroll_on(m, m->active) && mux_scroll_key(m, k, n)) {
        /* scrolled back: the scrollback has the keys it moves by */
    } else if (n == 6 && memcmp(k, "\x1b[5;2~", 6) == 0 && !mux_pane_locked(m->active)) {
        flush_keys(m);
        mux_scroll_enter(m, -1); /* Shift-PgUp: a page up, no prefix (mux_scroll.c) */
    } else if (m->chat && chat_has_keyboard(m->chat)) {
        chat_input(m->chat, k, n, m->now);
    } else {
        /* Alt-arrows select the adjacent pane without the prefix, and past
         * the screen's edge the view moves one quad that way, into the next
         * zone at a zone's edge - unless the pane is locked (its program
         * gets them). At the map's edge a notice says so. Ctrl-Alt-arrows move the pane
         * (docs/map-spec.md). Arrows with Shift held are the program's.
         * The modifier is xterm's: 3 Alt, 7 Ctrl-Alt. Keys typed while no
         * pane is on screen reach no program: the active pane is out of
         * sight. */
        int mod = 1;
        char dir = mux_arrow_of(k, n, &mod, false);
        bool mine = dir && (mod == 3 || mod == 7) && !mux_pane_locked(m->active);
        struct pane *to = mine && mod == 3 ? mux_neighbor(m, dir) : NULL;
        if (to) {
            flush_keys(m);
            mux_set_focus(m, to);
        } else if (mine && mod == 3) {
            flush_keys(m);
            if (!mux_shift(m, dir)) mux_notice(m, "the map ends there");
        } else if (mine && mod == 7) {
            flush_keys(m);
            (void)mux_move_pane(m, dir); /* says why when it cannot */
        } else if (!m->active || !m->active->visible) {
            mux_notice(m, "no process on screen");
        } else if (n == 1 && k[0] == '\t' && mux_chat_quick_keys(m)) {
            flush_keys(m);
            chat_toggle(m->chat);
            chat_input(m->chat, k, n, m->now);
            m->dirty = true;
        } else if (n == 1 && k[0] == 0x1b && mux_chat_quick_keys(m)) {
            flush_keys(m);
            chat_put_away(m->chat);
            m->dirty = true;
        } else {
            mux_to_pane(m, k, n);
        }
    }
}

/* Returns 1 to detach. */
int mux_handle_input(struct mux *m, const unsigned char *buf, size_t n) {
    unsigned char all[4096 + 64];
    size_t total = 0;
    memcpy(all, m->esc, m->esc_len);
    total = m->esc_len;
    size_t take = n < sizeof(all) - total ? n : sizeof(all) - total;
    memcpy(all + total, buf, take);
    total += take;
    m->esc_len = 0;
    int rc = 0;
    for (size_t i = 0; i < total && !rc;) {
        unsigned char b = all[i];
        if (b == 0x1b) {
            /* Esc and the next prefix, text, or sequence can share one PTY read. */
            bool followed_by_prefix = !m->panel && i + 1 < total && all[i + 1] == m->prefix &&
                                      m->prefix < 0x20 && m->prefix != 0x1b;
            bool modal_esc_text = !m->lead && modal_takes_plain_esc(m) && i + 1 < total &&
                                  all[i + 1] != '[' && all[i + 1] != 'O' && all[i + 1] != ']';
            size_t k = (followed_by_prefix || modal_esc_text) ? 1 : esc_len(all + i, total - i, true);
            if (k == 0) {
                size_t left = total - i < sizeof(m->esc) ? total - i : sizeof(m->esc);
                memcpy(m->esc, all + i, left);
                m->esc_len = left;
                break;
            }
            const unsigned char *s = all + i;
            i += k;
            if (k > 2 && s[1] == ']') { /* the terminal's answer: never a key */
                continue;
            }
            if (k >= 10 && s[1] == '[' && !memcmp(s + 2, "?2026;", 6) && s[k - 2] == '$' && s[k - 1] == 'y') {
                int pm = 0;
                bool ok = true;
                for (size_t j = 8; j + 2 < k; j++) {
                    if (s[j] < '0' || s[j] > '9') { ok = false; break; }
                    pm = pm * 10 + (s[j] - '0');
                }
                if (ok && (pm == 1 || pm == 2)) comp_set_sync_output(m->comp, true);
                continue;
            }
            if (k == 3 && s[1] == '[' && (s[2] == 'I' || s[2] == 'O')) {
                if (s[2] == 'I') m->dirty = true;
                if (m->active && !m->panel && m->fl == FL_NONE) {
                    struct backmux_screen_modes pmodes = {0};
                    backmux_screen_modes(m->active->scr, &pmodes);
                    if (pmodes.focus_report) mux_to_pane(m, s, k);
                }
                continue;
            }
            if (m->end_paste) {
                if (k == 6 && !memcmp(s, "\033[201~", 6)) m->end_paste = false;
                continue;
            }
            if (((m->help && m->help_ui.focused) || m->lead || m->prompt == PROMPT_END || m->pn.choice.owner) && k == 6 && !memcmp(s, "\033[200~", 6)) {
                m->end_paste = true;
                continue;
            }
            /* a pointer report: always ours to route, and never the key the
             * prefix waits for */
            if (k > 3 && s[1] == '[' && s[2] == '<') {
                int mb = 0, mx = 0, my = 0;
                char tmp[40];
                size_t tl = k - 3 < sizeof(tmp) - 1 ? k - 3 : sizeof(tmp) - 1;
                memcpy(tmp, s + 3, tl);
                tmp[tl] = '\0';
                if (sscanf(tmp, "%d;%d;%d", &mb, &mx, &my) == 3) {
                    flush_keys(m);
                    bool release = s[k - 1] == 'm';
                    if (m->comp_cap) bm_comp_capture_mouse(m->comp_cap, mb, mx, my, release);
                    if (!release && !(mb & 32) && mux_sliding(m)) mux_slide_stop(m);
                    if (m->prompt == PROMPT_END) {
                        if (!release && (mb & 99) == 0) mux_end_click(m, my - 1, mx - 1);
                        continue;
                    }
                    if (mux_help_mouse(m, mb, my - 1, mx - 1, release)) continue;
                    if (mux_settings_mouse(m, mb, my - 1, mx - 1, release)) continue;
                    if (mux_approval_mouse(m, mb, my - 1, mx - 1, release)) continue;
                    if (m->adj_drag && ((mb & 32) || release) &&
                        mux_adjust_mouse(m, mb, my - 1, mx - 1, release)) continue;
                    if (m->pn.chat_top && m->fl == FL_NONE && m->prompt == PROMPT_NONE && m->chat &&
                        (chat_dragging(m->chat) || chat_covers(m->chat, my - 1, mx - 1))) {
                        if ((mb & 99) == 0 && !release) mux_chat_click(m, my - 1, mx - 1);
                        chat_input(m->chat, s, k, m->now);
                        continue;
                    }
                    bool taken = mux_launcher_mouse(m, mb, my - 1, mx - 1, release) ||
                        mux_web_mouse(m, mb, my - 1, mx - 1, release) || (m->todo_top
                        ? (mux_todo_mouse(m, mb, my - 1, mx - 1, release) || mux_changes_mouse(m, mb, my - 1, mx - 1, release))
                        : (mux_changes_mouse(m, mb, my - 1, mx - 1, release) || mux_todo_mouse(m, mb, my - 1, mx - 1, release)));
                    if (taken) continue;
                    /* the map panels take what is theirs first (mux_panels_first);
                     * chat picks out what is its own (its window, a drag of
                     * it) and hands the rest back. A press on chat brings it
                     * over the panels, with the keyboard. */
                    bool panels = mux_panels_first(m, mb, my - 1, mx - 1, release);
                    if (!panels && m->fl == FL_NONE && m->prompt == PROMPT_NONE && m->chat) {
                        if ((mb & 96) == 0 && !release && chat_covers(m->chat, my - 1, mx - 1))
                            m->pn.chat_top = true, m->pn.keys = PANEL_NONE;
                        if ((mb & 99) == 0 && !release) mux_chat_click(m, my - 1, mx - 1); /* a left press: chat steps aside, or comes back */
                        chat_input(m->chat, s, k, m->now);
                    } else {
                        mux_handle_mouse(m, mb, mx, my, release);
                    }
                }
                continue;
            }
            if (m->pn.choice.owner) {
                mux_zone_panel_key(m, s, k);
                continue;
            }
            if (m->prompt == PROMPT_END) {
                mux_prompt_key(m, s, k);
                continue;
            }
            int arrow_mod = 0;
            if (mux_sliding(m) && !(m->cam && mux_arrow_of(s, k, &arrow_mod, false) && arrow_mod == 3))
                mux_slide_stop(m);
            if (!m->lead && !m->panel && m->fl != FL_PREFIX && m->prefix < 0x20 && m->prefix != 0x1b &&
                backmux_term_ctrl_chord_byte(s, k) == (int)m->prefix) {
                m->lead = true;
                m->dirty = true;
                continue;
            }
            if (m->lead || (m->help && m->help_ui.focused && m->fl == FL_NONE && m->prompt == PROMPT_NONE && !(m->settings_ui.open && m->settings_ui.focused))) {
                rc = shortcut(m, s, k);
                continue;
            }
            if (m->settings_ui.open && m->settings_ui.focused && m->fl == FL_NONE && m->prompt == PROMPT_NONE) {
                (void)mux_settings_key(m, s, k);
                continue;
            }
            static const char empty[] = "\033[200~\033[201~";
            size_t available = total - i + k;
            size_t compare = available < sizeof(empty) - 1 ? available : sizeof(empty) - 1;
            bool key = false;
            if (k == 6 && !memcmp(s, empty, compare) && mux_image_event(m, &key)) {
                /* Keep a possible closing delimiter across PTY reads. A
                 * nonempty paste goes through the normal parser unchanged. */
                if (available < sizeof(empty) - 1) {
                    memcpy(m->esc, s, available);
                    m->esc_len = available;
                    break;
                }
                i += sizeof(empty) - 1 - k;
                /* Navigation and map panels hand the first ordinary key
                 * back to the pane. Route the paste through that handoff. */
                if (key) key_in(m, (const unsigned char *)"\026", 1);
                else {
                    flush_keys(m);
                    if (m->mode != MODE_NONE) (void)mux_mode_key(m, s, k);
                    if (m->pn.keys != PANEL_NONE) (void)mux_panel_key(m, s, k);
                    mux_image_start(m, true);
                }
                continue;
            }
            key_in(m, s, k);
            continue;
        }
        if (m->end_paste) { i++; continue; }
        if (mux_sliding(m)) mux_slide_stop(m);
        size_t k = mux_utf8_span(all + i, total - i);
        if (!k) {
            /* Only the local editor needs whole characters. A pane's raw
             * input may be binary and must be forwarded immediately. */
            if (m->fl != FL_NONE || m->prompt != PROMPT_NONE || m->pn.choice.owner ||
                m->pn.keys < PANEL_NONE || (m->chat && chat_has_keyboard(m->chat))) {
                m->esc_len = total - i;
                memcpy(m->esc, all + i, m->esc_len);
                break;
            }
            k = total - i;
        }
        const unsigned char *s = all + i;
        i += k;
        if (m->pn.choice.owner) {
            mux_zone_panel_key(m, s, k);
            continue;
        }
        if (m->prompt == PROMPT_END) {
            mux_prompt_key(m, s, k);
            continue;
        }
        /* The prefix works over the Record Manager too, which its command
         * closes: x leaves the terminal there as anywhere. Why: without it,
         * the key after Ctrl-Space was the Record Manager's own (x exported,
         * r launched). backmux manager has no terminal and no prefix. */
        if (!m->lead && k == 1 && b == m->prefix && !m->panel && m->fl != FL_PREFIX) {
            m->lead = true; /* waits for the next key, however long it takes */
            m->dirty = true;
            continue;
        }
        if (m->lead || (m->help && m->help_ui.focused && m->fl == FL_NONE && m->prompt == PROMPT_NONE && !(m->settings_ui.open && m->settings_ui.focused))) rc = shortcut(m, s, k);
        else if (m->settings_ui.open && m->settings_ui.focused && m->fl == FL_NONE && m->prompt == PROMPT_NONE) (void)mux_settings_key(m, s, k);
        else key_in(m, s, k);
    }
    flush_keys(m);
    if (m->chat && chat_wants_frame(m->chat)) m->dirty = true;
    return rc;
}
