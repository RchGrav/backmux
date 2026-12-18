/* Adapt libvterm's vertical movement, eviction, and clipboard callbacks. */
#include "screen_impl.h"
#include "../../third_party/libvterm/src/vterm_internal.h"

#define SCREEN_CLIP_LIMIT (1024u * 1024u)

static int selection_set_cb(VTermSelectionMask mask, VTermStringFragment frag, void *user) {
    struct backmux_screen *s = user;
    if (!s->live || !(mask & (VTERM_SELECTION_CLIPBOARD | VTERM_SELECTION_SELECT | VTERM_SELECTION_PRIMARY))) return 1;
    if (frag.initial) {
        s->clip_len = 0;
        s->clip_bad = false;
    } else if (!frag.str && !frag.final) {
        s->clip_len = 0;
        s->clip_bad = true;
        return 1;
    }
    if (!s->clip_bad && frag.str && frag.len > 0) {
        if (frag.len > SCREEN_CLIP_LIMIT - s->clip_len) {
            s->clip_len = 0;
            s->clip_bad = true;
            return 1;
        }
        if (s->clip_len + frag.len > s->clip_cap) {
            size_t cap = s->clip_cap ? s->clip_cap : 1024;
            while (cap < s->clip_len + frag.len) cap *= 2;
            char *p = realloc(s->clip, cap);
            if (!p) {
                s->clip_bad = true;
                return 1;
            }
            s->clip = p;
            s->clip_cap = cap;
        }
        memcpy(s->clip + s->clip_len, frag.str, frag.len);
        s->clip_len += frag.len;
    }
    if (frag.final && !s->clip_bad && s->clip_len > 0) {
        char *copy = malloc(s->clip_len);
        if (copy) {
            memcpy(copy, s->clip, s->clip_len);
            free(s->clip_ready);
            s->clip_ready = copy;
            s->clip_ready_len = s->clip_len;
        }
        s->clip_len = 0;
    }
    return 1;
}

static const VTermSelectionCallbacks selection_callbacks = {
    .set = selection_set_cb,
};

void backmux_screen_init_selection(struct backmux_screen *s) {
    vterm_state_set_selection_callbacks(s->state, &selection_callbacks, s, s->sel_scratch, sizeof(s->sel_scratch));
}

bool backmux_screen_take_clipboard(struct backmux_screen *s, char **out, size_t *len) {
    if (!s || !s->clip_ready) return false;
    *out = s->clip_ready;
    *len = s->clip_ready_len;
    s->clip_ready = NULL;
    s->clip_ready_len = 0;
    return true;
}

static void color_rgb(const VTermScreen *vs, VTermColor c, uint8_t out[3]) {
    vterm_screen_convert_color_to_rgb(vs, &c);
    out[0] = c.rgb.red;
    out[1] = c.rgb.green;
    out[2] = c.rgb.blue;
}

void backmux_screen_cell_of(const struct backmux_screen *s, const VTermScreenCell *vc, struct backmux_cell *hc) {
    memset(hc, 0, sizeof(*hc));
    if (vc->chars[0] == (uint32_t)-1) {
        hc->width = 0;
    } else {
        hc->width = (uint8_t)vc->width;
        hc->ch = vc->chars[0];
        size_t n = 0;
        while (hc->ch && n + 1 < VTERM_MAX_CHARS_PER_CELL && vc->chars[n + 1]) n++;
        hc->marks = backmux_marks_of(vc->chars + 1, n);
    }
    if (vc->attrs.bold) hc->attrs |= BACKMUX_ATTR_BOLD;
    if (vc->attrs.italic) hc->attrs |= BACKMUX_ATTR_ITALIC;
    if (vc->attrs.underline) hc->attrs |= BACKMUX_ATTR_UNDERLINE;
    if (vc->attrs.reverse) hc->attrs |= BACKMUX_ATTR_REVERSE;
    if (vc->attrs.strike) hc->attrs |= BACKMUX_ATTR_STRIKE;
    if (vc->attrs.blink) hc->attrs |= BACKMUX_ATTR_BLINK;
    if (vc->attrs.conceal) hc->attrs |= BACKMUX_ATTR_CONCEAL;
    if (vc->attrs.dim) hc->attrs |= BACKMUX_ATTR_DIM;
    hc->link = (uint16_t)vc->attrs.link;
    if (VTERM_COLOR_IS_DEFAULT_FG(&vc->fg)) hc->flags |= BACKMUX_CELL_FG_DEFAULT;
    else if (VTERM_COLOR_IS_INDEXED(&vc->fg)) {
        hc->flags |= BACKMUX_CELL_FG_INDEXED;
        hc->fg_idx = vc->fg.indexed.idx;
    }
    if (VTERM_COLOR_IS_DEFAULT_BG(&vc->bg)) hc->flags |= BACKMUX_CELL_BG_DEFAULT;
    else if (VTERM_COLOR_IS_INDEXED(&vc->bg)) {
        hc->flags |= BACKMUX_CELL_BG_INDEXED;
        hc->bg_idx = vc->bg.indexed.idx;
    }
    color_rgb(s->vs, vc->fg, hc->fg);
    color_rgb(s->vs, vc->bg, hc->bg);
}

