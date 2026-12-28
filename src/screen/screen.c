#include "screen_impl.h"
/* Read-only access to libvterm's input modes (DECCKM, keypad, bracketed paste,
 * mouse protocol), which its public API does not expose. Pinned to the
 * vendored 0.3.3; see third_party/libvterm/README.md. */
#include "../../third_party/libvterm/src/vterm_internal.h"

/* ---- the live terminal --------------------------------------------------- */

/* The emulator's reply that it does not know synchronized output, and the
 * reply sent in its place: known, and off. Why: the terminal a person sees
 * honors it (their own, or the terminal's compositor), and a program told
 * otherwise sends frames that are drawn part by part. */
static const char sync_unknown[] = "\033[?2026;0$y", sync_off[] = "\033[?2026;2$y",
                  sync_on[] = "\033[?2026;1$y";

static void screen_output_cb(const char *s, size_t len, void *user) {
    struct backmux_screen *scr = user;
    if (len == sizeof(sync_unknown) - 1 && !memcmp(s, sync_unknown, len))
        s = scr->sync_active ? sync_on : sync_off;
    if (scr->out_len + len > scr->out_cap) {
        size_t cap = scr->out_cap ? scr->out_cap : 1024;
        while (cap < scr->out_len + len) cap *= 2;
        char *p = realloc(scr->out, cap);
        if (!p) return; /* drop rather than corrupt: replies are best effort */
        scr->out = p;
        scr->out_cap = cap;
    }
    memcpy(scr->out + scr->out_len, s, len);
    scr->out_len += len;
}

static int screen_bell_cb(void *user) {
    struct backmux_screen *scr = user;
    scr->bells++;
    return 1;
}

static int screen_settermprop_cb(VTermProp prop, VTermValue *val, void *user) {
    struct backmux_screen *scr = user;
    if (prop == VTERM_PROP_CURSORSHAPE && scr->live) scr->cursor_shape = val->number;
    if (prop == VTERM_PROP_CURSORBLINK) scr->cursor_blink = val->boolean;
    if (prop != VTERM_PROP_TITLE) return 1;
    if (val->string.initial) {
        scr->title_len = 0;
        scr->title_open = true;
    }
    if (scr->title_open && val->string.str) {
        size_t room = sizeof(scr->title) - 1 - scr->title_len;
        size_t n = val->string.len < room ? val->string.len : room;
        memcpy(scr->title + scr->title_len, val->string.str, n);
        scr->title_len += n;
    }
    scr->title[scr->title_len] = '\0';
    if (val->string.final) scr->title_open = false;
    return 1;
}

void backmux_screen_before_alt_exit(struct backmux_screen *s, void (*callback)(void *), void *ctx) {
    s->before_alt_exit = callback;
    s->alt_ctx = ctx;
}

static void before_alt_exit(void *user) {
    struct backmux_screen *s = user;
    if (s->before_alt_exit) s->before_alt_exit(s->alt_ctx);
}

const VTermScreenCallbacks backmux_screen_callbacks = {
    .before_alt_exit = before_alt_exit,
    .settermprop = screen_settermprop_cb,
    .bell = screen_bell_cb,
};

enum { SCREEN_LIMIT = 1000 };

static int clamp_dim(int v, int max) {
    if (v < 1) return 1;
    return v > max ? max : v;
}

