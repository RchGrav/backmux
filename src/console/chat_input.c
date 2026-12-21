#include "chat_impl.h"
#include <ctype.h>

static void to_shell(struct chat *c, const unsigned char *p, size_t n) {
    if (n > 0 && c->host.to_app) c->host.to_app(c->host.app, p, n); /* the focused pane's */
    else if (n > 0 && c->host.master >= 0) (void)backmux_write_all(c->host.master, p, n);
}

/* Input the screen layer encoded for the program (a forwarded mouse event). */
static void flush_screen_input(struct chat *c) {
    char buf[512];
    size_t n;
    while ((n = backmux_screen_take_output(c->host.screen, buf, sizeof(buf))) > 0)
        if (c->host.master >= 0) (void)backmux_write_all(c->host.master, buf, n);
}

static bool input_reserve(struct chat *c, size_t more) {
    if (c->in_len + more > CHAT_MAX_INPUT) return false;
    if (c->in_len + more + 1 > c->in_cap) {
        size_t cap = c->in_cap ? c->in_cap : 256;
        while (cap < c->in_len + more + 1) cap *= 2;
        char *p = realloc(c->input, cap);
        if (!p) return false;
        c->input = p;
        c->in_cap = cap;
    }
    return true;
}

void chat_input_insert(struct chat *c, const char *s, size_t n) {
    if (n == 0 || !input_reserve(c, n)) return;
    memmove(c->input + c->in_cur + n, c->input + c->in_cur, c->in_len - c->in_cur);
    memcpy(c->input + c->in_cur, s, n);
    c->in_len += n;
    c->in_cur += n;
    c->input[c->in_len] = '\0';
    c->dirty = true;
}

static size_t prev_char(const char *s, size_t at) {
    if (at == 0) return 0;
    at--;
    while (at > 0 && ((unsigned char)s[at] & 0xc0) == 0x80) at--;
    return at;
}

static size_t next_char(const char *s, size_t len, size_t at) {
    if (at >= len) return len;
    at++;
    while (at < len && ((unsigned char)s[at] & 0xc0) == 0x80) at++;
    return at;
}

static void input_delete(struct chat *c, size_t from, size_t to) {
    if (from >= to || to > c->in_len) return;
    memmove(c->input + from, c->input + to, c->in_len - to);
    c->in_len -= to - from;
    c->input[c->in_len] = '\0';
    c->in_cur = from;
    c->dirty = true;
}

static void esc_key(struct chat *c) {
    if (c->removing) {
        c->removing = NULL;
        c->dirty = true;
    } else if (c->picking && c->naming) {
        c->naming = false;
        snprintf(c->channel, sizeof(c->channel), "%s", bm_chat_name(c->selection));
        c->dirty = true;
    } else if (c->picking) chat_hide(c);
    else chat_start_picking(c);
}

static void scroll_by(struct chat *c, int lines) {
    struct chat_thread *t = c->current;
    if (!t || c->picking) return;
    t->scroll += lines;
    if (t->scroll < 0) t->scroll = 0;
    c->dirty = true; /* the frame clamps it to the conversation's length */
}

enum edit_key { K_UP, K_DOWN, K_LEFT, K_RIGHT, K_HOME, K_END, K_DELETE, K_PGUP, K_PGDN };

static void edit_key(struct chat *c, enum edit_key k) {
    if (c->picking) {
        if (c->naming || c->removing) return;
        if (k == K_DELETE) {
            chat_pick_remove(c);
            return;
        }
        int n = chat_pick_count(c);
        if (k == K_RIGHT) chat_pick_toggle(c, true);
        if (k == K_HOME) c->pick_sel = 0;
        if (k == K_END && n) c->pick_sel = n - 1;
        if (k == K_PGUP) c->pick_sel = c->pick_sel > c->body_rows ? c->pick_sel - c->body_rows : 0;
        if (k == K_PGDN && n) c->pick_sel = c->pick_sel + c->body_rows < n ? c->pick_sel + c->body_rows : n - 1;
        c->searching = false;
        if (k == K_UP && c->pick_sel > 0) c->pick_sel--;
        if (k == K_DOWN && c->pick_sel + 1 < n) c->pick_sel++;
        c->dirty = true;
        return;
    }
    switch (k) {
    case K_UP: scroll_by(c, 1); break;
    case K_DOWN: scroll_by(c, -1); break;
    case K_PGUP: scroll_by(c, c->body_rows > 1 ? c->body_rows - 1 : 1); break;
    case K_PGDN: scroll_by(c, -(c->body_rows > 1 ? c->body_rows - 1 : 1)); break;
    case K_LEFT: c->in_cur = prev_char(c->input, c->in_cur); break;
    case K_RIGHT: c->in_cur = next_char(c->input, c->in_len, c->in_cur); break;
    case K_HOME: c->in_cur = 0; break;
    case K_END: c->in_cur = c->in_len; break;
    case K_DELETE: input_delete(c, c->in_cur, next_char(c->input, c->in_len, c->in_cur)); break;
    }
    c->dirty = true;
}

