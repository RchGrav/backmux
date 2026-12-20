#include "chat_impl.h"

/* ---- looks ----------------------------------------------------------------- */

static const struct comp_style ST_TITLE = {BACKMUX_ATTR_BOLD, 231, 25};
static const struct comp_style ST_TITLE_IDLE = {0, 252, 240};
static const struct comp_style ST_BODY = {0, 252, 235};
static const struct comp_style ST_DIM = {0, 245, 235};
static const struct comp_style ST_YOU = {BACKMUX_ATTR_BOLD, 110, 235};
static const struct comp_style ST_PEER = {BACKMUX_ATTR_BOLD, 150, 235};
static const struct comp_style ST_BAD = {BACKMUX_ATTR_BOLD, 210, 235};
static const struct comp_style ST_INPUT = {0, 255, 238};
static const struct comp_style ST_INPUT_HINT = {0, 246, 238};
static const struct comp_style ST_SEL = {BACKMUX_ATTR_BOLD, 231, 24};
static const struct comp_style ST_BADGE = {BACKMUX_ATTR_BOLD, 231, 25};
static const struct comp_style ST_AGENT = {0, 179, 235};  /* the harness's name: a quiet amber */
static const struct comp_style ST_ASSIST = {BACKMUX_ATTR_BOLD, 16, 179};
/* ---- text layout -------------------------------------------------------------- */

/* The next display line of text, from *pos (0 to begin): it breaks at a
 * newline, at the last space that fits, or mid-word when one word is wider
 * than the line. Returns false once every line has been given; a text that
 * ends in a newline (or is empty) has one last, empty line. */
#define WRAP_DONE SIZE_MAX
static bool wrap_next(const char *text, size_t len, int width, bool words, size_t *pos, size_t *start, size_t *end) {
    if (*pos == WRAP_DONE || width < 1) return false;
    size_t i = *pos, last_space = SIZE_MAX;
    int cols = 0;
    *start = i;
    while (i < len) {
        uint32_t cp;
        size_t n = comp_utf8_next(text + i, len - i, &cp);
        if (cp == '\n') {
            *end = i;
            *pos = i + n;
            return true;
        }
        int w = cp < 0x20 ? 1 : backmux_char_width(cp);
        if (cols + w > width && i > *start) {
            if (words && last_space != SIZE_MAX && last_space > *start) {
                *end = last_space;
                *pos = last_space + 1;
            } else {
                *end = i;
                *pos = i;
            }
            return true;
        }
        if (cp == ' ') last_space = i;
        cols += w;
        i += n;
    }
    *end = len;
    *pos = WRAP_DONE;
    return true;
}

static int count_lines(const char *text, size_t len, int width, bool words) {
    size_t pos = 0, s, e;
    int n = 0;
    while (wrap_next(text, len, width, words, &pos, &s, &e)) n++;
    return n;
}

/* A message in the conversation: a header line, its text, and a note when
 * the Assist request went with it. */
/* A message's text never changes, so its wrapped line count is kept for the
 * width it was counted at: a frame does not re-wrap the whole history. */
static int msg_text_lines(struct chat_msg *m, int width) {
    if (m->wrap_width != width) {
        m->text_lines = count_lines(m->text, m->len, width - 1, true);
        m->wrap_width = width;
    }
    return m->text_lines;
}

int chat_msg_lines(struct chat_msg *m, int width) {
    return 1 + (int)m->nresults + msg_text_lines(m, width) + (m->with_assist ? 1 : 0) +
           (m->state == MSG_FAILED ? count_lines(m->note, strlen(m->note), width - 1, true) : 0);
}