struct backmux_screen *backmux_screen_new(int rows, int cols) {
    struct backmux_screen *s = calloc(1, sizeof(*s));
    if (!s) return NULL;
    s->vt = vterm_new(clamp_dim(rows, SCREEN_LIMIT), clamp_dim(cols, SCREEN_LIMIT));
    if (!s->vt) {
        free(s);
        return NULL;
    }
    vterm_set_utf8(s->vt, 1);
    vterm_output_set_callback(s->vt, screen_output_cb, s);
    s->vs = vterm_obtain_screen(s->vt);
    s->state = vterm_obtain_state(s->vt);
    vterm_screen_enable_altscreen(s->vs, 1);
    vterm_screen_enable_reflow(s->vs, true);
    vterm_screen_set_callbacks(s->vs, &backmux_screen_callbacks, s);
    vterm_screen_reset(s->vs, 1);
    s->live = true;
    backmux_screen_init_selection(s);
    backmux_screen_init_links(s);
    /* Keep bright white distinct from normal white in the ANSI palette. */
    static const uint8_t palette[16][3] = {
        {0x00, 0x00, 0x00}, {0xcd, 0x31, 0x31}, {0x0d, 0xbc, 0x79}, {0xe5, 0xe5, 0x10},
        {0x24, 0x72, 0xc8}, {0xbc, 0x3f, 0xbc}, {0x11, 0xa8, 0xcd}, {0xe5, 0xe5, 0xe5},
        {0x66, 0x66, 0x66}, {0xf1, 0x4c, 0x4c}, {0x23, 0xd1, 0x8b}, {0xf5, 0xf5, 0x43},
        {0x3b, 0x8e, 0xea}, {0xd6, 0x70, 0xd6}, {0x29, 0xb8, 0xdb}, {0xff, 0xff, 0xff},
    };
    for (int i = 0; i < 16; i++) {
        VTermColor c;
        vterm_color_rgb(&c, palette[i][0], palette[i][1], palette[i][2]);
        vterm_state_set_palette_color(s->state, i, &c);
    }
    return s;
}

void backmux_screen_free(struct backmux_screen *s) {
    if (!s) return;
    backmux_screen_end_sync(s);
    vterm_free(s->vt);
    free(s->out);
    free(s->clip);
    free(s->clip_ready);
    free(s->pushrow);
    backmux_screen_free_links(s);
    free(s);
}

void backmux_screen_feed(struct backmux_screen *s, const char *bytes, size_t n) {
    if (s && n > 0) backmux_screen_feed_synced(s, bytes, n);
}

void backmux_screen_resize(struct backmux_screen *s, int rows, int cols) {
    if (!s) return;
    int r = clamp_dim(rows, SCREEN_LIMIT), c = clamp_dim(cols, SCREEN_LIMIT);
    backmux_screen_resize_sync(s, r, c);
    s->pub_gen++;
    vterm_set_size(s->vt, r, c);
}

bool backmux_screen_row_continues(const struct backmux_screen *s, int row) {
    if (!s || !s->state || row < 0 || row >= SCREEN_LIMIT || row >= s->state->rows) return false;
    const VTermLineInfo *info = vterm_state_get_lineinfo(s->state, row);
    return info && info->continuation;
}

void backmux_screen_size(const struct backmux_screen *s, int *rows, int *cols) {
    vterm_get_size(s->vt, rows, cols);
}

void backmux_screen_modes(const struct backmux_screen *s, struct backmux_screen_modes *m) {
    const VTermState *st = s->state;
    memset(m, 0, sizeof(*m));
    m->cursor_visible = st->mode.cursor_visible;
    m->alt_screen = st->mode.alt_screen;
    m->app_cursor_keys = st->mode.cursor;
    m->app_keypad = st->mode.keypad;
    m->bracketed_paste = st->mode.bracketpaste;
    m->focus_report = st->mode.report_focus;
    if (st->mouse_flags & MOUSE_WANT_MOVE) m->mouse = BACKMUX_MOUSE_MOVE;
    else if (st->mouse_flags & MOUSE_WANT_DRAG) m->mouse = BACKMUX_MOUSE_DRAG;
    else if (st->mouse_flags & MOUSE_WANT_CLICK) m->mouse = BACKMUX_MOUSE_CLICK;
    m->mouse_sgr = st->mouse_protocol == MOUSE_SGR;
}

size_t backmux_screen_take_output(struct backmux_screen *s, char *buf, size_t cap) {
    size_t n = s->out_len < cap ? s->out_len : cap;
    if (n == 0) return 0; /* s->out may still be NULL: never hand memcpy a NULL */
    memcpy(buf, s->out, n);
    memmove(s->out, s->out + n, s->out_len - n);
    s->out_len -= n;
    return n;
}