static int cursor_cb(VTermPos pos, VTermPos old, int visible, void *user) {
    (void)old;
    struct backmux_screen *s = user;
    s->hooks->cursor(s->hooks_ctx, pos.row, pos.col, visible != 0);
    return 1;
}

/* Convert the evicted primary-screen row before libvterm moves the rows. */
static int pushline_cb(int cols, const VTermScreenCell *cells, void *user) {
    struct backmux_screen *s = user;
    if (!s->hooks || !s->hooks->pushline || cols <= 0) return 0;
    if (cols > s->pushcap) {
        struct backmux_cell *p = realloc(s->pushrow, (size_t)cols * sizeof(*p));
        if (!p) return 0;
        s->pushrow = p;
        s->pushcap = cols;
    }
    for (int c = 0; c < cols; c++) backmux_screen_cell_of(s, &cells[c], &s->pushrow[c]);
    s->hooks->pushline(s->hooks_ctx, cols, s->pushrow);
    return 1;
}

/* A recorder that accepts the move suppresses duplicate cell damage.
 * A partial-width scroll also needs the destination cells in the stream. */
static int moverect_cb(VTermRect dest, VTermRect src, void *user) {
    struct backmux_screen *s = user;
    struct backmux_screen_move move = {.dest_top = dest.start_row, .src_top = src.start_row,
                                       .count = dest.end_row - dest.start_row};
    vterm_get_size(s->vt, &move.rows, &move.cols);
    if (!s->hooks || !s->hooks->moverows || dest.start_col != src.start_col ||
        dest.end_col != src.end_col || dest.start_row == src.start_row) return 0;
    move.wraps = s->state->displaced_first;
    move.more_wraps = s->state->displaced_more;
    move.left = dest.start_col;
    move.right = dest.end_col - 1;
    struct backmux_screen_modes modes;
    backmux_screen_modes(s, &modes);
    move.alternate = modes.alt_screen;
    return s->hooks->moverows(s->hooks_ctx, &move) ? 1 : 0;
}

/* Cells changed. libvterm calls this for each write as it happens, and for
 * the whole of a region that moved or was erased. */
static int damage_cb(VTermRect rect, void *user) {
    struct backmux_screen *s = user;
    int count = rect.end_col - rect.start_col;
    if (!s->hooks || !s->hooks->cells || count <= 0) return 0;
    if (count > s->pushcap) {
        struct backmux_cell *p = realloc(s->pushrow, (size_t)count * sizeof(*p));
        if (!p) return 0;
        s->pushrow = p;
        s->pushcap = count;
    }
    struct backmux_screen_modes modes;
    backmux_screen_modes(s, &modes);
    struct backmux_screen_change change = {.alternate = modes.alt_screen, .col = rect.start_col, .count = count, .cells = s->pushrow};
    vterm_get_size(s->vt, &change.rows, &change.cols);
    for (int row = rect.start_row; row < rect.end_row; row++) {
        for (int c = 0; c < count; c++) {
            VTermScreenCell vc;
            if (vterm_screen_get_cell(s->vs, (VTermPos){.row = row, .col = rect.start_col + c}, &vc))
                backmux_screen_cell_of(s, &vc, &s->pushrow[c]);
            else memset(&s->pushrow[c], 0, sizeof(s->pushrow[c]));
        }
        change.row = row;
        s->hooks->cells(s->hooks_ctx, &change);
    }
    return 1;
}