static void chat_char(struct chat *c, uint32_t cp) {
    if (c->removing) return;
    char u[4];
    size_t n = backmux_utf8_encode(cp, u, sizeof(u));
    if (c->picking) {
        if (c->naming) {
            size_t len = strlen(c->channel);
            if (len + 1 < sizeof(c->channel) && cp < 128 && (isalnum((int)cp) || strchr("_.-", (int)cp))) {
                c->channel[len] = (char)cp;
                c->channel[len + 1] = 0;
            }
            c->dirty = true;
            return;
        }
        if (!c->pasting && cp == ' ') {
            chat_pick_toggle(c, false);
            return;
        }
        if (!c->pasting && cp == '#') {
            c->naming = c->dirty = true;
            return;
        }
        if (cp < 0x80 && c->filter_len + 1 < sizeof(c->filter)) {
            c->searching = true;
            c->filter[c->filter_len++] = (char)cp;
            c->filter[c->filter_len] = '\0';
            c->pick_sel = 0;
            c->dirty = true;
        }
        return;
    }
    chat_input_insert(c, u, n);
}

static void toggle_assist(struct chat *c) {
    if (c->picking) c->pick_assist = !c->pick_assist;
    else c->assist = !c->assist;
}

static void chat_ctrl(struct chat *c, unsigned char b) {
    c->dirty = true;
    if (c->removing) {
        if (b == '\r') chat_pick_remove(c);
        return;
    }
    if (b == 0x10 && c->float_mgr) {
        bool pinned = bm_float_toggle_pin(c->float_mgr, BM_FLOAT_CHAT);
        chat_set_notice(c, "%s", pinned ? "Pinned" : "Unpinned");
        c->notice_tip = true;
        c->notice_until_ms = c->now + 2000;
        return;
    }
    if (b == 0x13) toggle_assist(c);
    if (c->picking) {
        if (c->naming) {
            size_t n = strlen(c->channel);
            if (b == '\r' || b == '\t') {
                bm_chat_channel(c->selection, c->channel);
                c->naming = false;
            } else if (b == 0x15) c->channel[0] = 0;
            else if ((b == 0x7f || b == 0x08) && n) c->channel[n-1] = 0;
            return;
        }
        switch (b) {
        case '\r': case '\n': chat_pick_confirm(c); break;
        case '\t': c->searching = !c->searching; break;
        case 0x7f: case 0x08:
            if (c->filter_len) c->filter[--c->filter_len] = '\0';
            c->pick_sel = 0;
            break;
        case 0x15:
            c->filter_len = 0;
            c->filter[0] = '\0';
            c->pick_sel = 0;
            break;
        default: break;
        }
        return;
    }
    switch (b) {
    case '\r': chat_send_message(c); break;
    case '\n': chat_input_insert(c, "\n", 1); break;
    case '\t': chat_start_picking(c); break;
    case 0x7f: case 0x08: input_delete(c, prev_char(c->input, c->in_cur), c->in_cur); break;
    case 0x01: c->in_cur = 0; break;                      /* Ctrl-A */
    case 0x05: c->in_cur = c->in_len; break;              /* Ctrl-E */
    case 0x15: input_delete(c, 0, c->in_cur); break;      /* Ctrl-U */
    case 0x0b: input_delete(c, c->in_cur, c->in_len); break; /* Ctrl-K */
    case 0x17: {                                           /* Ctrl-W */
        size_t at = c->in_cur;
        while (at > 0 && c->input[at - 1] == ' ') at--;
        while (at > 0 && c->input[at - 1] != ' ' && c->input[at - 1] != '\n') at--;
        input_delete(c, at, c->in_cur);
        break;
    }
    default: break;
    }
}