void backmux_screen_discard_output(struct backmux_screen *s) {
    s->out_len = 0;
}

const char *backmux_screen_title(const struct backmux_screen *s) {
    return s->title;
}

int backmux_screen_cursor_style(const struct backmux_screen *s) {
    if (s->cursor_shape < VTERM_PROP_CURSORSHAPE_BLOCK || s->cursor_shape > VTERM_PROP_CURSORSHAPE_BAR_LEFT) return 0;
    /* DECSCUSR: 1/2 block, 3/4 underline, 5/6 bar; odd blinks. */
    return (s->cursor_shape - 1) * 2 + (s->cursor_blink ? 1 : 2);
}

unsigned backmux_screen_take_bells(struct backmux_screen *s) {
    unsigned n = s->bells;
    s->bells = 0;
    return n;
}

int backmux_char_width(uint32_t cp) {
    if (cp < 0x20 || (cp >= 0x7f && cp < 0xa0)) return 0;
    int w = vterm_unicode_width(cp);
    return w < 0 ? 0 : w > 2 ? 2 : w;
}

/* ---- input encoding ------------------------------------------------------ */

static const struct {
    const char *name;
    VTermKey key;
} named_keys[] = {
    {"Enter", VTERM_KEY_ENTER}, {"Return", VTERM_KEY_ENTER}, {"Tab", VTERM_KEY_TAB},
    {"Backspace", VTERM_KEY_BACKSPACE}, {"BSpace", VTERM_KEY_BACKSPACE},
    {"Escape", VTERM_KEY_ESCAPE}, {"Esc", VTERM_KEY_ESCAPE},
    {"Up", VTERM_KEY_UP}, {"Down", VTERM_KEY_DOWN}, {"Left", VTERM_KEY_LEFT}, {"Right", VTERM_KEY_RIGHT},
    {"Insert", VTERM_KEY_INS}, {"Delete", VTERM_KEY_DEL}, {"Del", VTERM_KEY_DEL},
    {"Home", VTERM_KEY_HOME}, {"End", VTERM_KEY_END},
    {"PageUp", VTERM_KEY_PAGEUP}, {"PgUp", VTERM_KEY_PAGEUP},
    {"PageDown", VTERM_KEY_PAGEDOWN}, {"PgDn", VTERM_KEY_PAGEDOWN},
};

static int parse_modifiers(const char **name) {
    int mod = 0;
    const char *p = *name;
    while (p[0] && p[1] == '-' && p[2]) {
        switch (p[0]) {
        case 'C': case 'c': mod |= VTERM_MOD_CTRL; break;
        case 'M': case 'm': case 'A': case 'a': mod |= VTERM_MOD_ALT; break;
        case 'S': case 's': mod |= VTERM_MOD_SHIFT; break;
        default: *name = p; return mod;
        }
        p += 2;
    }
    *name = p;
    return mod;
}

/* Decode one UTF-8 codepoint; returns its length, or 0 when s is not exactly
 * one well-formed codepoint followed by NUL. */
static size_t single_codepoint(const char *s, uint32_t *cp) {
    const unsigned char *u = (const unsigned char *)s;
    size_t len;
    uint32_t c;
    if (u[0] < 0x80) { len = 1; c = u[0]; }
    else if ((u[0] & 0xe0) == 0xc0) { len = 2; c = u[0] & 0x1f; }
    else if ((u[0] & 0xf0) == 0xe0) { len = 3; c = u[0] & 0x0f; }
    else if ((u[0] & 0xf8) == 0xf0) { len = 4; c = u[0] & 0x07; }
    else return 0;
    for (size_t i = 1; i < len; i++) {
        if ((u[i] & 0xc0) != 0x80) return 0;
        c = (c << 6) | (u[i] & 0x3f);
    }
    if (u[len] != '\0') return 0;
    *cp = c;
    return len;
}