void backmux_screen_cursor(const struct backmux_screen *s, int *row, int *col) {
    VTermPos at;
    vterm_state_get_cursorpos(s->state, &at);
    *row = at.row;
    *col = at.col;
}

/* The callbacks go to libvterm only while someone follows the rows. Why:
 * with a push-line callback set, libvterm copies every cell of each row
 * that scrolls off before calling it, and a screen nobody records (the
 * terminal's copy of each pane) would pay that for nothing. */
void backmux_screen_set_hooks(struct backmux_screen *s, const struct backmux_screen_hooks *hooks, void *ctx) {
    s->hooks_callbacks = backmux_screen_callbacks;
    s->hooks_callbacks.movecursor = hooks && hooks->cursor ? cursor_cb : NULL;
    s->hooks_callbacks.sb_pushline = hooks && hooks->pushline ? pushline_cb : NULL;
    s->hooks_callbacks.moverect = hooks && hooks->moverows ? moverect_cb : NULL;
    s->hooks_callbacks.damage = hooks && hooks->cells ? damage_cb : NULL;
    s->hooks = hooks;
    s->hooks_ctx = ctx;
    vterm_screen_set_callbacks(s->vs, hooks ? &s->hooks_callbacks : &backmux_screen_callbacks, s);
}

/* Resolve one 256-color palette index to Backmux's default 24-bit RGB. */
void backmux_palette_rgb(uint8_t idx, uint8_t rgb[3]) {
    static const uint8_t ansi[16][3] = {
        {0x00, 0x00, 0x00}, {0xcd, 0x31, 0x31}, {0x0d, 0xbc, 0x79}, {0xe5, 0xe5, 0x10},
        {0x24, 0x72, 0xc8}, {0xbc, 0x3f, 0xbc}, {0x11, 0xa8, 0xcd}, {0xe5, 0xe5, 0xe5},
        {0x66, 0x66, 0x66}, {0xf1, 0x4c, 0x4c}, {0x23, 0xd1, 0x8b}, {0xf5, 0xf5, 0x43},
        {0x3b, 0x8e, 0xea}, {0xd6, 0x70, 0xd6}, {0x29, 0xb8, 0xdb}, {0xff, 0xff, 0xff},
    };
    static const uint8_t ramp6[6] = {0x00, 0x33, 0x66, 0x99, 0xcc, 0xff};
    static const uint8_t ramp24[24] = {
        0x00, 0x0b, 0x16, 0x21, 0x2c, 0x37, 0x42, 0x4d, 0x58, 0x63, 0x6e, 0x79,
        0x85, 0x90, 0x9b, 0xa6, 0xb1, 0xbc, 0xc7, 0xd2, 0xdd, 0xe8, 0xf3, 0xff,
    };
    if (idx < 16) {
        memcpy(rgb, ansi[idx], 3);
    } else if (idx < 232) {
        unsigned v = (unsigned)(idx - 16);
        rgb[0] = ramp6[v / 36];
        rgb[1] = ramp6[(v / 6) % 6];
        rgb[2] = ramp6[v % 6];
    } else {
        uint8_t g = ramp24[idx - 232];
        rgb[0] = rgb[1] = rgb[2] = g;
    }
}

/* The colours the terminal draws with: what a recording names as its theme. */
void backmux_screen_palette(const struct backmux_screen *s, uint8_t fg[3], uint8_t bg[3], uint8_t palette[256][3]) {
    VTermColor f, b;
    vterm_state_get_default_colors(s->state, &f, &b);
    color_rgb(s->vs, f, fg);
    color_rgb(s->vs, b, bg);
    for (int i = 0; i < 256; i++) {
        VTermColor c;
        vterm_state_get_palette_color(s->state, i, &c);
        color_rgb(s->vs, c, palette[i]);
    }
}