/* ---- the mouse ---------------------------------------------------------------------------- */

static void app_mouse(struct chat *c, enum backmux_mouse_event ev, int button, int row, int col, int mods) {
    /* The screen layer reports only what the program's mouse mode asks for:
     * with reporting off, the program hears nothing. */
    backmux_screen_mouse_event(c->host.screen, ev, button, row, col, mods);
    flush_screen_input(c);
}

/* A pointer report that is not chat's: the compositor's to route (to the
 * pane under it), or the shell's program's. */
static void pass_pointer(struct chat *c, int b, int x, int y, bool release, enum backmux_mouse_event ev, int button, int row,
                         int col, int mods) {
    if (c->host.app_pointer) c->host.app_pointer(c->host.app, b, x, y, release);
    else app_mouse(c, ev, button, row, col, mods);
}

static bool on_close(const struct chat *c, int row, int col) {
    return row == c->y && col >= c->x + c->w - 3 && col < c->x + c->w;
}

static bool on_shelve(const struct chat *c, int row, int col) {
    return c->float_mgr && c->w >= 12 && row == c->y && col >= c->x + c->w - 6 && col < c->x + c->w - 3;
}

static bool on_pin(const struct chat *c, int row, int col) {
    return c->float_mgr && c->w >= 12 && row == c->y && col >= c->x + c->w - 9 && col < c->x + c->w - 6;
}

static void window_press(struct chat *c, int row, int col) {
    struct layout L;
    struct input_view v;
    chat_view_input(c, c->w - 4, &v);
    chat_layout(c, v.lines, &L);
    chat_set_focus(c, true);
    c->grab = GRAB_HELD;
    if (row == c->y) {
        if (on_close(c, row, col)) c->grab = GRAB_CLOSE;
        else if (on_shelve(c, row, col)) c->grab = GRAB_SHELVE;
        else if (on_pin(c, row, col)) c->grab = GRAB_PIN;
        else {
            c->grab = GRAB_MOVE;
            c->grab_dx = col - c->x;
            c->grab_dy = row - c->y;
        }
    } else if (row == c->y + c->h - 1 && col >= c->x + c->w - 2) {
        c->grab = GRAB_RESIZE;
    } else if (c->removing) {
        return;
    } else if (c->picking && row == L.input_top && !c->naming) {
        chat_pick_confirm(c);
    } else if (!c->picking && row == L.rule) {
        chat_start_picking(c);
    } else if (row == L.footer && c->w >= 43 && col >= c->x + 1 && col <= c->x + 10) {
        toggle_assist(c);
    } else if (c->picking && row == L.body_top) {
        c->searching = true;
    } else if (c->picking && !c->naming && row > L.body_top && row <= L.body_top + c->pick_rows) {
        int n = c->pick_first + row - L.body_top - 1;
        if (n < chat_pick_count(c)) {
            c->pick_sel = n;
            if (col < c->x + 5 || bm_chat_count(c->selection)) chat_pick_toggle(c, false);
            else chat_pick_confirm(c);
        }
    }
    c->dirty = true;
}