int backmux_screen_send_key(struct backmux_screen *s, const char *name) {
    if (!s || !name || !*name) return -1;
    int mod = parse_modifiers(&name);
    for (size_t i = 0; i < sizeof(named_keys) / sizeof(named_keys[0]); i++) {
        if (!strcasecmp(name, named_keys[i].name)) {
            vterm_keyboard_key(s->vt, named_keys[i].key, (VTermModifier)mod);
            return 0;
        }
    }
    if ((name[0] == 'F' || name[0] == 'f') && name[1] >= '1' && name[1] <= '9') {
        char *end = NULL;
        long n = strtol(name + 1, &end, 10);
        if (end && *end == '\0' && n >= 1 && n <= 24) {
            vterm_keyboard_key(s->vt, VTERM_KEY_FUNCTION((int)n), (VTermModifier)mod);
            return 0;
        }
    }
    uint32_t cp = 0;
    if (!strcasecmp(name, "Space")) cp = ' ';
    else if (!single_codepoint(name, &cp)) return -1;
    /* Classic control bytes for Ctrl (C-c is 0x03, C-m is CR, C-[ is ESC);
     * libvterm would send CSI-u for some, which most programs do not read. */
    if ((mod & VTERM_MOD_CTRL) && !(mod & VTERM_MOD_SHIFT) &&
        (cp == ' ' || cp == '@' || (cp >= 'a' && cp <= 'z') || (cp >= 'A' && cp <= 'Z') ||
         (cp >= '[' && cp <= '_') || cp == '?')) {
        char seq[2];
        size_t n = 0;
        if (mod & VTERM_MOD_ALT) seq[n++] = 0x1b;
        if (cp == '?') seq[n++] = 0x7f;
        else if (cp == ' ' || cp == '@') seq[n++] = 0x00;
        else seq[n++] = (char)((cp >= 'a' && cp <= 'z' ? cp - 32 : cp) & 0x1f);
        screen_output_cb(seq, n, s);
        return 0;
    }
    vterm_keyboard_unichar(s->vt, cp, (VTermModifier)mod);
    return 0;
}

void backmux_screen_send_paste(struct backmux_screen *s, const char *text, size_t n) {
    vterm_keyboard_start_paste(s->vt); /* emits ESC[200~ only in mode 2004 */
    screen_output_cb(text, n, s);
    vterm_keyboard_end_paste(s->vt);
}

int backmux_screen_send_mouse(struct backmux_screen *s, const char *action, int button, int row, int col) {
    if (!s->state->mouse_flags) return 1;
    int rows = 0, cols = 0;
    vterm_get_size(s->vt, &rows, &cols);
    if (row < 0) row = 0;
    if (col < 0) col = 0;
    if (row >= rows) row = rows - 1;
    if (col >= cols) col = cols - 1;
    /* The legacy byte encoding stops at cell 223 (one byte, offset 33);
     * libvterm clamps silently, so report it. */
    bool clamped = s->state->mouse_protocol == MOUSE_X10 && (col > 222 || row > 222);
    if (button < 1 || button > 3) button = 1;
    if (!strcmp(action, "scroll-up") || !strcmp(action, "scroll-down")) {
        vterm_mouse_move(s->vt, row, col, VTERM_MOD_NONE);
        int b = action[7] == 'u' ? 4 : 5;
        vterm_mouse_button(s->vt, b, true, VTERM_MOD_NONE);
        return clamped ? 2 : 0;
    }
    vterm_mouse_move(s->vt, row, col, VTERM_MOD_NONE);
    if (!strcmp(action, "press")) vterm_mouse_button(s->vt, button, true, VTERM_MOD_NONE);
    else if (!strcmp(action, "release")) vterm_mouse_button(s->vt, button, false, VTERM_MOD_NONE);
    else if (!strcmp(action, "click")) {
        vterm_mouse_button(s->vt, button, true, VTERM_MOD_NONE);
        vterm_mouse_button(s->vt, button, false, VTERM_MOD_NONE);
    } else if (!strcmp(action, "move") || !strcmp(action, "drag")) {
        /* the move above already reported motion (drag if a button is held) */
    } else {
        return -1;
    }
    return clamped ? 2 : 0;
}