void chat_layout(const struct chat *c, int input_lines, struct layout *L) {
    memset(L, 0, sizeof(*L));
    L->rule = L->footer = -1;
    if (c->h >= CHAT_MIN_H) {
        int k = input_lines < 1 ? 1 : input_lines > CHAT_INPUT_ROWS ? CHAT_INPUT_ROWS : input_lines;
        if (c->picking) k = 1;
        while (k > 1 && c->h - 3 - k < 2) k--; /* the conversation keeps two rows */
        L->footer = c->y + c->h - 1;
        L->input_rows = k;
        L->input_top = L->footer - k;
        L->rule = L->input_top - 1;
        L->body_top = c->y + 1;
        L->body_rows = L->rule - L->body_top;
    } else {
        /* A terminal too small for the whole window: the title, the message
         * line, and what fits between. */
        L->input_rows = c->h >= 2 ? 1 : 0;
        L->input_top = c->y + c->h - 1;
        L->body_top = c->y + 1;
        L->body_rows = c->h - 1 - L->input_rows;
    }
    if (L->body_rows < 0) L->body_rows = 0;
}

/* The draft, wrapped at exactly `width` columns (no word wrap: the cursor
 * must sit where the next character will land). */
void chat_view_input(const struct chat *c, int width, struct input_view *v) {
    v->lines = 1;
    v->starts[0] = 0;
    v->cur_line = v->cur_col = 0;
    int col = 0;
    if (width < 1) width = 1;
    for (size_t i = 0; i <= c->in_len;) {
        if (i == c->in_cur) {
            v->cur_line = v->lines - 1;
            v->cur_col = col;
        }
        if (i == c->in_len) break;
        uint32_t cp;
        size_t n = comp_utf8_next(c->input + i, c->in_len - i, &cp);
        if (cp == '\n') {
            i += n;
            if (v->lines < (int)(sizeof(v->starts) / sizeof(v->starts[0]))) v->starts[v->lines++] = i;
            col = 0;
            continue;
        }
        int w = cp < 0x20 ? 1 : backmux_char_width(cp);
        if (col + w > width && col > 0) {
            if (v->lines < (int)(sizeof(v->starts) / sizeof(v->starts[0]))) v->starts[v->lines++] = i;
            col = 0;
            if (i == c->in_cur) {
                v->cur_line = v->lines - 1;
                v->cur_col = 0;
            }
        }
        col += w;
        i += n;
    }
}

/* ---- drawing ---------------------------------------------------------------------------------- */

/* What the lead key offers, shown for as long as it waits. */
static void lead_menu(const struct chat *c, char *out, size_t n) {
    char lead[12], detach[12], key[12];
    chat_key_name(c->host.lead, lead);
    chat_key_name(c->host.detach_key, detach);
    chat_key_name(c->host.key, key);
    /* (in the window, kept short enough for its default width) */
    if (c->visible) snprintf(out, n, "%s: detach | %s: %s | %s: send prefix", detach, key, c->focused ? "program" : "chat", lead);
    else snprintf(out, n, "%s: detach | %s: chat | %s: send %s", detach, key, lead, lead);
}

static int put(struct chat *c, int row, int col, int max, const char *s, const struct comp_style *st) {
    return max > 0 ? comp_text(c->comp, row, col, max, s, strlen(s), st) : 0;
}

