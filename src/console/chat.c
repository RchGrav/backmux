/* Chat window, conversation history, and input routing for either a broker
 * or the pane compositor. Managed processes have conversations keyed by
 * Backmux ID; named inboxes have conversations keyed by inbox name.
 * Messages without a reply address share a separate conversation.
 *
 * Outgoing messages use the message transport. Incoming messages appear in
 * the chat window; only forwarded keyboard and mouse input reaches the
 * underlying program. */

#include "chat_impl.h"
#include "backmux/app.h"

/* ---- small helpers ---------------------------------------------------------- */

void chat_set_notice(struct chat *c, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(c->notice, sizeof(c->notice), fmt, ap);
    va_end(ap);
    c->notice_tip = false;
    c->notice_until_ms = c->now + CHAT_NOTICE_MS;
    c->dirty = true;
}

/* A key as a person reads it: 0x10 -> "Ctrl-P", NUL -> "Ctrl-Space", a
 * printable key as itself. */
void chat_key_name(unsigned char key, char out[12]) {
    if (key == 0) snprintf(out, 12, "Ctrl-Space");
    else if (key < 0x20) snprintf(out, 12, "Ctrl-%c", key | 0x40);
    else snprintf(out, 12, "%c", key);
}

/* The two keys that reach chat: "Ctrl-Space c". */
void chat_keys(const struct chat *c, char out[24]) {
    char lead[12], key[12];
    chat_key_name(c->host.lead, lead);
    chat_key_name(c->host.key, key);
    snprintf(out, 24, "%s %s", lead, key);
}

/* On-screen help, shown at the moment it is useful and gone a few seconds
 * later: what just happened, and the key that undoes it. `what` goes before
 * the key's name, `then` after it, as a line in the window while it is up;
 * nothing while it is hidden (no corner pop-ups: they cover the programs).
 * Like everything drawn here, it never reaches the shell, its screen, or
 * its log. */
static void set_tip(struct chat *c, const char *what, const char *then) {
    char key[24];
    chat_keys(c, key);
    if (c->visible) {
        /* the key first: in a narrow window the end of the line is cut off */
        snprintf(c->notice, sizeof(c->notice), "%s: %s | %s", key, then, what);
        c->notice_tip = true;
        c->notice_until_ms = c->now + CHAT_NOTICE_MS;
    }
    c->dirty = true;
}

int chat_total_unread(const struct chat *c, const struct chat_thread *except) {
    int n = 0;
    for (int i = 0; i < c->nthreads; i++)
        if (c->threads[i] != except) n += c->threads[i]->unread;
    return n;
}

/* ---- conversations ----------------------------------------------------------- */

void chat_free_thread(struct chat_thread *t) {
    if (!t) return;
    for (int i = 0; i < t->count; i++) {
        free(t->msgs[i].text);
        free(t->msgs[i].results);
    }
    free(t->draft);
    bm_chat_free(t->group);
    free(t->msgs);
    free(t);
}

bool chat_thread_busy(const struct chat *c, const struct chat_thread *t) {
    for (int i = 0; i < CHAT_MAX_OUTBOUND; i++)
        if (c->out[i].pid && c->out[i].thread == t) return true;
    return false;
}

static struct chat_thread *find_thread(const struct chat *c, enum thread_kind kind, const char *key) {
    for (int i = 0; i < c->nthreads; i++)
        if (c->threads[i]->kind == kind && !strcmp(c->threads[i]->key, key)) return c->threads[i];
    return NULL;
}

struct chat_thread *chat_get_thread(struct chat *c, enum thread_kind kind, const char *key, const char *label) {
    struct chat_thread *t = find_thread(c, kind, key);
    if (!t) {
        if (c->nthreads == CHAT_MAX_THREADS) {
            /* Full: the conversation left alone longest makes room. */
            int oldest = -1;
            for (int i = 0; i < c->nthreads; i++) {
                struct chat_thread *o = c->threads[i];
                if (o == c->current || o == c->previous || o->draft_len || o->group || chat_thread_busy(c, o)) continue;
                if (oldest < 0 || o->active_ms < c->threads[oldest]->active_ms) oldest = i;
            }
            if (oldest < 0) return NULL;
            chat_free_thread(c->threads[oldest]);
            c->threads[oldest] = c->threads[--c->nthreads];
        }
        t = calloc(1, sizeof(*t));
        if (!t) return NULL;
        t->kind = kind;
        snprintf(t->key, sizeof(t->key), "%s", key);
        c->threads[c->nthreads++] = t;
    }
    if (label && *label) snprintf(t->label, sizeof(t->label), "%s", label);
    t->active_ms = c->now;
    return t;
}