static void chat_mouse(struct chat *c, int b, int x, int y, bool release) {
    int row = y - 1, col = x - 1, button = (b & 3) + 1, mods = (b >> 2) & 7;
    bool wheel = (b & 64) != 0, motion = (b & 32) != 0;
    enum backmux_mouse_event ev = wheel ? ((b & 1) ? BACKMUX_MOUSE_WHEEL_DOWN : BACKMUX_MOUSE_WHEEL_UP)
                                     : motion ? BACKMUX_MOUSE_MOTION : release ? BACKMUX_MOUSE_RELEASE : BACKMUX_MOUSE_PRESS;
    bool over = chat_visible(c) && chat_inside(c, row, col);

    /* A gesture belongs to whoever it started on until the button is let go,
     * wherever the pointer wanders in between. */
    if (c->grab == GRAB_APP) {
        pass_pointer(c, b, x, y, release, ev, button, row, col, mods);
        if (release) c->grab = GRAB_NONE;
        return;
    }
    if (c->grab != GRAB_NONE) {
        if (ev == BACKMUX_MOUSE_MOTION && (c->grab == GRAB_MOVE || c->grab == GRAB_RESIZE)) {
            /* The person is placing the window: where it lands (within the
             * terminal) is where it now belongs, at the size it has. */
            chat_stop_aside(c);
            c->uw = c->w;
            c->uh = c->h;
            if (c->grab == GRAB_MOVE) {
                c->ux = col - c->grab_dx;
                c->uy = row - c->grab_dy;
            } else {
                c->ux = c->x;
                c->uy = c->y;
                c->uw = col - c->x + 1;
                c->uh = row - c->y + 1;
            }
            chat_refit(c);
            c->ux = c->x;
            c->uy = c->y;
            c->uw = c->w;
            c->uh = c->h;
            if (c->float_mgr) {
                bm_float_set_user_rect(c->float_mgr, BM_FLOAT_CHAT, (int16_t)c->ux, (int16_t)c->uy,
                                       (uint16_t)c->uw, (uint16_t)c->uh, CHAT_MIN_W, CHAT_MIN_H);
            }
            c->dirty = true;
        } else if (ev == BACKMUX_MOUSE_RELEASE) {
            if (c->grab == GRAB_CLOSE && on_close(c, row, col)) {
                if (c->float_mgr) {
                    bm_float_close(c->float_mgr, BM_FLOAT_CHAT);
                }
                chat_hide(c);
            } else if (c->grab == GRAB_SHELVE && on_shelve(c, row, col) && c->float_mgr) {
                bm_float_open(c->float_mgr, BM_FLOAT_CHAT, (int16_t)c->ux, (int16_t)c->uy,
                              (uint16_t)c->uw, (uint16_t)c->uh, CHAT_MIN_W, CHAT_MIN_H);
                bm_float_shelve(c->float_mgr, BM_FLOAT_CHAT);
                chat_set_focus(c, false);
                c->dirty = true;
            } else if (c->grab == GRAB_PIN && on_pin(c, row, col) && c->float_mgr) {
                bool pinned = bm_float_toggle_pin(c->float_mgr, BM_FLOAT_CHAT);
                chat_set_notice(c, "%s", pinned ? "Pinned" : "Unpinned");
                c->notice_tip = true;
                c->notice_until_ms = c->now + 2000;
                c->dirty = true;
            }
            c->grab = GRAB_NONE;
        }
        return;
    }
    if (ev == BACKMUX_MOUSE_PRESS) {
        if (over) {
            window_press(c, row, col);
        } else if (!c->visible && c->badge_col >= 0 && row == 0 && col >= c->badge_col) {
            chat_open_chat(c);
            c->grab = GRAB_HELD;
        } else {
            /* Outside the window: the keyboard goes back to the shell, and the
             * press is the program's (if it listens for the mouse). */
            chat_set_focus(c, false);
            c->grab = GRAB_APP;
            pass_pointer(c, b, x, y, release, ev, button, row, col, mods);
        }
    } else if (wheel) {
        if (over) scroll_by(c, ev == BACKMUX_MOUSE_WHEEL_UP ? 3 : -3);
        else pass_pointer(c, b, x, y, release, ev, button, row, col, mods);
    } else if (!over) {
        pass_pointer(c, b, x, y, release, ev, button, row, col, mods);
    }
}

/* ---- what the attached terminal sends ----------------------------------------------------- */