void backmux_screen_mouse_event(struct backmux_screen *s, enum backmux_mouse_event ev, int button, int row, int col, int mods) {
    int rows = 0, cols = 0;
    vterm_get_size(s->vt, &rows, &cols);
    if (row < 0) row = 0;
    if (col < 0) col = 0;
    if (row >= rows) row = rows - 1;
    if (col >= cols) col = cols - 1;
    if (button < 1 || button > 3) button = 1;
    VTermModifier mod = (VTermModifier)(mods & (VTERM_MOD_SHIFT | VTERM_MOD_ALT | VTERM_MOD_CTRL));
    /* libvterm reports only what the program's mouse mode asks for, and
     * tracks which buttons are down so a drag reads as one. */
    vterm_mouse_move(s->vt, row, col, mod);
    switch (ev) {
    case BACKMUX_MOUSE_PRESS: vterm_mouse_button(s->vt, button, true, mod); break;
    case BACKMUX_MOUSE_RELEASE: vterm_mouse_button(s->vt, button, false, mod); break;
    case BACKMUX_MOUSE_WHEEL_UP: vterm_mouse_button(s->vt, 4, true, mod); break;
    case BACKMUX_MOUSE_WHEEL_DOWN: vterm_mouse_button(s->vt, 5, true, mod); break;
    case BACKMUX_MOUSE_MOTION: break;
    }
}

/* ---- snapshots ----------------------------------------------------------- */

static int live_header(const struct backmux_screen *s, struct backmux_snapshot *out) {
    int rows = 0, cols = 0;
    if (!s || !s->vt || !s->state || !s->vs) return -1;
    vterm_get_size(s->vt, &rows, &cols);
    /* The terminal dimensions drive allocation, while the state owns
     * the row metadata. Both must describe the same bounded grid. */
    if (rows < 1 || rows > SCREEN_LIMIT || cols < 1 || cols > SCREEN_LIMIT ||
        rows != s->state->rows || cols != s->state->cols || s->state->vt != s->vt) return -1;
    out->rows = (uint16_t)rows;
    out->cols = (uint16_t)cols;
    VTermPos cur;
    vterm_state_get_cursorpos(s->state, &cur);
    out->cursor_row = (uint16_t)(cur.row < 0 ? 0 : cur.row);
    out->cursor_col = (uint16_t)(cur.col < 0 ? 0 : (cur.col >= cols ? cols - 1 : cur.col));
    backmux_screen_modes(s, &out->modes);
    return 0;
}

bool backmux_screen_display_cursor(const struct backmux_screen *s, int *row, int *col, bool *visible) {
    struct backmux_snapshot live;
    const struct backmux_snapshot *view = &live;
    if (s && s->sync_active && s->sync_snap_valid)
        view = &s->sync_snap;
    else if (live_header(s, &live) != 0)
        return false;
    *row = view->cursor_row;
    *col = view->cursor_col;
    *visible = view->modes.cursor_visible;
    return true;
}

int backmux_screen_capture_live(const struct backmux_screen *s, struct backmux_snapshot *out) {
    memset(out, 0, sizeof(*out));
    if (live_header(s, out) != 0) return -1;
    int rows = out->rows, cols = out->cols;
    out->cells = calloc((size_t)rows * (size_t)cols, sizeof(*out->cells));
    if (!out->cells) return -1;
    memcpy(out->title, s->title, sizeof(out->title));
    for (int r = 0; r < rows; r++) {
        for (int c = 0; c < cols; c++) {
            VTermScreenCell vc;
            if (vterm_screen_get_cell(s->vs, (VTermPos){.row = r, .col = c}, &vc))
                backmux_screen_cell_of(s, &vc, &out->cells[(size_t)r * cols + c]);
        }
        if (r > 0 && backmux_screen_row_continues(s, r))
            out->cells[(size_t)r * cols].flags |= BACKMUX_CELL_WRAPPED;
    }
    return 0;
}