struct chat_msg *chat_add_msg(struct chat_thread *t, enum msg_state state, const char *text, size_t len) {
    if (t->count == CHAT_MAX_MSGS) {
        free(t->msgs[0].text);
        free(t->msgs[0].results);
        memmove(t->msgs, t->msgs + 1, (size_t)(t->count - 1) * sizeof(*t->msgs));
        t->count--;
    }
    if (t->count == t->cap) {
        int cap = t->cap ? t->cap * 2 : 16;
        struct chat_msg *p = realloc(t->msgs, (size_t)cap * sizeof(*p));
        if (!p) return NULL;
        t->msgs = p;
        t->cap = cap;
    }
    struct chat_msg *m = &t->msgs[t->count];
    memset(m, 0, sizeof(*m));
    m->text = malloc(len + 1);
    if (!m->text) return NULL;
    memcpy(m->text, text, len);
    m->text[len] = '\0';
    m->len = len;
    m->state = state;
    m->at = time(NULL);
    t->count++;
    return m;
}

bool chat_inside(const struct chat *c, int row, int col) {
    return row >= c->y && row < c->y + c->h && col >= c->x && col < c->x + c->w;
}

/* ---- incoming ------------------------------------------------------------------------- */

void chat_inbound(struct chat *c, const char *sender_id, const char *label, bool operator, const char *text, size_t len) {
    struct chat_thread *t = NULL;
    for (int i = 0; sender_id && *sender_id && i < c->nthreads; i++) {
        struct chat_thread *item = c->threads[i];
        if (item->group && bm_chat_matches(item->group, operator, sender_id, text, len)) {
            t = item;
            break;
        }
    }
    if (!t) t = sender_id && *sender_id
                                ? chat_get_thread(c, operator ? TH_OPERATOR : TH_CALL, sender_id, label ? label : sender_id)
                                : chat_get_thread(c, TH_OUTSIDE, "", "outside backmux");
    if (!t) return; /* every conversation is in use: backmux msg --received still has it */
    if (len > CHAT_MAX_INBOUND) len = CHAT_MAX_INBOUND;
    while (len > 0 && (text[len - 1] == '\n' || text[len - 1] == '\r' || text[len - 1] == ' ')) len--;
    struct chat_msg *m = chat_add_msg(t, MSG_IN, text, len);
    if (!m) return;
    if (t->group) snprintf(m->sender, sizeof(m->sender), "%s", label ? label : sender_id);
    t->active_ms = c->now;
    bool seen = c->attached && c->visible && !c->picking && c->current == t;
    if (!seen) t->unread++;
    else if (t->scroll > 0) t->scroll += chat_msg_lines(m, c->w - 2); /* keep the lines being read in place */
    c->dirty = true;
}

/* ---- keys, when chat has the keyboard ------------------------------------------------- */

void chat_hide(struct chat *c) {
    c->visible = c->focused = false;
    if (c->float_mgr) bm_float_close(c->float_mgr, BM_FLOAT_CHAT);
    chat_stop_aside(c);
    c->removing = NULL;
    c->picking = false;
    c->notice[0] = '\0';
    set_tip(c, "chat hidden", "open chat");
}


/* Who the keyboard is for, while the window is up. Handing it to the shell
 * says so in the window: the title bar dims, but that alone is easy to miss,
 * and typing into the wrong one is the mistake this window invites. */
void chat_set_focus(struct chat *c, bool chat) {
    if (c->focused == chat) return;
    c->focused = chat;
    if (chat) {
        if (c->notice_tip) c->notice[0] = '\0';
        if (c->current && !c->picking) c->current->unread = 0;
    } else if (c->visible) {
        c->removing = NULL;
        set_tip(c, c->host.program ? "program has keyboard focus" : "shell has keyboard focus", "focus chat");
    }
    c->dirty = true;
}