static void draw_history(struct chat *c, const struct layout *L) {
    struct chat_thread *t = c->current;
    int width = c->w - 2, total = 0;
    if (width < 2 || L->body_rows < 1) return;
    for (int i = 0; i < t->count; i++) total += chat_msg_lines(&t->msgs[i], width);
    int max_scroll = total > L->body_rows ? total - L->body_rows : 0;
    if (t->scroll > max_scroll) t->scroll = max_scroll;
    /* Bottom-anchored: line 0 is the newest; the view shows lines
     * [scroll, scroll + body_rows). */
    int below = 0;
    for (int i = t->count - 1; i >= 0 && below < t->scroll + L->body_rows; i--) {
        struct chat_msg *m = &t->msgs[i];
        int lines = chat_msg_lines(m, width);
        int text_lines = msg_text_lines(m, width);
        /* One forward pass over the text: wrap state carries from line to
         * line, and the pass stops once a line falls below the view. */
        size_t text_pos = 0, note_pos = 0;
        /* this message's k-th line sits `below + lines - 1 - k` lines up */
        for (int k = 0; k < lines; k++) {
            int up = below + lines - 1 - k - t->scroll;
            if (up < 0) break;
            bool shown = up < L->body_rows;
            int row = L->body_top + L->body_rows - 1 - up;
            if (k == 0 && !shown) continue;
            if (k == 0) {
                char when[16] = "", head[CHAT_KEY_LEN + 32];
                struct tm tmv;
                if (localtime_r(&m->at, &tmv)) strftime(when, sizeof(when), "%H:%M", &tmv);
                bool mine = m->state != MSG_IN;
                /* Yours under your process's name, not "you": the name the
                 * other side sees and answers. */
                /* Padded to 15 (the longest generated name), so the time
                 * starts at one column; a longer name pushes it out, never
                 * cut. Why: times that line up read as a column. */
                snprintf(head, sizeof(head), "%-15s", mine ? (c->self[0] ? c->self : "you") : m->sender[0] ? m->sender : t->label);
                int used = put(c, row, c->x + 1, width, head, mine ? &ST_YOU : &ST_PEER);
                used += put(c, row, c->x + 1 + used, width - used, " ", &ST_DIM);
                used += put(c, row, c->x + 1 + used, width - used, when, &ST_DIM);
                if (m->results) continue;
                if (m->state == MSG_SENDING) put(c, row, c->x + 1 + used, width - used, " \xc2\xb7 sending...", &ST_DIM);
                else if (m->state == MSG_QUEUED) put(c, row, c->x + 1 + used, width - used, " \xc2\xb7 queued", &ST_DIM);
                else if (m->state == MSG_SENT) put(c, row, c->x + 1 + used, width - used, " \xc2\xb7 delivered", &ST_DIM);
                else if (m->state == MSG_FAILED) put(c, row, c->x + 1 + used, width - used, " \xc2\xb7 NOT DELIVERED", &ST_BAD);
                continue;
            }
            /* then its text, the note that a screen went along, and - when it
             * was not delivered - why, in full */
            const char *from = m->text;
            size_t from_len = m->len, *pos = &text_pos;
            const struct comp_style *st = &ST_BODY;
            if (k > text_lines) {
                if (m->with_assist && k == text_lines + 1) {
                    if (shown) put(c, row, c->x + 2, width - 1, "[Assist request included]", &ST_DIM);
                    continue;
                }
                if (m->results) {
                    if (!shown) continue;
                    struct chat_msg *r = &m->results[k - text_lines - 1 - (int)m->with_assist];
                    char status[CHAT_KEY_LEN + 160];
                    const char *state = r->state == MSG_FAILED ? "failed" : r->state == MSG_SENT ?
                                        "delivered" : r->state == MSG_QUEUED ? "queued" : "sending";
                    snprintf(status, sizeof(status), "%s  %s  %s", state, r->recipient, r->note);
                    put(c, row, c->x + 2, width - 1, status, r->state == MSG_FAILED ? &ST_BAD : &ST_DIM);
                    continue;
                }
                from = m->note;
                from_len = strlen(m->note);
                st = &ST_BAD;
                pos = &note_pos;
            }
            size_t s = 0, e = 0;
            if (!wrap_next(from, from_len, width - 1, true, pos, &s, &e)) continue;
            if (shown) comp_text(c->comp, row, c->x + 2, width - 1, from + s, e - s, st);
        }
        below += lines;
    }
    if (t->count == 0) {
        put(c, L->body_top, c->x + 1, width, "No messages. Enter sends a message.", &ST_DIM);
    }
}

static int text_cols(const char *text) {
    int cols = 0;
    size_t len = strlen(text);
    for (size_t i = 0; i < len;) {
        uint32_t cp;
        i += comp_utf8_next(text + i, len - i, &cp);
        cols += cp < 0x80 ? 1 : backmux_char_width(cp);
    }
    return cols;
}