void backmux_snapshot_free(struct backmux_snapshot *snap) {
    if (!snap) return;
    free(snap->cells);
    snap->cells = NULL;
}

/* ---- text ---------------------------------------------------------------- */

size_t backmux_utf8_encode(uint32_t cp, char *out, size_t n) {
    if (cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff)) cp = 0xfffd;
    if (cp < 0x80) {
        if (n < 1) return 0;
        out[0] = (char)cp;
        return 1;
    }
    if (cp < 0x800) {
        if (n < 2) return 0;
        out[0] = (char)(0xc0 | cp >> 6);
        out[1] = (char)(0x80 | (cp & 0x3f));
        return 2;
    }
    if (cp < 0x10000) {
        if (n < 3) return 0;
        out[0] = (char)(0xe0 | cp >> 12);
        out[1] = (char)(0x80 | (cp >> 6 & 0x3f));
        out[2] = (char)(0x80 | (cp & 0x3f));
        return 3;
    }
    if (n < 4) return 0;
    out[0] = (char)(0xf0 | cp >> 18);
    out[1] = (char)(0x80 | (cp >> 12 & 0x3f));
    out[2] = (char)(0x80 | (cp >> 6 & 0x3f));
    out[3] = (char)(0x80 | (cp & 0x3f));
    return 4;
}

/* ---- repaint ------------------------------------------------------------- */

static int buf_append(char **buf, size_t *len, size_t *cap, const char *s, size_t n) {
    if (*len + n + 1 > *cap) {
        size_t nc = *cap ? *cap : 4096;
        while (nc < *len + n + 1) nc *= 2;
        char *p = realloc(*buf, nc);
        if (!p) return -1;
        *buf = p;
        *cap = nc;
    }
    memcpy(*buf + *len, s, n);
    *len += n;
    (*buf)[*len] = '\0';
    return 0;
}

static int buf_printf(char **buf, size_t *len, size_t *cap, const char *fmt, ...) {
    char tmp[128];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(tmp, sizeof(tmp), fmt, ap);
    va_end(ap);
    if (n < 0) return -1;
    return buf_append(buf, len, cap, tmp, (size_t)n < sizeof(tmp) ? (size_t)n : sizeof(tmp) - 1);
}

static bool same_pen(const struct backmux_cell *a, const struct backmux_cell *b) {
    const uint8_t kind = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_INDEXED;
    return a->attrs == b->attrs && (a->flags & kind) == (b->flags & kind) && !memcmp(a->fg, b->fg, 3) &&
           !memcmp(a->bg, b->bg, 3) && a->fg_idx == b->fg_idx && a->bg_idx == b->bg_idx;
}