void chat_open_chat(struct chat *c) {
    chat_prune_threads(c); /* history replayed from the log may name processes long gone */
    c->visible = c->focused = true;
    chat_self_label(c, c->self, sizeof(c->self));
    chat_place(c);
    if (c->current) chat_show_thread(c, c->current);
    else {
        /* Straight to the conversation that has something new, if any. */
        struct chat_thread *unread = NULL;
        for (int i = 0; i < c->nthreads && !unread; i++)
            if (c->threads[i]->unread) unread = c->threads[i];
        if (unread) chat_show_thread(c, unread);
        else chat_start_picking(c);
    }
    c->dirty = true;
}

/* The chat key: open chat, or hand the keyboard between chat and the shell. */
void chat_key(struct chat *c) {
    if (!c->visible) chat_open_chat(c);
    else chat_set_focus(c, !c->focused);
    c->dirty = true;
}

/* ---- timers --------------------------------------------------------------------------------- */

int64_t chat_due_in(const struct chat *c, int64_t now) {
    int64_t due = INT64_MAX, d;
    if (c->pend_len > 0) {
        d = c->pend_ms + (c->pasting ? 1000 : CHAT_ESC_MS) - now;
        if (d < due) due = d;
    }
    if (c->pasting) {
        d = c->input_ms + 1000 - now;
        if (d < due) due = d;
    }
    if (c->notice[0]) {
        d = c->notice_until_ms - now;
        if (d < due) due = d;
    }
    /* Only fall back to periodic picker polling when the OS provides no
     * directory change notification fd (bm_chat_cache_watch_fd < 0). */
    if (c->attached && c->visible && c->picking && bm_chat_cache_watch_fd(c->cache) < 0) {
        d = c->picks_ms + CHAT_PICK_REFRESH_MS - now;
        if (d < due) due = d;
    } else if (bm_chat_cache_watch_fd(c->cache) < 0 && c->attached && c->visible && c->current) {
        /* Fallback only when OS provides no directory watch for record_dir. */
        d = c->prune_ms + CHAT_PICK_REFRESH_MS - now;
        if (d < due) due = d;
    }
    for (int i = 0; i < CHAT_MAX_OUTBOUND; i++)
        if (c->out[i].pid && 1000 < due) due = 1000;
    return due < 0 ? 0 : due;
}

void chat_tick(struct chat *c, int64_t now) {
    c->now = now;
    if (c->pend_len > 0 && now - c->pend_ms >= (c->pasting ? 1000 : CHAT_ESC_MS)) {
        chat_pending_expired(c);
        c->dirty = true;
    }
    if (c->pasting && now - c->input_ms >= 1000) c->pasting = false; /* the end marker never came */
    if (c->notice[0] && now >= c->notice_until_ms) {
        c->notice[0] = '\0';
        c->dirty = true;
    }
    bool watching = bm_chat_cache_watch_fd(c->cache) >= 0;
    if (!watching && now - c->prune_ms >= CHAT_PICK_REFRESH_MS) {
        c->prune_ms = now;
        bm_chat_cache_mark_dirty(c->cache);
        chat_prune_threads(c);
    }
    if (!watching && c->attached && c->visible && c->picking && now - c->picks_ms >= CHAT_PICK_REFRESH_MS) {
        bm_chat_cache_mark_dirty(c->cache);
        chat_refresh_picks(c);
        int n = chat_pick_count(c);
        if (c->pick_sel >= n) c->pick_sel = n > 0 ? n - 1 : 0;
        c->dirty = true;
    }
    chat_reap_sends(c);
}

bool chat_wants_frame(const struct chat *c) {
    return c->attached && (c->dirty || c->screen_dirty);
}

void chat_screen_changed(struct chat *c) {
    c->screen_dirty = true;
}