static void csi(struct chat *c, const unsigned char *p, size_t n) {
    unsigned char final = p[n - 1];
    if (n >= 6 && p[2] == '<' && (final == 'M' || final == 'm')) {
        int b = 0, x = 0, y = 0;
        char tmp[48];
        size_t k = n - 4 < sizeof(tmp) - 1 ? n - 4 : sizeof(tmp) - 1;
        memcpy(tmp, p + 3, k);
        tmp[k] = '\0';
        if (sscanf(tmp, "%d;%d;%d", &b, &x, &y) == 3) chat_mouse(c, b, x, y, final == 'm');
        return;
    }
    if (!c->focused) {
        to_shell(c, p, n);
        return;
    }
    int num = n > 3 && isdigit(p[2]) ? atoi((const char *)p + 2) : 0;
    switch (final) {
    case 'A': edit_key(c, K_UP); break;
    case 'B': edit_key(c, K_DOWN); break;
    case 'C': edit_key(c, K_RIGHT); break;
    case 'D': edit_key(c, K_LEFT); break;
    case 'H': edit_key(c, K_HOME); break;
    case 'F': edit_key(c, K_END); break;
    case '~':
        if (num == 1 || num == 7) edit_key(c, K_HOME);
        else if (num == 4 || num == 8) edit_key(c, K_END);
        else if (num == 3) edit_key(c, K_DELETE);
        else if (num == 5) edit_key(c, K_PGUP);
        else if (num == 6) edit_key(c, K_PGDN);
        else if (num == 200) c->pasting = true;
        break;
    default: break; /* focus reports and keys chat has no use for */
    }
}

/* Text pasted into chat: as written, newlines kept, nothing interpreted. */
static void paste_text(struct chat *c, const unsigned char *p, size_t n) {
    for (size_t i = 0; i < n; i++) {
        char ch = (char)p[i];
        if (ch == '\r') {
            if (i + 1 < n && p[i + 1] == '\n') continue;
            ch = '\n';
        }
        if (ch == '\t') ch = ' ';
        if ((unsigned char)ch < 0x20 && ch != '\n') continue;
        if (ch == 0x7f) continue;
        if (c->picking) {
            if (ch != '\n') chat_char(c, (unsigned char)ch);
        } else {
            chat_input_insert(c, &ch, 1);
        }
    }
}

static size_t consume_paste(struct chat *c, const unsigned char *p, size_t n) {
    static const char end[] = "\033[201~";
    const unsigned char *hit = memmem(p, n, end, 6);
    if (hit) {
        paste_text(c, p, (size_t)(hit - p));
        c->pasting = false;
        return (size_t)(hit - p) + 6;
    }
    /* Keep back a tail that may be the start of the end marker. */
    size_t keep = n < 5 ? n : 5;
    while (keep > 0 && memcmp(p + n - keep, end, keep) != 0) keep--;
    paste_text(c, p, n - keep);
    return n - keep; /* 0: only a possible marker so far - wait for more */
}

/* The lead key was not followed by one of backmux's keys: it was the
 * program's all along. It goes through (to the shell; chat has no use for
 * it) ahead of whatever was typed after it. */
static void lead_was_typed(struct chat *c) {
    if (!c->lead_pending) return;
    c->lead_pending = false;
    c->dirty = true;
    if (!c->focused) to_shell(c, &c->host.lead, 1);
}