static int emit_pen(const struct backmux_cell *c, char **buf, size_t *len, size_t *cap) {
    char sgr[96];
    int n = snprintf(sgr, sizeof(sgr), "\033[0");
    if (c->attrs & BACKMUX_ATTR_BOLD) n += snprintf(sgr + n, sizeof(sgr) - n, ";1");
    if (c->attrs & BACKMUX_ATTR_DIM) n += snprintf(sgr + n, sizeof(sgr) - n, ";2");
    if (c->attrs & BACKMUX_ATTR_ITALIC) n += snprintf(sgr + n, sizeof(sgr) - n, ";3");
    if (c->attrs & BACKMUX_ATTR_UNDERLINE) n += snprintf(sgr + n, sizeof(sgr) - n, ";4");
    if (c->attrs & BACKMUX_ATTR_BLINK) n += snprintf(sgr + n, sizeof(sgr) - n, ";5");
    if (c->attrs & BACKMUX_ATTR_REVERSE) n += snprintf(sgr + n, sizeof(sgr) - n, ";7");
    if (c->attrs & BACKMUX_ATTR_CONCEAL) n += snprintf(sgr + n, sizeof(sgr) - n, ";8");
    if (c->attrs & BACKMUX_ATTR_STRIKE) n += snprintf(sgr + n, sizeof(sgr) - n, ";9");
    /* A palette color goes back as its index, never as the RGB this screen
     * resolved it to: the terminal on the other end has its own palette, and
     * an RGB here overrode it - colors shifted while a repaint was on screen
     * and came back when the program next drew. Only a color the program
     * gave as RGB is sent as RGB. */
    if (c->flags & BACKMUX_CELL_FG_INDEXED) {
        if (c->fg_idx < 8) n += snprintf(sgr + n, sizeof(sgr) - n, ";3%u", c->fg_idx);
        else if (c->fg_idx < 16) n += snprintf(sgr + n, sizeof(sgr) - n, ";9%u", (unsigned)(c->fg_idx - 8));
        else n += snprintf(sgr + n, sizeof(sgr) - n, ";38;5;%u", c->fg_idx);
    } else if (!(c->flags & BACKMUX_CELL_FG_DEFAULT)) {
        n += snprintf(sgr + n, sizeof(sgr) - n, ";38;2;%u;%u;%u", c->fg[0], c->fg[1], c->fg[2]);
    }
    if (c->flags & BACKMUX_CELL_BG_INDEXED) {
        if (c->bg_idx < 8) n += snprintf(sgr + n, sizeof(sgr) - n, ";4%u", c->bg_idx);
        else if (c->bg_idx < 16) n += snprintf(sgr + n, sizeof(sgr) - n, ";10%u", (unsigned)(c->bg_idx - 8));
        else n += snprintf(sgr + n, sizeof(sgr) - n, ";48;5;%u", c->bg_idx);
    } else if (!(c->flags & BACKMUX_CELL_BG_DEFAULT)) {
        n += snprintf(sgr + n, sizeof(sgr) - n, ";48;2;%u;%u;%u", c->bg[0], c->bg[1], c->bg[2]);
    }
    n += snprintf(sgr + n, sizeof(sgr) - n, "m");
    return buf_append(buf, len, cap, sgr, (size_t)n < sizeof(sgr) ? (size_t)n : sizeof(sgr) - 1);
}

/* A cell's characters, or a space for a blank cell. */
static int emit_text(const struct backmux_cell *c, char **buf, size_t *len, size_t *cap) {
    char u[BACKMUX_CELL_UTF8];
    size_t n = backmux_cell_utf8(c, u);
    return n ? buf_append(buf, len, cap, u, n) : buf_append(buf, len, cap, " ", 1);
}

/* One row as it looked: its text with its colors and styles (palette
 * colors as palette indexes), trailing blanks dropped, then a reset - no
 * cursor movement, so it can be printed into a terminal's scrollback. */
int backmux_snapshot_row_ansi(const struct backmux_snapshot *snap, int row, char **buf, size_t *len, size_t *cap) {
    if (row < 0 || row >= snap->rows) return 0;
    const struct backmux_cell *cells = snap->cells + (size_t)row * snap->cols;
    int end = snap->cols;
    while (end > 0) {
        const struct backmux_cell *c = &cells[end - 1];
        bool blank = (c->ch == 0 || c->ch == ' ') && c->width != 0 && (c->flags & BACKMUX_CELL_BG_DEFAULT) &&
                     !(c->attrs & (BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_UNDERLINE | BACKMUX_ATTR_STRIKE));
        if (!blank) break;
        end--;
    }
    const struct backmux_cell *pen = NULL;
    for (int col = 0; col < end; col++) {
        const struct backmux_cell *c = &cells[col];
        if (c->width == 0) continue; /* the right half of a wide character */
        if (!pen || !same_pen(pen, c)) {
            if (emit_pen(c, buf, len, cap) != 0) return -1;
            pen = c;
        }
        if (emit_text(c, buf, len, cap) != 0) return -1;
    }
    return buf_append(buf, len, cap, "\033[0m", 4);
}

