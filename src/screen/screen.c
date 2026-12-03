#include "screen_impl.h"
/* Read-only access to libvterm's input modes (DECCKM, keypad, bracketed paste,
 * mouse protocol), which its public API does not expose. Pinned to the
 * vendored 0.3.3; see third_party/libvterm/README.md. */
#include "../../third_party/libvterm/src/vterm_internal.h"

/* ---- the live terminal --------------------------------------------------- */

/* The emulator's reply that it does not know synchronized output, and the
 * reply sent in its place: known, and off. Why: the terminal a person sees
 * honors it (their own, or the workspace's compositor), and a program told
 * otherwise sends frames that are drawn part by part. */
static const char sync_unknown[] = "\033[?2026;0$y", sync_known[] = "\033[?2026;2$y";

static void screen_output_cb(const char *s, size_t len, void *user) {
    struct backmux_screen *scr = user;
    if (len == sizeof(sync_unknown) - 1 && !memcmp(s, sync_unknown, len)) s = sync_known;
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

const VTermScreenCallbacks backmux_screen_callbacks = {
    .settermprop = screen_settermprop_cb,
    .bell = screen_bell_cb,
};

static int clamp_dim(int v, int max) {
    if (v < 1) return 1;
    return v > max ? max : v;
}

struct backmux_screen *backmux_screen_new(int rows, int cols) {
    struct backmux_screen *s = calloc(1, sizeof(*s));
    if (!s) return NULL;
    s->vt = vterm_new(clamp_dim(rows, 1000), clamp_dim(cols, 1000));
    if (!s->vt) {
        free(s);
        return NULL;
    }
    vterm_set_utf8(s->vt, 1);
    vterm_output_set_callback(s->vt, screen_output_cb, s);
    s->vs = vterm_obtain_screen(s->vt);
    s->state = vterm_obtain_state(s->vt);
    vterm_screen_enable_altscreen(s->vs, 1);
    vterm_screen_set_callbacks(s->vs, &backmux_screen_callbacks, s);
    vterm_screen_reset(s->vs, 1);
    s->live = true;
    backmux_screen_init_selection(s);
    /* Set the first 16 ANSI palette entries for screen rendering. Bright white
     * is distinct from normal white; other indexed and truecolor values
     * retain their existing values. */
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
    vterm_free(s->vt);
    free(s->out);
    free(s->clip);
    free(s->clip_ready);
    free(s->pushrow);
    free(s);
}

void backmux_screen_feed(struct backmux_screen *s, const char *bytes, size_t n) {
    if (s && n > 0) vterm_input_write(s->vt, bytes, n);
}

void backmux_screen_resize(struct backmux_screen *s, int rows, int cols) {
    if (s) vterm_set_size(s->vt, clamp_dim(rows, 1000), clamp_dim(cols, 1000));
}

bool backmux_screen_row_continues(const struct backmux_screen *s, int row) {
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


int backmux_screen_snapshot(const struct backmux_screen *s, struct backmux_snapshot *out) {
    memset(out, 0, sizeof(*out));
    int rows = 0, cols = 0;
    vterm_get_size(s->vt, &rows, &cols);
    out->rows = (uint16_t)rows;
    out->cols = (uint16_t)cols;
    out->cells = calloc((size_t)rows * (size_t)cols, sizeof(*out->cells));
    if (!out->cells) return -1;
    VTermPos cur;
    vterm_state_get_cursorpos(s->state, &cur);
    out->cursor_row = (uint16_t)(cur.row < 0 ? 0 : cur.row);
    out->cursor_col = (uint16_t)(cur.col < 0 ? 0 : (cur.col >= cols ? cols - 1 : cur.col));
    backmux_screen_modes(s, &out->modes);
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

/* ---- HSNAP2 wire format (little-endian) ----------------------------------
 *   "HSNAP2\0\0" | u16 rows cols cursor_row cursor_col | u8 mode_bits mouse
 *   | u64 output_seq | u32 idle_ms | u8 meta_bits | i32 exit_code
 *   | u16 mouse_row mouse_col | u16 title_len, title | cells:
 *   rows*cols x (u32 ch[3] | u8 width attrs flags | u8 fg[3] bg[3]
 *   | u8 fg_idx bg_idx)
 * HSNAP1, still read, has no index bytes and only the default-color flags:
 * a screen repainted from it has the screen's own RGB for palette colors,
 * not the colors of the terminal it is painted on. */

#define SNAP_MAGIC "HSNAP2\0\0"
#define SNAP_MAGIC_1 "HSNAP1\0\0"
#define SNAP_MAGIC_LEN 8
#define SNAP_CELL_BYTES_1 (4 * BACKMUX_CELL_CHARS + 3 + 6)
#define SNAP_CELL_BYTES (SNAP_CELL_BYTES_1 + 2)

struct wbuf {
    unsigned char *p;
    size_t len;
};

static void put8(struct wbuf *w, uint8_t v) { w->p[w->len++] = v; }
static void put16(struct wbuf *w, uint16_t v) { put8(w, (uint8_t)v); put8(w, (uint8_t)(v >> 8)); }
static void put32(struct wbuf *w, uint32_t v) { put16(w, (uint16_t)v); put16(w, (uint16_t)(v >> 16)); }
static void put64(struct wbuf *w, uint64_t v) { put32(w, (uint32_t)v); put32(w, (uint32_t)(v >> 32)); }

int backmux_snapshot_serialize(const struct backmux_snapshot *snap, unsigned char **out, size_t *out_len) {
    size_t ncells = (size_t)snap->rows * snap->cols;
    size_t title_len = strnlen(snap->title, sizeof(snap->title) - 1);
    size_t cap = SNAP_MAGIC_LEN + 8 + 2 + 8 + 4 + 1 + 4 + 4 + 2 + title_len + ncells * SNAP_CELL_BYTES;
    struct wbuf w = {malloc(cap), 0};
    if (!w.p) return -1;
    memcpy(w.p, SNAP_MAGIC, SNAP_MAGIC_LEN);
    w.len = SNAP_MAGIC_LEN;
    put16(&w, snap->rows);
    put16(&w, snap->cols);
    put16(&w, snap->cursor_row);
    put16(&w, snap->cursor_col);
    const struct backmux_screen_modes *m = &snap->modes;
    put8(&w, (uint8_t)(m->cursor_visible | m->alt_screen << 1 | m->app_cursor_keys << 2 |
                       m->app_keypad << 3 | m->bracketed_paste << 4 | m->focus_report << 5 |
                       m->mouse_sgr << 6));
    put8(&w, m->mouse);
    const struct backmux_screen_meta *mt = &snap->meta;
    put64(&w, mt->output_seq);
    put32(&w, mt->idle_ms);
    put8(&w, (uint8_t)(mt->running | mt->has_exit_code << 1 | mt->has_mouse << 2 | mt->size_by_agent << 3));
    put32(&w, (uint32_t)mt->exit_code);
    put16(&w, mt->mouse_row);
    put16(&w, mt->mouse_col);
    put16(&w, (uint16_t)title_len);
    memcpy(w.p + w.len, snap->title, title_len);
    w.len += title_len;
    for (size_t i = 0; i < ncells; i++) {
        const struct backmux_cell *c = &snap->cells[i];
        for (int k = 0; k < BACKMUX_CELL_CHARS; k++) put32(&w, c->ch[k]);
        put8(&w, c->width);
        put8(&w, c->attrs);
        put8(&w, c->flags);
        for (int k = 0; k < 3; k++) put8(&w, c->fg[k]);
        for (int k = 0; k < 3; k++) put8(&w, c->bg[k]);
        put8(&w, c->fg_idx);
        put8(&w, c->bg_idx);
    }
    *out = w.p;
    *out_len = w.len;
    return 0;
}

struct rbuf {
    const unsigned char *p;
    size_t len, pos;
    bool bad;
};

static uint8_t get8(struct rbuf *r) {
    if (r->pos + 1 > r->len) { r->bad = true; return 0; }
    return r->p[r->pos++];
}
static uint16_t get16(struct rbuf *r) { uint16_t lo = get8(r); return (uint16_t)(lo | (uint16_t)get8(r) << 8); }
static uint32_t get32(struct rbuf *r) { uint32_t lo = get16(r); return lo | (uint32_t)get16(r) << 16; }
static uint64_t get64(struct rbuf *r) { uint64_t lo = get32(r); return lo | (uint64_t)get32(r) << 32; }

int backmux_snapshot_parse(const unsigned char *buf, size_t len, struct backmux_snapshot *snap) {
    memset(snap, 0, sizeof(*snap));
    bool v1 = len >= SNAP_MAGIC_LEN && memcmp(buf, SNAP_MAGIC_1, SNAP_MAGIC_LEN) == 0;
    if (len < SNAP_MAGIC_LEN || (!v1 && memcmp(buf, SNAP_MAGIC, SNAP_MAGIC_LEN) != 0)) {
        errno = EINVAL;
        return -1;
    }
    struct rbuf r = {buf, len, SNAP_MAGIC_LEN, false};
    snap->rows = get16(&r);
    snap->cols = get16(&r);
    snap->cursor_row = get16(&r);
    snap->cursor_col = get16(&r);
    uint8_t mb = get8(&r);
    snap->modes.cursor_visible = mb & 1;
    snap->modes.alt_screen = mb >> 1 & 1;
    snap->modes.app_cursor_keys = mb >> 2 & 1;
    snap->modes.app_keypad = mb >> 3 & 1;
    snap->modes.bracketed_paste = mb >> 4 & 1;
    snap->modes.focus_report = mb >> 5 & 1;
    snap->modes.mouse_sgr = mb >> 6 & 1;
    snap->modes.mouse = get8(&r);
    snap->meta.output_seq = get64(&r);
    snap->meta.idle_ms = get32(&r);
    uint8_t xb = get8(&r);
    snap->meta.running = xb & 1;
    snap->meta.has_exit_code = xb >> 1 & 1;
    snap->meta.has_mouse = xb >> 2 & 1;
    snap->meta.size_by_agent = xb >> 3 & 1;
    snap->meta.exit_code = (int32_t)get32(&r);
    snap->meta.mouse_row = get16(&r);
    snap->meta.mouse_col = get16(&r);
    uint16_t tl = get16(&r);
    if (r.bad || r.pos + tl > len || tl >= sizeof(snap->title) || snap->rows == 0 || snap->cols == 0 ||
        snap->rows > 1000 || snap->cols > 1000) {
        errno = EINVAL;
        return -1;
    }
    memcpy(snap->title, buf + r.pos, tl);
    snap->title[tl] = '\0';
    r.pos += tl;
    size_t ncells = (size_t)snap->rows * snap->cols;
    if (len - r.pos != ncells * (v1 ? SNAP_CELL_BYTES_1 : SNAP_CELL_BYTES)) {
        errno = EINVAL;
        return -1;
    }
    snap->cells = calloc(ncells, sizeof(*snap->cells));
    if (!snap->cells) return -1;
    for (size_t i = 0; i < ncells; i++) {
        struct backmux_cell *c = &snap->cells[i];
        for (int k = 0; k < BACKMUX_CELL_CHARS; k++) c->ch[k] = get32(&r);
        c->width = get8(&r);
        c->attrs = get8(&r);
        c->flags = get8(&r);
        for (int k = 0; k < 3; k++) c->fg[k] = get8(&r);
        for (int k = 0; k < 3; k++) c->bg[k] = get8(&r);
        if (v1) c->flags &= BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT;
        else c->fg_idx = get8(&r), c->bg_idx = get8(&r);
    }
    if (snap->cursor_row >= snap->rows) snap->cursor_row = (uint16_t)(snap->rows - 1);
    if (snap->cursor_col >= snap->cols) snap->cursor_col = (uint16_t)(snap->cols - 1);
    return 0;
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

void backmux_snapshot_row_text(const struct backmux_snapshot *snap, int row, char *out, size_t n) {
    size_t len = 0, keep = 0;
    if (n == 0) return;
    for (int c = 0; c < snap->cols && row >= 0 && row < snap->rows; c++) {
        const struct backmux_cell *cell = &snap->cells[(size_t)row * snap->cols + c];
        if (cell->width == 0) continue;
        if (cell->ch[0] == 0) {
            if (len + 1 >= n) break;
            out[len++] = ' ';
            continue;
        }
        for (int k = 0; k < BACKMUX_CELL_CHARS && cell->ch[k]; k++) {
            size_t w = backmux_utf8_encode(cell->ch[k], out + len, n - 1 - len);
            if (w == 0) goto done;
            len += w;
        }
        if (cell->ch[0] != ' ') keep = len; /* explicit trailing spaces trim too */
    }
done:
    out[keep] = '\0';
}

int backmux_snapshot_write_text(const struct backmux_snapshot *snap, FILE *f, bool ruler) {
    size_t cap = (size_t)snap->cols * 4 * BACKMUX_CELL_CHARS + 1;
    char *line = malloc(cap);
    if (!line) return -1;
    int digits = snap->rows > 100 ? 3 : 2;
    if (ruler) {
        fprintf(f, "%*s ", digits, "");
        for (int c = 0; c < snap->cols; c++) fputc(c % 10 == 0 ? '0' + (c / 10) % 10 : ' ', f);
        fprintf(f, "\n%*s ", digits, "");
        for (int c = 0; c < snap->cols; c++) fputc('0' + c % 10, f);
        fputc('\n', f);
    }
    for (int r = 0; r < snap->rows; r++) {
        backmux_snapshot_row_text(snap, r, line, cap);
        if (ruler) fprintf(f, "%*d|", digits, r);
        fputs(line, f);
        fputc('\n', f);
    }
    free(line);
    return ferror(f) ? -1 : 0;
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

/* One row as it looked: its text with its colors and styles (palette
 * colors as palette indexes), trailing blanks dropped, then a reset - no
 * cursor movement, so it can be printed into a terminal's scrollback. */
int backmux_snapshot_row_ansi(const struct backmux_snapshot *snap, int row, char **buf, size_t *len, size_t *cap) {
    if (row < 0 || row >= snap->rows) return 0;
    const struct backmux_cell *cells = snap->cells + (size_t)row * snap->cols;
    int end = snap->cols;
    while (end > 0) {
        const struct backmux_cell *c = &cells[end - 1];
        bool blank = (c->ch[0] == 0 || c->ch[0] == ' ') && c->width != 0 && (c->flags & BACKMUX_CELL_BG_DEFAULT) &&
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
        if (c->ch[0] == 0) {
            if (buf_append(buf, len, cap, " ", 1) != 0) return -1;
            continue;
        }
        for (int k = 0; k < BACKMUX_CELL_CHARS && c->ch[k]; k++) {
            char u[4];
            size_t w = backmux_utf8_encode(c->ch[k], u, sizeof(u));
            if (buf_append(buf, len, cap, u, w) != 0) return -1;
        }
    }
    return buf_append(buf, len, cap, "\033[0m", 4);
}

static int row_last_used(const struct backmux_snapshot *snap, int r) {
    int last = snap->cols - 1;
    while (last >= 0) {
        const struct backmux_cell *c = &snap->cells[(size_t)r * snap->cols + last];
        if (c->ch[0] != 0 || c->width == 0 || c->attrs || (c->flags & BACKMUX_CELL_BG_DEFAULT) == 0) break;
        last--;
    }
    return last;
}

static bool row_can_soft_wrap(const struct backmux_snapshot *snap, int r) {
    if (r + 1 >= snap->rows || !(snap->cells[(size_t)(r + 1) * snap->cols].flags & BACKMUX_CELL_WRAPPED)) return false;
    if (row_last_used(snap, r + 1) < 0) return false;
    for (int c = 0; c < snap->cols; c++) {
        const struct backmux_cell *cell = &snap->cells[(size_t)r * snap->cols + c];
        if (cell->width != 1 || cell->ch[0] >= 0x80 || cell->ch[1] != 0) return false;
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
            if (c->ch[0] == 0) {
                if (buf_append(buf, len, cap, " ", 1) != 0) return -1;
                continue;
            }
            for (int k = 0; k < BACKMUX_CELL_CHARS && c->ch[k]; k++) {
                char u[4];
                size_t w = backmux_utf8_encode(c->ch[k], u, sizeof(u));
                if (buf_append(buf, len, cap, u, w) != 0) return -1;
            }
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