int chat_render(struct chat *c, int64_t now, void *context, comp_writer emit) {
    uint64_t id;
    c->now = now;
    if (!c->attached) return 0;
    const struct backmux_snapshot *snap = backmux_screen_view(c->host.screen, &id);
    if (!snap) return -1;
    comp_begin(c->comp, snap);
    if (c->visible) {
        chat_move_step(c, now);
        chat_draw_window(c);
        c->badge_col = -1;
    } else {
        chat_draw_badge(c);
    }

    struct comp_want want;
    memset(&want, 0, sizeof(want));
    want.mouse = snap->modes.mouse;
    /* While the window is up its title bar and corner must be draggable:
     * presses, releases and drags are reported even if the program wants
     * none of them (those outside the window are then simply dropped). */
    if (c->visible && want.mouse < BACKMUX_MOUSE_DRAG) want.mouse = BACKMUX_MOUSE_DRAG;
    if (c->mouse_on && want.mouse == BACKMUX_MOUSE_NONE) c->mouse_off_ms = now;
    c->mouse_on = want.mouse != BACKMUX_MOUSE_NONE;
    if (c->visible && c->focused) {
        want.bracketed_paste = true; /* a paste arrives whole, never as keys */
        want.cursor_visible = c->cur_row >= 0;
        want.cursor_row = c->cur_row < 0 ? 0 : c->cur_row;
        want.cursor_col = c->cur_col;
    } else {
        want.app_cursor_keys = snap->modes.app_cursor_keys;
        want.app_keypad = snap->modes.app_keypad;
        want.bracketed_paste = snap->modes.bracketed_paste;
        want.focus_report = snap->modes.focus_report;
        want.cursor_row = snap->cursor_row;
        want.cursor_col = snap->cursor_col;
        /* The shell's cursor, unless the window (or the terminal's edge) hides it. */
        want.cursor_visible = snap->modes.cursor_visible && snap->cursor_row < c->trows && snap->cursor_col < c->tcols &&
                              !(c->visible && chat_inside(c, snap->cursor_row, snap->cursor_col)) &&
                              !(c->badge_col >= 0 && snap->cursor_row == 0 && snap->cursor_col >= c->badge_col);
    }
    want.cursor_style = backmux_screen_cursor_style(c->host.screen);
    want.title = backmux_screen_title(c->host.screen);
    want.bell = backmux_screen_take_bells(c->host.screen) > 0;
    c->dirty = c->screen_dirty = false;
    size_t len = 0;
    if (comp_flush(c->comp, &want, &c->out_buf, &len, &c->out_cap) != 0) return -1;
    if (len && emit(context, c->out_buf, len) != 0) {
        comp_invalidate(c->comp);
        return -1;
    }
    return 0;
}

/* ---- life ----------------------------------------------------------------------------------------- */

struct chat *chat_new(const struct chat_host *host) {
    struct chat *c = calloc(1, sizeof(*c));
    if (!c) return NULL;
    c->host = *host;
    if (!c->host.lead) c->host.lead = BACKMUX_LEAD_KEY_DEFAULT;
    if (!c->host.detach_key) c->host.detach_key = BACKMUX_DETACH_KEY_DEFAULT;
    if (!c->host.key) c->host.key = BACKMUX_CHAT_KEY_DEFAULT;
    c->comp = comp_new();
    c->badge_col = -1;
    c->cur_row = -1;
    if (!c->comp) {
        free(c);
        return NULL;
    }
    c->selection = bm_chat_new();
    if (c->host.store)
        c->cache = bm_chat_cache_open(c->host.store->base, c->host.store->record_dir);
    return c;
}

void chat_free(struct chat *c) {
    if (!c) return;
    for (int i = 0; i < c->nthreads; i++) chat_free_thread(c->threads[i]);
    for (int i = 0; i < CHAT_MAX_OUTBOUND; i++)
        if (c->out[i].pid && c->out[i].fd >= 0) close(c->out[i].fd);
    bm_chat_cache_close(c->cache);
    bm_chat_free(c->selection);
    free(c->out_buf);
    comp_free(c->comp);
    free(c->input);
    free(c);
}