/* One token of input. Returns the bytes it took; 0 = incomplete, wait. */
static size_t consume(struct chat *c, const unsigned char *p, size_t n) {
    if (c->pasting) return consume_paste(c, p, n);
    unsigned char b = p[0];
    /* The lead key waits for the next key, however long that takes: there is
     * no timer, so there is time to read what it offers (the menu is on
     * screen while it waits). Then: the detach key detaches, the chat key
     * opens chat or hands the keyboard over, the lead key again sends one
     * lead key through, and any other key sends both through. A mouse report
     * is not an answer; it is dealt with and the lead key goes on waiting. */
    if (c->lead_pending && b != 0x1b) {
        if (b == c->host.detach_key || b == c->host.key || b == c->host.lead) {
            c->lead_pending = false;
            c->dirty = true;
            if (b == c->host.detach_key) c->want_detach = true;
            else if (b == c->host.key) chat_key(c);
            else if (!c->focused) to_shell(c, &b, 1);
            return 1;
        }
        lead_was_typed(c);
    } else if (b == c->host.lead) {
        c->lead_pending = true;
        c->dirty = true;
        return 1;
    }
    /* With the shell at the keyboard and no mouse reports to pick out, its
     * bytes pass as they are, unparsed and undelayed. */
    bool parse = c->focused || c->mouse_on || c->now - c->mouse_off_ms < CHAT_MOUSE_TAIL_MS;
    if (!parse) {
        size_t k = 1;
        lead_was_typed(c);
        while (k < n && p[k] != c->host.lead) k++;
        to_shell(c, p, k);
        return k;
    }
    if (b == 0x1b) {
        if (n == 1 && c->host.app && c->focused) { esc_key(c); return 1; } /* mux_input already parsed Esc */
        if (n < 2) return 0;
        if (p[1] == '[') {
            size_t k = 2;
            while (k < n && p[k] >= 0x20 && p[k] <= 0x3f) k++;
            if (k >= n) {
                if (k < sizeof(c->pend) - 8) return 0; /* still arriving */
                lead_was_typed(c);
                if (!c->focused) to_shell(c, p, k);    /* not a sequence we know: as it came */
                return k;
            }
            if (p[k] < 0x40 || p[k] > 0x7e) {
                lead_was_typed(c);
                if (!c->focused) to_shell(c, p, k);
                return k;
            }
            if (!(p[2] == '<' && (p[k] == 'M' || p[k] == 'm'))) lead_was_typed(c); /* a key, not the mouse */
            csi(c, p, k + 1);
            return k + 1;
        }
        lead_was_typed(c);
        if (p[1] == 'O') {
            if (n < 3) return 0;
            static const char finals[] = "ABCDHF";
            static const enum edit_key keys[] = {K_UP, K_DOWN, K_RIGHT, K_LEFT, K_HOME, K_END};
            const char *hit = p[2] ? strchr(finals, p[2]) : NULL;
            if (!c->focused) to_shell(c, p, 3);
            else if (hit) edit_key(c, keys[hit - finals]);
            return 3;
        }
        if (p[1] == 0x1b) { /* Esc, then the start of something else */
            if (!c->focused) to_shell(c, p, 1);
            else esc_key(c);
            return 1;
        }
        /* Alt with a key */
        if (!c->focused) to_shell(c, p, 2);
        else if (p[1] == '\r' || p[1] == '\n') {
            if (!c->picking) chat_input_insert(c, "\n", 1);
        }
        return 2;
    }
    if (!c->focused) {
        size_t k = 1;
        while (k < n && p[k] != 0x1b && p[k] != c->host.lead) k++;
        to_shell(c, p, k);
        return k;
    }
    if (b < 0x20 || b == 0x7f) {
        chat_ctrl(c, b);
        return 1;
    }
    size_t need = b < 0x80 ? 1 : (b & 0xe0) == 0xc0 ? 2 : (b & 0xf0) == 0xe0 ? 3 : (b & 0xf8) == 0xf0 ? 4 : 0;
    if (need == 0) return 1; /* not the start of a character */
    if (n < need) return 0;
    uint32_t cp;
    size_t took = comp_utf8_next((const char *)p, need, &cp);
    if (took == need && cp != 0xfffd) chat_char(c, cp);
    return took;
}

void chat_input(struct chat *c, const unsigned char *buf, size_t n, int64_t now) {
    unsigned char stack[8192 + sizeof(c->pend)], *data = stack;
    size_t total = c->pend_len + n;
    c->now = c->input_ms = now;
    if (total > sizeof(stack)) {
        data = malloc(total);
        if (!data) return;
    }
    memcpy(data, c->pend, c->pend_len);
    memcpy(data + c->pend_len, buf, n);
    c->pend_len = 0;
    size_t i = 0;
    while (i < total) {
        size_t used = consume(c, data + i, total - i);
        if (used == 0) break;
        i += used;
    }
    size_t rest = total - i;
    if (rest > sizeof(c->pend)) { /* cannot be a token still arriving */
        if (!c->focused && !c->pasting) to_shell(c, data + i, rest);
        rest = 0;
    }
    memcpy(c->pend, data + i, rest);
    c->pend_len = rest;
    c->pend_ms = now;
    if (data != stack) free(data);
}

bool chat_take_detach(struct chat *c) {
    bool want = c->want_detach;
    c->want_detach = false;
    return want;
}

/* What was left pending never completed. */
void chat_pending_expired(struct chat *c) {
    lead_was_typed(c); /* an Esc (or half a sequence) after the lead key: both were typed */
    if (c->pasting) paste_text(c, c->pend, c->pend_len);
    else if (!c->focused) to_shell(c, c->pend, c->pend_len); /* a lone Esc, or half a sequence: the shell's */
    else if (c->pend_len == 1 && c->pend[0] == 0x1b) esc_key(c); /* the Esc key */
    c->pend_len = 0;
}
