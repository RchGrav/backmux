#include "screen_impl.h"
/* Read-only access to libvterm's input modes (fallback for backmux-shim and
 * standalone screen-test where libbackmux_blood.a is not linked). */
#include "../../third_party/libvterm/src/vterm_internal.h"

static const struct backmux_vt_ops *g_vt_ops;

void backmux_screen_install_vt_ops(const struct backmux_vt_ops *ops) {
    g_vt_ops = ops;
}

const struct backmux_vt_ops *backmux_vt_ops_get(void) {
    return g_vt_ops;
}

/* ---- the live terminal --------------------------------------------------- */

static const char sync_unknown[] = "\033[?2026;0$y", sync_off[] = "\033[?2026;2$y",
                  sync_on[] = "\033[?2026;1$y";

static void screen_output_cb(const char *s, size_t len, void *user) {
    struct backmux_screen *scr = user;
    if (len == sizeof(sync_unknown) - 1 && !memcmp(s, sync_unknown, len))
        s = scr->sync_explicit ? sync_on : sync_off;
    if (scr->out_len + len > scr->out_cap) {
        size_t cap = scr->out_cap ? scr->out_cap : 1024;
        while (cap < scr->out_len + len) cap *= 2;
        char *p = realloc(scr->out, cap);
        if (!p) return;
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
    if (scr->live) scr->publish_pending = true;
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
    int r = clamp_dim(rows, SCREEN_LIMIT), c = clamp_dim(cols, SCREEN_LIMIT);
    if (g_vt_ops) {
        if (!g_vt_ops->init(s, r, c)) {
            free(s);
            return NULL;
        }
        s->live = true;
        return s;
    }
    s->vt = vterm_new(r, c);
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
    backmux_screen_init_sync(s);
    static const uint8_t palette[16][3] = {
        {0x00, 0x00, 0x00}, {0xcd, 0x31, 0x31}, {0x0d, 0xbc, 0x79}, {0xe5, 0xe5, 0x10},
        {0x24, 0x72, 0xc8}, {0xbc, 0x3f, 0xbc}, {0x11, 0xa8, 0xcd}, {0xe5, 0xe5, 0xe5},
        {0x66, 0x66, 0x66}, {0xf1, 0x4c, 0x4c}, {0x23, 0xd1, 0x8b}, {0xf5, 0xf5, 0x43},
        {0x3b, 0x8e, 0xea}, {0xd6, 0x70, 0xd6}, {0x29, 0xb8, 0xdb}, {0xff, 0xff, 0xff},
    };
    for (int i = 0; i < 16; i++) {
        VTermColor col;
        vterm_color_rgb(&col, palette[i][0], palette[i][1], palette[i][2]);
        vterm_state_set_palette_color(s->state, i, &col);
    }
    return s;
}

void backmux_screen_free(struct backmux_screen *s) {
    if (!s) return;
    if (s->blood_vt && g_vt_ops) {
        g_vt_ops->free_screen(s);
    } else if (s->vt) {
        vterm_free(s->vt);
    }
    backmux_snapshot_free(&s->sync_snap);
    free(s->out);
    free(s->clip);
    free(s->clip_ready);
    free(s->link_scratch);
    backmux_snapshot_free(&s->display);
    free(s->pending);
    free(s->delta);
    free(s->pushrow);
    backmux_screen_free_links(s);
    free(s);
}

void backmux_screen_resize(struct backmux_screen *s, int rows, int cols) {
    if (!s) return;
    int r = clamp_dim(rows, SCREEN_LIMIT), c = clamp_dim(cols, SCREEN_LIMIT);
    if (s->blood_vt && g_vt_ops) {
        g_vt_ops->resize(s, r, c);
        return;
    }
    backmux_screen_resize_sync(s, r, c);
    s->repaint = true;
    s->pub_gen++;
    vterm_set_size(s->vt, r, c);
}

bool backmux_screen_live_continues(const struct backmux_screen *s, int row) {
    if (s && s->blood_vt && g_vt_ops) return g_vt_ops->row_continues(s, row);
    if (!s || !s->state || row < 0 || row >= SCREEN_LIMIT || row >= s->state->rows) return false;
    const VTermLineInfo *info = vterm_state_get_lineinfo(s->state, row);
    return info && info->continuation;
}

bool backmux_screen_row_continues(const struct backmux_screen *s, int row) {
    if (s && s->blood_vt && g_vt_ops) return g_vt_ops->row_continues(s, row);
    if (!s || !s->sync_active) return backmux_screen_live_continues(s, row);
    if (row < 0 || row >= s->sync_snap.rows) return false;
    if (!row) return s->sync_top_continues;
    return (s->sync_snap.cells[(size_t)row * s->sync_snap.cols].flags & BACKMUX_CELL_WRAPPED) != 0;
}

void backmux_screen_size(const struct backmux_screen *s, int *rows, int *cols) {
    if (s && s->blood_vt && g_vt_ops) {
        g_vt_ops->size(s, rows, cols);
        return;
    }
    vterm_get_size(s->vt, rows, cols);
}

static void live_modes(const struct backmux_screen *s, struct backmux_screen_modes *m) {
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

void backmux_screen_modes(const struct backmux_screen *s, struct backmux_screen_modes *m) {
    if (s && s->blood_vt && g_vt_ops) {
        g_vt_ops->modes(s, m);
        return;
    }
    if (s->sync_active) *m = s->sync_snap.modes;
    else live_modes(s, m);
}

size_t backmux_screen_take_output(struct backmux_screen *s, char *buf, size_t cap) {
    if (s && s->blood_vt && g_vt_ops) return g_vt_ops->take_output(s, buf, cap);
    size_t n = s->out_len < cap ? s->out_len : cap;
    if (n == 0) return 0;
    memcpy(buf, s->out, n);
    memmove(s->out, s->out + n, s->out_len - n);
    s->out_len -= n;
    return n;
}

void backmux_screen_discard_output(struct backmux_screen *s) {
    if (s && s->blood_vt && g_vt_ops) {
        g_vt_ops->discard_output(s);
        return;
    }
    s->out_len = 0;
}

const char *backmux_screen_title(const struct backmux_screen *s) {
    if (s && s->blood_vt && g_vt_ops) return g_vt_ops->title(s);
    return s->sync_active ? s->sync_snap.title : s->title;
}

int backmux_screen_cursor_style(const struct backmux_screen *s) {
    if (s && s->blood_vt && g_vt_ops) return g_vt_ops->cursor_style(s);
    if (s->sync_active) return s->sync_cursor_style;
    if (s->cursor_shape < VTERM_PROP_CURSORSHAPE_BLOCK || s->cursor_shape > VTERM_PROP_CURSORSHAPE_BAR_LEFT) return 0;
    return (s->cursor_shape - 1) * 2 + (s->cursor_blink ? 1 : 2);
}

unsigned backmux_screen_take_bells(struct backmux_screen *s) {
    if (s && s->blood_vt && g_vt_ops) return g_vt_ops->take_bells(s);
    unsigned n = s->bells;
    s->bells = 0;
    return n;
}

int backmux_char_width(uint32_t cp) {
    if (g_vt_ops && g_vt_ops->char_width) return g_vt_ops->char_width(cp);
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
    if (s->blood_vt && g_vt_ops) return g_vt_ops->send_key(s, name);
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
    if (s && s->blood_vt && g_vt_ops) {
        g_vt_ops->send_paste(s, text, n);
        return;
    }
    vterm_keyboard_start_paste(s->vt);
    screen_output_cb(text, n, s);
    vterm_keyboard_end_paste(s->vt);
}

int backmux_screen_send_mouse(struct backmux_screen *s, const char *action, int button, int row, int col) {
    if (s && s->blood_vt && g_vt_ops) return g_vt_ops->send_mouse(s, action, button, row, col);
    if (!s->state->mouse_flags) return 1;
    int rows = 0, cols = 0;
    vterm_get_size(s->vt, &rows, &cols);
    if (row < 0) row = 0;
    if (col < 0) col = 0;
    if (row >= rows) row = rows - 1;
    if (col >= cols) col = cols - 1;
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
    } else {
        return -1;
    }
    return clamped ? 2 : 0;
}

void backmux_screen_mouse_event(struct backmux_screen *s, enum backmux_mouse_event ev, int button, int row, int col, int mods) {
    if (s && s->blood_vt && g_vt_ops) {
        g_vt_ops->mouse_event(s, ev, button, row, col, mods);
        return;
    }
    int rows = 0, cols = 0;
    vterm_get_size(s->vt, &rows, &cols);
    if (row < 0) row = 0;
    if (col < 0) col = 0;
    if (row >= rows) row = rows - 1;
    if (col >= cols) col = cols - 1;
    if (button < 1 || button > 3) button = 1;
    VTermModifier mod = (VTermModifier)(mods & (VTERM_MOD_SHIFT | VTERM_MOD_ALT | VTERM_MOD_CTRL));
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

int backmux_live_header(const struct backmux_screen *s, struct backmux_snapshot *out) {
    int rows = 0, cols = 0;
    if (!s || !s->vt || !s->state || !s->vs) return -1;
    vterm_get_size(s->vt, &rows, &cols);
    if (rows < 1 || rows > SCREEN_LIMIT || cols < 1 || cols > SCREEN_LIMIT ||
        rows != s->state->rows || cols != s->state->cols || s->state->vt != s->vt) return -1;
    out->rows = (uint16_t)rows;
    out->cols = (uint16_t)cols;
    VTermPos cur;
    vterm_state_get_cursorpos(s->state, &cur);
    out->cursor_row = (uint16_t)(cur.row < 0 ? 0 : cur.row);
    out->cursor_col = (uint16_t)(cur.col < 0 ? 0 : (cur.col >= cols ? cols - 1 : cur.col));
    live_modes(s, &out->modes);
    return 0;
}

bool backmux_screen_display_cursor(const struct backmux_screen *s, int *row, int *col, bool *visible) {
    if (s && s->blood_vt && g_vt_ops) return g_vt_ops->display_cursor(s, row, col, visible);
    struct backmux_snapshot live;
    const struct backmux_snapshot *view = &live;
    if (s && s->sync_active)
        view = &s->sync_snap;
    else if (backmux_live_header(s, &live) != 0)
        return false;
    *row = view->cursor_row;
    *col = view->cursor_col;
    *visible = view->modes.cursor_visible;
    return true;
}

void backmux_snapshot_free(struct backmux_snapshot *snap) {
    if (!snap) return;
    free(snap->cells);
    snap->cells = NULL;
}