void chat_terminal_resized(struct chat *c, int rows, int cols) {
    if (rows < 1 || cols < 1) return;
    bool changed = c->trows != rows || c->tcols != cols; /* why only then: chat_stop_aside */
    c->trows = rows, c->tcols = cols;
    (void)comp_set_size(c->comp, rows, cols);
    if (changed) chat_stop_aside(c);
    if (c->placed) chat_refit(c);
    c->dirty = true;
}

void chat_attached(struct chat *c, int rows, int cols, int64_t now) {
    c->now = now;
    c->attached = true;
    c->grab = GRAB_NONE;
    c->pend_len = 0;
    c->pasting = false;
    c->mouse_on = false;
    chat_terminal_resized(c, rows, cols);
    /* The name is read on every attach, not first when the chat opens, and
     * the tip is the name alone. Why: it is what msg, screenshot and attach take,
     * and whoever starts or rejoins a shell or tool had no way to learn it
     * until they chatted; the command they just typed needs no repeating.
     * -it shows it in a corner banner; with the chat window on, this tip is
     * that banner. */
    chat_self_label(c, c->self, sizeof(c->self));
    if (!c->visible) set_tip(c, c->self, "chat");
    comp_invalidate(c->comp); /* a fresh terminal: paint it all, set every mode */
    /* What arrived for the conversation on show while nobody was attached is
     * in front of them now. */
    if (c->visible && c->current && !c->picking) c->current->unread = 0;
    c->dirty = true;
}

void chat_detached(struct chat *c) {
    c->attached = false;
    c->grab = GRAB_NONE;
    c->pend_len = 0;
    c->pasting = false;
    c->lead_pending = c->want_detach = false;
    /* The window, the keyboard's place, and the draft are as they were when
     * the person comes back. */
}

/* ---- hosted by the compositor ------------------------------------------------------------- */

void chat_ready(struct chat *c, int rows, int cols, int64_t now) {
    c->now = now;
    c->attached = true;
    c->grab = GRAB_NONE;
    c->pend_len = 0;
    c->pasting = false;
    chat_terminal_resized(c, rows, cols);
    chat_self_label(c, c->self, sizeof(c->self));
    c->dirty = true;
}

void chat_set_screen(struct chat *c, struct backmux_screen *screen, const char *name) {
    c->host.screen = screen;
    snprintf(c->screen_name, sizeof(c->screen_name), "%s", name ? name : "");
}

void chat_toggle(struct chat *c) {
    chat_key(c);
}

void chat_open_on(struct chat *c, const char *call_id, const char *label) {
    enum thread_kind kind = call_id && strchr(call_id, '@') ? TH_OPERATOR : TH_CALL; /* name@machine: linked */
    struct chat_thread *t = call_id && *call_id ? chat_get_thread(c, kind, call_id, label ? label : call_id) : NULL;
    if (t) chat_show_thread(c, t);
    if (!c->visible) chat_open_chat(c);
    chat_set_focus(c, true);
}

void chat_put_away(struct chat *c) {
    if (c->float_mgr) bm_float_close(c->float_mgr, BM_FLOAT_CHAT);
    if (c->visible) chat_hide(c);
}

size_t chat_draft(const struct chat *c, char *text, size_t cap, char *call_id, size_t idn, char *label, size_t ln) {
    const struct chat_thread *t = c->current;
    /* A single-address draft handoff cannot identify a recipient list. */
    if (t && t->group) return 0;
    if (t && t->kind != TH_CALL && !(t->kind == TH_OPERATOR && strchr(t->key, '@'))) t = NULL;
    if (idn) snprintf(call_id, idn, "%s", t ? t->key : "");
    if (ln) snprintf(label, ln, "%s", t ? t->label : "");
    if (c->in_len && cap) memcpy(text, c->input, c->in_len < cap ? c->in_len : cap);
    return c->in_len;
}

void chat_set_draft(struct chat *c, const char *text, size_t len) {
    if (len > CHAT_MAX_INPUT) { /* cut at a character's start */
        len = CHAT_MAX_INPUT;
        while (len && ((unsigned char)text[len] & 0xC0) == 0x80) len--;
    }
    c->in_len = c->in_cur = 0;
    if (c->input) c->input[0] = '\0';
    chat_input_insert(c, text, len);
    c->dirty = true;
}