static void put_label(struct chat *c, int row, int col, int width, const char *text, const struct comp_style *st) {
    if (width < 1) return;
    if (text_cols(text) <= width) put(c, row, col, width, text, st);
    else {
        put(c, row, col, width - 1, text, st);
        comp_put(c->comp, row, col + width - 1, 0x2026, st);
    }
}

static void picker_status(const struct pick_entry *e, char out[32]) {
    if (e->unread) snprintf(out, 32, "%d new", e->unread);
    else if (!e->running && e->kind == TH_CALL) strcpy(out, "ended");
    else out[0] = 0;
}

/* Measure the entire list so scrolling and filtering keep the columns in place.
 * Rows without a program can use both columns for the conversation name. */
static int picker_name_width(const struct chat *c, int available) {
    int name = 0, program = 0, status = 0;
    for (int i = 0; i < c->npicks; i++) {
        const struct pick_entry *e = &c->picks[i];
        char tail[32];
        picker_status(e, tail);
        int w = (int)strlen(tail);
        if (w > status) status = w;
        if (!e->agent[0]) continue;
        w = text_cols(e->label);
        if (w > name) name = w;
        w = text_cols(e->agent);
        if (w > program) program = w;
    }
    if (status) available -= status + 2;
    available -= 2;
    if (program > available / 2) program = available / 2;
    return name < available - program ? name : available - program;
}

static void draw_picker(struct chat *c, const struct layout *L) {
    int width = c->w - 2, row = L->body_top;
    if (L->body_rows < 1 || width < 4) return;
    const struct comp_style *field = c->naming || c->searching ? &ST_INPUT : &ST_DIM;
    comp_fill(c->comp, row, c->x + 1, width, field);
    const char *prompt = c->naming ? "Channel: #" : "Search: ";
    const char *value = c->naming ? c->channel : c->filter;
    int used = put(c, row, c->x + 1, width, prompt, field);
    int skip = (int)strlen(value) - (width - used - 1);
    if (skip > 0 && skip <= (int)strlen(value)) value += skip;
    used += put(c, row, c->x + 1 + used, width - used, value, field);
    if (c->naming || c->searching) {
        c->cur_row = row;
        c->cur_col = c->x + 1 + used;
    }
    int n = chat_pick_count(c), shown = L->body_rows - 1, first = 0;
    if (L->body_rows >= 4) shown--; /* the last row explains the keys */
    if (shown > 0 && c->pick_sel >= shown) first = c->pick_sel - shown + 1;
    c->pick_first = first;
    c->pick_rows = shown;
    int name_width = picker_name_width(c, width - 6); /* checkbox and pointer */
    for (int i = 0; i < shown && first + i < n; i++) {
        const struct pick_entry *e = chat_pick_at(c, first + i);
        bool sel = first + i == c->pick_sel;
        const struct comp_style *st = sel ? &ST_SEL : &ST_BODY;
        int r = row + 1 + i;
        comp_fill(c->comp, r, c->x + 1, width, st);
        int role = bm_chat_role(c->selection, e->kind == TH_OPERATOR, e->key);
        const char *mark = e->kind == TH_GROUP ? "[+] " : e->kind == TH_OUTSIDE ? "    " :
                           role == 1 ? "[x] " : role == 2 ? "[c] " : "[ ] ";
        int u = put(c, r, c->x + 1, width, mark, sel ? st : role ? &ST_PEER : &ST_DIM);
        u += put(c, r, c->x + 1 + u, width - u, sel ? "\xe2\x96\xb8 " : "  ", st);
        char tail[32];
        picker_status(e, tail);
        int end = width;
        int len = (int)strlen(tail);
        if (len && width - u >= len + 3) {
            put(c, r, c->x + 1 + width - len, len, tail, sel ? st : &ST_DIM);
            end -= len + 2;
        }
        if (e->agent[0] && name_width > 0 && name_width + 2 < end - u) {
            put_label(c, r, c->x + 1 + u, name_width, e->label, st);
            u += name_width + 2;
            put_label(c, r, c->x + 1 + u, end - u, e->agent, sel ? st : &ST_AGENT);
        } else put_label(c, r, c->x + 1 + u, end - u, e->label, st);
    }
    if (n == 0) {
        put(c, row + 1 < L->body_top + L->body_rows ? row + 1 : row, c->x + 1, width,
            c->filter_len ? "No matching recipients." : "No recipients available.", &ST_DIM);
    }
    if (L->body_rows >= 4) {
        const struct pick_entry *e = chat_pick_at(c, c->pick_sel);
        const char *hint = c->naming ? "Letters, digits, dots, _ or -" :
                           e && e->kind == TH_GROUP ? (width < 40 ? "Space Edit  Delete Remove" :
                               c->searching ? "Tab List     Space Edit  Delete Remove" :
                                              "Tab Search   Space Edit  Delete Remove") :
                           width < 44 ? "Space To  → Cc  # Channel" :
                           c->searching ? "Tab List     Space To   Right Cc   # Channel" :
                           "Tab Search   Space To   Right Cc   # Channel";
        put(c, L->body_top + L->body_rows - 1, c->x + 1, width, hint, &ST_DIM);
    }
}