static int row_last_used(const struct backmux_snapshot *snap, int r) {
    int last = snap->cols - 1;
    while (last >= 0) {
        const struct backmux_cell *c = &snap->cells[(size_t)r * snap->cols + last];
        if (c->ch != 0 || c->width == 0 || c->attrs || (c->flags & BACKMUX_CELL_BG_DEFAULT) == 0) break;
        last--;
    }
    return last;
}

static bool row_can_soft_wrap(const struct backmux_snapshot *snap, int r) {
    if (r + 1 >= snap->rows || !(snap->cells[(size_t)(r + 1) * snap->cols].flags & BACKMUX_CELL_WRAPPED)) return false;
    if (row_last_used(snap, r + 1) < 0) return false;
    for (int c = 0; c < snap->cols; c++) {
        const struct backmux_cell *cell = &snap->cells[(size_t)r * snap->cols + c];
        if (cell->width != 1 || cell->ch >= 0x80 || cell->marks != 0) return false;
    }
    return true;
}

int backmux_snapshot_repaint(const struct backmux_snapshot *snap, char **buf, size_t *len, size_t *cap) {
    static const char clear[] = "\033[0m\033[H\033[2J";
    if (buf_append(buf, len, cap, clear, sizeof(clear) - 1) != 0) return -1;
    bool soft_wrapped = false;
    for (int r = 0; r < snap->rows; r++) {
        const struct backmux_cell *pen = NULL;
        bool wraps_next = row_can_soft_wrap(snap, r);
        /* Stop at the last non-blank default cell unless soft-wrapping to r+1. */
        int last = wraps_next ? snap->cols - 1 : row_last_used(snap, r);
        if (last < 0) {
            soft_wrapped = false;
            continue;
        }
        if (!soft_wrapped && buf_printf(buf, len, cap, "\033[%d;1H", r + 1) != 0) return -1;
        soft_wrapped = wraps_next;
        for (int col = 0; col <= last; col++) {
            const struct backmux_cell *c = &snap->cells[(size_t)r * snap->cols + col];
            if (c->width == 0) continue;
            if (!pen || !same_pen(pen, c)) {
                if (emit_pen(c, buf, len, cap) != 0) return -1;
                pen = c;
            }
            if (emit_text(c, buf, len, cap) != 0) return -1;
        }
        if (pen && buf_append(buf, len, cap, "\033[0m", 4) != 0) return -1;
    }
    const struct backmux_screen_modes *m = &snap->modes;
    if (buf_printf(buf, len, cap, "\033[?1%c\033%c\033[?2004%c\033[?1004%c",
                   m->app_cursor_keys ? 'h' : 'l', m->app_keypad ? '=' : '>',
                   m->bracketed_paste ? 'h' : 'l', m->focus_report ? 'h' : 'l') != 0)
        return -1;
    /* The program's mouse mode, stated either way: off too. Why: whatever
     * drew this terminal before (the compositor reports every movement)
     * may have left reporting on, and a repaint must leave the terminal as
     * the program has it - else each movement is typed into a shell. */
    if (buf_printf(buf, len, cap, "\033[?1000l\033[?1002l\033[?1003l\033[?1006l") != 0) return -1;
    if (m->mouse != BACKMUX_MOUSE_NONE &&
        buf_printf(buf, len, cap, "\033[?%dh%s",
                   m->mouse == BACKMUX_MOUSE_MOVE ? 1003 : m->mouse == BACKMUX_MOUSE_DRAG ? 1002 : 1000,
                   m->mouse_sgr ? "\033[?1006h" : "") != 0)
        return -1;
    return buf_printf(buf, len, cap, "\033[%d;%dH\033[?25%c", snap->cursor_row + 1, snap->cursor_col + 1,
                      m->cursor_visible ? 'h' : 'l');
}