bool chat_has_keyboard(const struct chat *c) {
    return chat_visible(c) && c->focused;
}

void chat_set_lead(struct chat *c, unsigned char lead) {
    if (!c) return;
    c->host.lead = lead;
    c->dirty = true;
}

bool chat_covers(const struct chat *c, int row, int col) {
    bool shown = chat_visible(c);
    return (shown && chat_inside(c, row, col)) || (!shown && c->badge_col >= 0 && row == 0 && col >= c->badge_col);
}

bool chat_dragging(const struct chat *c) {
    return c->grab != GRAB_NONE;
}

void chat_set_on_sent(struct chat *c, void (*fn)(void *app, const char *label, const char *text, size_t len)) {
    c->on_sent = fn;
}

void chat_bind_history(struct chat *c, struct bm_chat_history *hist, void (*on_ready)(void *app)) {
    if (!c) return;
    c->hist = hist;
    c->on_hist_ready = on_ready;
}

void chat_replay(struct chat *c, bool mine, const char *key, const char *label, bool operator, time_t at,
                 const char *text, size_t len) {
    struct chat_thread *t = key && *key ? chat_get_thread(c, operator ? TH_OPERATOR : TH_CALL, key, label ? label : key)
                                        : chat_get_thread(c, TH_OUTSIDE, "", "outside backmux");
    if (!t) return;
    struct chat_msg *m = chat_add_msg(t, mine ? MSG_SENT : MSG_IN, text, len);
    if (!m) return;
    m->at = at;
    /* Keep chronological order if live messages arrived before async replay finished. */
    int i = t->count - 1;
    while (i > 0 && t->msgs[i - 1].at > at) {
        struct chat_msg tmp = t->msgs[i];
        t->msgs[i] = t->msgs[i - 1];
        t->msgs[i - 1] = tmp;
        i--;
    }
}

void chat_draw(struct chat *c, struct compositor *comp, int64_t now, struct comp_want *want) {
    struct compositor *own = c->comp;
    c->comp = comp;
    c->now = now;
    /* the compositor always asks for the pointer: chat picks out what is
     * its own, and hands the rest back */
    c->mouse_on = true;
    bool shown = chat_visible(c);
    if (shown) {
        chat_move_step(c, now);
        chat_draw_window(c);
        c->badge_col = -1;
    } else if (c->host.app_pointer) {
        c->badge_col = -1; /* the compositor says what is unread, in a pane's footer */
    } else {
        chat_draw_badge(c);
    }
    if (shown && c->focused) {
        want->bracketed_paste = true; /* a paste arrives whole, never as keys */
        want->cursor_visible = c->cur_row >= 0;
        if (c->cur_row >= 0) {
            want->cursor_row = c->cur_row;
            want->cursor_col = c->cur_col;
        }
    } else if (shown && chat_inside(c, want->cursor_row, want->cursor_col)) {
        want->cursor_visible = false;
    }
    c->comp = own;
    c->dirty = c->screen_dirty = false;
}

bool chat_visible(const struct chat *c) {
    return c->visible && !(c->float_mgr && bm_float_is_shelved(c->float_mgr, BM_FLOAT_CHAT));
}

void chat_set_float_mgr(struct chat *c, struct bm_float_mgr *mgr) {
    if (c) c->float_mgr = mgr;
}

int chat_unread(const struct chat *c) {
    return chat_total_unread(c, NULL);
}

/* The conversation with a process on show, without taking the keyboard: the
 * person moved to that process's pane. */
void chat_show_call(struct chat *c, const char *call_id, const char *label) {
    if (!c->visible || !call_id || !*call_id) return;
    struct chat_thread *t = chat_get_thread(c, TH_CALL, call_id, label ? label : call_id);
    if (t && t != c->current) chat_show_thread(c, t);
}

/* Whether chat has anything drawn: the window, a drag of it, or its corner
 * hint. The compositor keeps the screen until it has nothing, so nothing of
 * chat is left behind when it hands the terminal back. */
bool chat_on_screen(const struct chat *c, int64_t now) {
    (void)now;
    return c->visible || c->grab != GRAB_NONE || (!c->host.app_pointer && chat_total_unread(c, NULL) > 0);
}