void chat_draw_window(struct chat *c) {
    struct layout L;
    struct input_view v;
    int text_w = c->w - 4; /* a margin each side, and the "> " */
    chat_view_input(c, text_w, &v);
    chat_layout(c, v.lines, &L);
    c->body_rows = L.body_rows;
    for (int r = c->y; r < c->y + c->h; r++) comp_fill(c->comp, r, c->x, c->w, &ST_BODY);

    /* title bar: the handle to drag, Pin (◈/◇), Shelve (−), and Close (×) */
    const struct comp_style *ts = c->focused ? &ST_TITLE : &ST_TITLE_IDLE;
    bool controls = c->float_mgr && c->w >= 12;
    comp_fill(c->comp, c->y, c->x, c->w, ts);
    if (controls) {
        bool pinned = bm_float_is_pinned(c->float_mgr, BM_FLOAT_CHAT);
        comp_put(c->comp, c->y, c->x + c->w - 8, pinned ? 0x25c8 : 0x25c7, ts);
        comp_put(c->comp, c->y, c->x + c->w - 5, 0x2212, ts);
    }
    comp_put(c->comp, c->y, c->x + c->w - 2, 0xd7, ts);
    c->cur_row = -1;
    if (c->removing) {
        int x = c->x + 1, width = c->w - 2;
        const char *title = *bm_chat_name(c->removing->group) ? "Remove channel" : "Remove group";
        put(c, c->y, x, width - 3, title, ts);
        if (L.body_rows > 0) put_label(c, L.body_top, x, width, c->removing->label, &ST_PEER);
        if (L.body_rows > 1) put(c, L.body_top + 1, x, width, "Remove from this terminal?", &ST_BODY);
        if (L.input_rows) put(c, L.input_top, x, width, "Discard history and draft", &ST_BAD);
        if (L.footer >= 0) put(c, L.footer, x, width, "Enter Remove  Esc Cancel", &ST_BODY);
        return;
    }
    /* "<you> chat -> <them>": both ends of the conversation, and the way
     * your messages go. Why: the title is the one line always in view, and
     * it is where you look to learn your own name (the one others reply to). */
    int room = c->w - (controls ? 11 : 5), used = 0;
    const char *picker_title = "chat -> Select recipient";
    bool show_self = !c->picking || text_cols(c->self) + 1 + text_cols(picker_title) <= room;
    if (c->picking && room < text_cols(picker_title)) picker_title = "Select recipient";
    if (c->self[0] && show_self) {
        used += put(c, c->y, c->x + 1, room, c->self, ts);
        used += put(c, c->y, c->x + 1 + used, room - used, " ", ts);
    }
    used += put(c, c->y, c->x + 1 + used, room - used, c->picking ? picker_title : "chat", ts);
    if (!c->picking && c->current) {
        used += put(c, c->y, c->x + 1 + used, room - used, " -> ", ts);
        used += put(c, c->y, c->x + 1 + used, room - used, c->current->label, ts);
        if (c->current->agent[0]) {
            used += put(c, c->y, c->x + 1 + used, room - used, " \xc2\xb7 ", ts);
            used += put(c, c->y, c->x + 1 + used, room - used, c->current->agent, ts);
        }
    }
    int others = chat_total_unread(c, c->picking ? NULL : c->current);
    if (others) {
        char more[32];
        snprintf(more, sizeof(more), "  +%d new", others);
        put(c, c->y, c->x + 1 + used, room - used, more, ts);
    }

    if (c->picking) draw_picker(c, &L);
    else if (c->current) draw_history(c, &L);
    else if (L.body_rows > 0) put(c, L.body_top, c->x + 1, c->w - 2, "Tab: select recipient", &ST_DIM);

    if (L.rule >= 0) {
        for (int i = 0; i < c->w; i++) comp_put(c->comp, L.rule, c->x + i, 0x2500, &ST_DIM);
        char menu[96];
        lead_menu(c, menu, sizeof(menu));
        if (c->lead_pending || c->notice[0]) {
            const char *line = c->lead_pending ? menu : c->notice;
            const struct comp_style *ns = c->lead_pending || c->notice_tip ? &ST_SEL : &ST_BAD;
            int u = put(c, L.rule, c->x + 1, c->w - 2, " ", ns);
            u += put(c, L.rule, c->x + 1 + u, c->w - 3 - u, line, ns);
            put(c, L.rule, c->x + 1 + u, c->w - 2 - u, " ", ns);
        } else if (c->w < 43 && (c->picking ? c->pick_assist : c->assist)) {
            put(c, L.rule, c->x + 1, c->w - 2, "[x] Assist  Ctrl-S", &ST_ASSIST);
        } else if (c->current && !c->picking && c->current->group) {
            char names[CHAT_KEY_LEN * 2];
            bm_chat_summary(c->current->group, names, sizeof(names));
            put(c, L.rule, c->x + 1, 4, "To: ", &ST_DIM);
            if ((int)strlen(names) > c->w - 6 && c->w > 18) {
                snprintf(names + c->w - 16, 11, "... (%zu)", bm_chat_count(c->current->group));
            }
            put(c, L.rule, c->x + 5, c->w - 6, names, &ST_PEER);
        } else if (c->current && !c->picking && c->current->scroll > 0) {
            put(c, L.rule, c->x + 2, c->w - 4, " earlier messages shown \xc2\xb7 PgDn ", &ST_DIM);
        }
    }

    if (c->picking && L.input_rows) {
        char summary[CHAT_KEY_LEN * 2] = "";
        size_t n = bm_chat_count(c->selection);
        const struct pick_entry *item = chat_pick_at(c, c->pick_sel);
        if (n) bm_chat_summary(c->selection, summary, sizeof(summary));
        else if (item) snprintf(summary, sizeof(summary), "%s", item->label);
        char line[sizeof(summary) + ALIAS_MAX_LEN + 64];
        snprintf(line, sizeof(line), "%s%s%sTo: %s", *c->channel ? "#" : "", c->channel,
                 *c->channel ? "  " : "", summary);
        comp_fill(c->comp, L.input_top, c->x, c->w, &ST_INPUT);
        put_label(c, L.input_top, c->x + 1, c->w - 2, line, &ST_INPUT);
    }

    /* the message line(s) */
    int first = v.cur_line >= L.input_rows ? v.cur_line - L.input_rows + 1 : 0;
    for (int i = 0; !c->picking && i < L.input_rows; i++) {
        int row = L.input_top + i, line = first + i;
        comp_fill(c->comp, row, c->x, c->w, &ST_INPUT);
        put(c, row, c->x + 1, 2, line == 0 ? "> " : "  ", &ST_INPUT_HINT);
        if (line < v.lines && c->in_len > 0) {
            size_t s = v.starts[line], e = line + 1 < v.lines ? v.starts[line + 1] : c->in_len;
            if (e > s && c->input[e - 1] == '\n') e--;
            if (e > s) comp_text(c->comp, row, c->x + 3, text_w, c->input + s, e - s, &ST_INPUT);
        }
        if (c->in_len == 0 && i == 0) {
            char hint[CHAT_LABEL_LEN + 32];
            if (c->current && c->current->kind != TH_OUTSIDE) snprintf(hint, sizeof(hint), "message %s", c->current->label);
            else snprintf(hint, sizeof(hint), "Tab: select recipient");
            put(c, row, c->x + 3, text_w, hint, &ST_INPUT_HINT);
        }
        if (!c->picking && line == v.cur_line) {
            c->cur_row = row;
            c->cur_col = c->x + 3 + (v.cur_col < text_w ? v.cur_col : text_w - 1);
        }
    }

    if (L.footer >= 0) {
        char hint[96];
        int width = c->w - 3;
        int u = 0;
        bool assist = c->picking ? c->pick_assist : c->assist;
        if (width >= 40) {
            u = put(c, L.footer, c->x + 1, width, assist ? "[x] Assist " : "[ ] Assist ",
                    assist ? &ST_ASSIST : &ST_DIM);
        }
        const char *ctrl = width - u >= 34 ? "Ctrl-S  " : "";
        if (!c->focused && !c->can_quick_focus) {
            char keys[24];
            chat_keys(c, keys);
            snprintf(hint, sizeof(hint), "%s Focus", keys);
        } else if (c->naming) snprintf(hint, sizeof(hint), "Enter Save  Esc Back");
        else if (c->picking) {
            size_t n = bm_chat_count(c->selection);
            if (n) snprintf(hint, sizeof(hint), "%sEnter Select %zu  Esc Hide", ctrl, n);
            else snprintf(hint, sizeof(hint), "%sEnter Select  Esc Hide", ctrl);
        } else if (width - u < 28) snprintf(hint, sizeof(hint), "Tab To Enter Send Esc Up");
        else snprintf(hint, sizeof(hint), "%sTab To  Enter Send  Esc Back", width - u >= 36 ? ctrl : "");
        put(c, L.footer, c->x + 1 + u, width - u, hint, &ST_DIM);
        comp_put(c->comp, L.footer, c->x + c->w - 1, 0x25e2, &ST_DIM); /* the corner to resize by */
    }
}

/* With chat hidden: what is unread, or (just after attaching) how to open it. */
void chat_draw_badge(struct chat *c) {
    char text[CHAT_LABEL_LEN + 96] = "", key[24], menu[96];
    int unread = chat_total_unread(c, NULL);
    chat_keys(c, key);
    c->badge_col = -1;
    if (c->lead_pending) {
        lead_menu(c, menu, sizeof(menu));
        snprintf(text, sizeof(text), " %s ", menu);
    } else if (unread) {
        const struct chat_thread *from = NULL;
        int senders = 0;
        for (int i = 0; i < c->nthreads; i++)
            if (c->threads[i]->unread) {
                from = c->threads[i];
                senders++;
            }
        if (senders == 1) snprintf(text, sizeof(text), " chat: %d new from %.40s | %s ", unread, from->label, key);
        else snprintf(text, sizeof(text), " chat: %d new | %s ", unread, key);
    }
    if (!text[0]) return;
    int len = (int)strlen(text);
    if (len > c->tcols) len = c->tcols;
    c->badge_col = c->tcols - len;
    comp_text(c->comp, 0, c->badge_col, len, text, strlen(text), &ST_BADGE);
}
