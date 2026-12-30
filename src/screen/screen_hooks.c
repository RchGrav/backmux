/* Adapt libvterm's vertical movement, eviction, and clipboard callbacks. */
#include "screen_impl.h"
#include <stdatomic.h>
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

/* Only ED3 clears primary history. A damage rectangle says nothing about
 * why the cells changed (erase, resize, reverse video, buffer switch). */
static int clear_history_cb(void *user) {
    struct backmux_screen *s = user;
    if (!s->state->mode.alt_screen && !s->vt->parser.v.csi.leaderlen) s->hooks->clear_history(s->hooks_ctx);
    return 1;
}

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
    if (s->row_continues) s->pushrow[0].flags |= BACKMUX_CELL_WRAPPED;
    int i = s->pushed_rows++;
    uint64_t bits = i < 64 ? s->state->displaced_first :
        s->state->displaced_more ? s->state->displaced_more[i / 64 - 1] : 0;
    s->row_continues = (bits >> (i % 64)) & 1;
    s->hooks->pushline(s->hooks_ctx, cols, s->pushrow);
    return 1;
}

/* Display cache has its own damage journal. Never consume recorder events.
 * Include neighbors for wide glyph repair at either edge of a write. */
static void display_damage(struct backmux_screen *s, VTermRect rect) {
    if (!s->pending || s->repaint) return;
    int cols = s->display.cols;
    if (rect.start_col < 0 || rect.start_row < 0 || rect.end_col > cols || rect.end_row > s->display.rows) {
        s->repaint = true;
        return;
    }
    int first = rect.start_col > 0 ? rect.start_col - 1 : 0;
    int end = rect.end_col < cols ? rect.end_col + 1 : cols;
    for (int y = rect.start_row; y < rect.end_row; y++) {
        struct backmux_row_damage *d = &s->pending[y];
        if (!d->end || first < d->first) d->first = first;
        if (end > d->end) d->end = end;
    }
}

/* A recorder that accepts the move suppresses duplicate cell damage.
 * A partial-width scroll also needs the destination cells in the stream. */
static int moverect_cb(VTermRect dest, VTermRect src, void *user) {
    struct backmux_screen *s = user;
    s->pushed_rows = 0;
    /* A broker screen without a history hook also needs to distinguish
     * a viewport-only prelude from a refill that displaced primary rows. */
    if (s->sync_ed3 && !s->state->mode.alt_screen && !dest.start_row && !dest.start_col &&
        dest.end_col == s->state->cols && src.start_row > 0) s->sync_displaced = true;
    /* Only compose shifts of the same band in the same direction. A single
     * translation lets publication read each origin before overwriting it. */
    int delta = src.start_row - dest.start_row;
    int top = delta > 0 ? dest.start_row : src.start_row;
    int end = delta > 0 ? src.end_row : dest.end_row;
    if (s->pending && !s->repaint && delta &&
        (!s->hooks || (!s->hooks->cells && !s->hooks->moverows)) &&
        !dest.start_col && !src.start_col && dest.end_col == s->display.cols &&
        src.end_col == s->display.cols && dest.start_row >= 0 && src.start_row >= 0 &&
        dest.end_row <= s->display.rows && src.end_row <= s->display.rows &&
        dest.end_row > dest.start_row && src.end_row - dest.end_row == delta &&
        (!s->move_delta || (s->move_top == top && s->move_end == end &&
                            (s->move_delta > 0) == (delta > 0)))) {
        s->move_top = top;
        s->move_end = end;
        if (abs(s->move_delta) < end - top) s->move_delta += delta;
        size_t n = (size_t)(dest.end_row - dest.start_row);
        memmove(s->pending + dest.start_row, s->pending + src.start_row, n * sizeof(*s->pending));
        /* Opened rows have no cached origin. Reread them even if another
         * scroll in this batch moves them into the middle of the band. */
        int first = delta > 0 ? dest.end_row : top;
        for (int r = first; r < first + abs(delta); r++)
            s->pending[r] = (struct backmux_row_damage){0, s->display.cols};
        return 1;
    }
    if (s->move_delta) s->repaint = true;
    display_damage(s, dest);
    struct backmux_screen_move move = {.dest_top = dest.start_row, .src_top = src.start_row,
                                       .count = dest.end_row - dest.start_row};
    vterm_get_size(s->vt, &move.rows, &move.cols);
    if (!s->hooks || !s->hooks->moverows || dest.start_col != src.start_col ||
        dest.end_col != src.end_col || dest.start_row == src.start_row) return 0;
    move.wraps = s->state->displaced_first;
    move.more_wraps = s->state->displaced_more;
    move.left = dest.start_col;
    move.right = dest.end_col - 1;
    move.alternate = s->state->mode.alt_screen;
    return s->hooks->moverows(s->hooks_ctx, &move) ? 1 : 0;
}

/* Cells changed. libvterm calls this for each write as it happens, and for
 * the whole of a region that moved or was erased. */
static int damage_cb(VTermRect rect, void *user) {
    display_damage(user, rect);
    struct backmux_screen *s = user;
    s->paint_seen = true;
    int count = rect.end_col - rect.start_col;
    if (!s->hooks || !s->hooks->cells || count <= 0) return 0;
    if (count > s->pushcap) {
        struct backmux_cell *p = realloc(s->pushrow, (size_t)count * sizeof(*p));
        if (!p) return 0;
        s->pushrow = p;
        s->pushcap = count;
    }
    struct backmux_screen_change change = {.alternate = s->state->mode.alt_screen, .col = rect.start_col, .count = count, .cells = s->pushrow};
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
    s->hooks_callbacks.sb_clear = hooks && hooks->clear_history ? clear_history_cb : NULL;
    s->hooks_callbacks.sb_pushline = hooks && hooks->pushline ? pushline_cb : NULL;
    bool observe = s->surface_id || s->sync_active;
    s->hooks_callbacks.moverect = (observe || (hooks && (hooks->moverows || hooks->pushline))) ? moverect_cb : NULL;
    s->hooks_callbacks.damage = (observe || (hooks && hooks->cells)) ? damage_cb : NULL;
    if (hooks && hooks->pushline) {
        s->pushed_rows = 0;
        s->row_continues = backmux_screen_live_continues(s, 0);
    }
    s->hooks = hooks;
    s->hooks_ctx = ctx;
    vterm_screen_set_callbacks(s->vs, (hooks || observe) ? &s->hooks_callbacks : &backmux_screen_callbacks, s);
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

uint64_t backmux_screen_pub_gen(const struct backmux_screen *s) {
    return s ? s->pub_gen : 0;
}

int backmux_screen_snapshot(const struct backmux_screen *s, struct backmux_snapshot *out) {
    if (s && s->sync_active) {
        *out = s->sync_snap;
        size_t bytes = (size_t)out->rows * (size_t)out->cols * sizeof(*out->cells);
        out->cells = malloc(bytes);
        if (!out->cells) return -1;
        memcpy(out->cells, s->sync_snap.cells, bytes);
        return 0;
    }
    return backmux_screen_capture_live(s, out);
}

void backmux_screen_clear_sync(struct backmux_screen *s) {
    if (!s || !s->sync_active) return;
    backmux_snapshot_free(&s->sync_snap);
    s->sync_active = s->sync_explicit = false;
    s->sync_ed3 = s->sync_displaced = s->sync_prelude = false;
    s->publish_pending = false;
    s->pub_gen++;
    backmux_screen_set_hooks(s, s->hooks, s->hooks_ctx);
    if (s->hooks && s->hooks->publish) s->hooks->publish(s->hooks_ctx);
}

void backmux_screen_resize_sync(struct backmux_screen *s, int rows, int cols) {
    if (!s || !s->sync_active) return;
    if (s->sync_snap.rows == rows && s->sync_snap.cols == cols) return;
    size_t count = (size_t)rows * (size_t)cols;
    struct backmux_cell *cells = calloc(count, sizeof(*cells));
    /* A failed resize can keep the previous geometry until publication.
     * Never drop a latch here, outside the pane's feed or deadline hook. */
    if (!cells) return;
    const struct backmux_cell blank = {
        .width = 1,
        .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT,
    };
    for (size_t i = 0; i < count; i++) cells[i] = blank;
    int copy_r = s->sync_snap.rows < rows ? s->sync_snap.rows : rows;
    int copy_c = s->sync_snap.cols < cols ? s->sync_snap.cols : cols;
    for (int r = 0; r < copy_r; r++) {
        memcpy(cells + (size_t)r * (size_t)cols,
               s->sync_snap.cells + (size_t)r * (size_t)s->sync_snap.cols,
               (size_t)copy_c * sizeof(*cells));
        if (copy_c > 0 && cells[(size_t)r * (size_t)cols + (size_t)(copy_c - 1)].width == 2 && copy_c == cols)
            cells[(size_t)r * (size_t)cols + (size_t)(copy_c - 1)] = blank;
    }
    free(s->sync_snap.cells);
    s->sync_snap.cells = cells;
    s->sync_snap.rows = rows;
    s->sync_snap.cols = cols;
    if (s->sync_snap.cursor_row >= rows) s->sync_snap.cursor_row = rows - 1;
    if (s->sync_snap.cursor_col >= cols) s->sync_snap.cursor_col = cols - 1;
}

bool backmux_screen_sync_active(const struct backmux_screen *s) {
    return s && s->sync_active;
}

int64_t backmux_screen_sync_due(struct backmux_screen *s, int64_t now_ms) {
    if (!s || !s->sync_active) return -1;
    /* A real refill gets its explicit interval, measured from its opening
     * sequence. A status-only redraw cannot postpone the prelude deadline. */
    bool refill = s->sync_prelude && s->sync_explicit && s->sync_displaced;
    int64_t left = (refill ? s->refill_since_ms : s->sync_since_ms) + 200 - now_ms;
    if (left > 0) return left;
    backmux_screen_clear_sync(s);
    return 0;
}

void backmux_screen_end_sync(struct backmux_screen *s) {
    backmux_screen_clear_sync(s);
}

/* Flush only the visible prefix before latching a frame. Incomplete control
 * sequences never publish by themselves, regardless of the read boundary. */
static void publish_pending(struct backmux_screen *s) {
    if (!s->sync_active && s->publish_pending) {
        s->pub_gen++;
        s->publish_pending = false;
    }
}

static void sync_begin(struct backmux_screen *s, bool explicit_sync) {
    if (s->sync_explicit || (s->sync_active && !explicit_sync)) return;
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return;
    if (!s->sync_active) {
        if (backmux_screen_capture_live(s, &s->sync_snap) != 0) return;
        publish_pending(s);
        s->sync_top_continues = backmux_screen_live_continues(s, 0);
        s->sync_cursor_style = backmux_screen_cursor_style(s);
        s->sync_active = true;
        backmux_screen_set_hooks(s, s->hooks, s->hooks_ctx);
    }
    /* Transferring a bare clear into DEC sync grants the explicit update
     * its own deadline. Repeated status-only preludes cannot extend it. */
    int64_t now = (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
    if (s->sync_prelude) s->refill_since_ms = now;
    else s->sync_since_ms = now;
    s->sync_explicit = explicit_sync;
}

/* Observe libvterm's parsed operations before they mutate the grid. Keep its
 * own state callbacks and input bytes intact, including split CSI and UTF-8. */
static struct backmux_screen *parser_screen(void *user) {
    VTermState *state = user;
    return vterm_screen_get_cbdata(state->vt->screen);
}

static int sync_text(const char *bytes, size_t len, void *user) {
    struct backmux_screen *s = parser_screen(user);
    s->paint_seen = false;
    int n = s->parser->text(bytes, len, user);
    s->publish_pending = true;
    if (s->sync_active && !s->sync_explicit && !s->sync_ed3 && s->paint_seen)
        backmux_screen_clear_sync(s);
    return n;
}

static int sync_control(unsigned char control, void *user) {
    struct backmux_screen *s = parser_screen(user);
    s->publish_pending = true;
    return s->parser->control(control, user);
}

static int sync_escape(const char *bytes, size_t len, void *user) {
    struct backmux_screen *s = parser_screen(user);
    int result = s->parser->escape(bytes, len, user);
    s->publish_pending = true;
    if (len == 1 && bytes[0] == 'c') backmux_screen_clear_sync(s);
    return result;
}

static bool has_sync_mode(const long args[], int count) {
    bool found = false;
    for (int i = 0; i < count; i++) {
        if (CSI_ARG_HAS_MORE(args[i])) return false;
        if (args[i] == 2026) found = true;
    }
    return found;
}

static int sync_csi(const char *leader, const long args[], int count, const char *intermed, char cmd, void *user) {
    struct backmux_screen *s = parser_screen(user);
    bool mode = (cmd == 'h' || cmd == 'l') && leader && !strcmp(leader, "?") && !intermed &&
                has_sync_mode(args, count);
    if (mode && cmd == 'h') sync_begin(s, true);
    if (!leader && !intermed && cmd == 'J' && count && !s->state->mode.alt_screen &&
        (args[0] == 2 || args[0] == 3)) {
        sync_begin(s, false);
        if (s->sync_active && args[0] == 3) {
            s->sync_ed3 = true;
            s->sync_displaced = false;
        }
    }
    int result = s->parser->csi(leader, args, count, intermed, cmd, user);
    if (!mode || count > 1) s->publish_pending = true;
    if (mode && cmd == 'l' && s->sync_explicit) {
        /* Some primary applications draw only their last few lines and a
         * status strip before the synchronized transcript refill. */
        if (s->sync_ed3 && !s->sync_displaced) {
            s->sync_explicit = false;
            s->sync_prelude = true;
        } else backmux_screen_clear_sync(s);
    }
    return result;
}

void backmux_screen_init_sync(struct backmux_screen *s) {
    s->parser = s->vt->parser.callbacks;
    s->observer = *s->parser;
    s->observer.text = sync_text;
    s->observer.control = sync_control;
    s->observer.escape = sync_escape;
    s->observer.csi = sync_csi;
    vterm_parser_set_callbacks(s->vt, &s->observer, s->state);
}

void backmux_screen_feed(struct backmux_screen *s, const char *bytes, size_t n) {
    if (!s || !n) return;
    vterm_input_write(s->vt, bytes, n);
    publish_pending(s);
}

static void read_cells(const struct backmux_screen *s, struct backmux_snapshot *out) {
    int rows = out->rows, cols = out->cols;
    memcpy(out->title, s->title, sizeof(out->title));
    for (int r = 0; r < rows; r++) {
        for (int c = 0; c < cols; c++) {
            VTermScreenCell vc;
            if (vterm_screen_get_cell(s->vs, (VTermPos){.row = r, .col = c}, &vc))
                backmux_screen_cell_of(s, &vc, &out->cells[(size_t)r * cols + c]);
        }
        if (r > 0 && backmux_screen_live_continues(s, r))
            out->cells[(size_t)r * cols].flags |= BACKMUX_CELL_WRAPPED;
    }
}

const struct backmux_snapshot *backmux_screen_view(struct backmux_screen *s, uint64_t *id) {
    static atomic_uint_fast64_t next_id = 1;
    if (!s || !id) return NULL;
    if (!s->surface_id) {
        s->surface_id = atomic_fetch_add_explicit(&next_id, 1, memory_order_relaxed);
        backmux_screen_set_hooks(s, s->hooks, s->hooks_ctx);
    }
    *id = s->surface_id;
    if (s->sync_active) return &s->sync_snap;
    struct backmux_snapshot *v = &s->display;
    if (v->cells && s->display_gen == s->pub_gen) return v;
    struct backmux_snapshot next = {0};
    if (backmux_live_header(s, &next)) return NULL;
    size_t bytes = (size_t)next.rows * next.cols * sizeof(*next.cells);
    next.cells = v->cells;
    if (v->rows != next.rows || v->cols != next.cols) {
        next.cells = realloc(v->cells, bytes);
        if (!next.cells) return NULL;
    }
    bool resized = v->rows != next.rows || v->cols != next.cols;
    if (resized) {
        free(s->pending);
        free(s->delta);
        s->pending = calloc(next.rows, sizeof(*s->pending));
        s->delta = calloc(next.rows, sizeof(*s->delta));
    }
    s->delta_base = s->display_gen;
    s->incremental = !resized && !s->repaint && s->pending && s->delta &&
                     v->modes.alt_screen == next.modes.alt_screen;
    if (s->incremental) {
        memcpy(next.title, s->title, sizeof(next.title));
        memcpy(s->delta, s->pending, next.rows * sizeof(*s->delta));
        for (int j = 0; j < next.rows; ++j) {
            int r = s->move_delta < 0 ? next.rows - j - 1 : j;
            struct backmux_cell *row = next.cells + (size_t)r * next.cols;
            struct backmux_row_damage touched = s->delta[r];
            s->delta[r] = (struct backmux_row_damage){0};
            int origin = r + s->move_delta;
            if (s->move_delta && r >= s->move_top && r < s->move_end &&
                origin >= s->move_top && origin < s->move_end) {
                const struct backmux_cell *src = next.cells + (size_t)origin * next.cols;
                int start = 0, end = next.cols;
                while (start < end && !memcmp(row + start, src + start, sizeof(*row))) start++;
                while (end - start >= 16 && !memcmp(row + end - 16, src + end - 16, 16 * sizeof(*row))) end -= 16;
                while (end > start && !memcmp(row + end - 1, src + end - 1, sizeof(*row))) end--;
                if (start < end) {
                    memcpy(row + start, src + start, (end - start) * sizeof(*row));
                    s->delta[r] = (struct backmux_row_damage){start, end};
                }
            }
            bool wrap = r > 0 && backmux_screen_live_continues(s, r);
            if (wrap != !!(row->flags & BACKMUX_CELL_WRAPPED)) {
                row->flags ^= BACKMUX_CELL_WRAPPED;
                s->delta[r].first = 0;
                if (!s->delta[r].end) s->delta[r].end = 1;
            }
            /* A VT move invalidates the entire destination, even when
             * only the line number changed. Narrow before graph publication. */
            for (int c = touched.first; c < touched.end; c++) {
                VTermScreenCell vc;
                struct backmux_cell next_cell = {0};
                if (vterm_screen_get_cell(s->vs, (VTermPos){.row = r, .col = c}, &vc))
                    backmux_screen_cell_of(s, &vc, &next_cell);
                if (!c && wrap) next_cell.flags |= BACKMUX_CELL_WRAPPED;
                if (memcmp(&row[c], &next_cell, sizeof(next_cell)) == 0) continue;
                row[c] = next_cell;
                if (!s->delta[r].end || c < s->delta[r].first) s->delta[r].first = c;
                if (c >= s->delta[r].end) s->delta[r].end = c + 1;
            }
        }
    } else {
        memset(next.cells, 0, bytes);
        read_cells(s, &next);
    }
    if (s->pending) memset(s->pending, 0, next.rows * sizeof(*s->pending));
    s->published_shift = (struct backmux_row_shift){0};
    if (s->incremental && s->move_delta && abs(s->move_delta) < s->move_end - s->move_top)
        s->published_shift = (struct backmux_row_shift){s->move_top, s->move_end, -s->move_delta};
    s->move_delta = 0;
    s->repaint = false;
    *v = next;
    s->display_gen = s->pub_gen;
    return v;
}

uint64_t backmux_screen_surface_id(const struct backmux_screen *s) {
    return s ? s->surface_id : 0;
}

struct backmux_row_shift backmux_screen_row_shift(const struct backmux_screen *s) {
    if (!s || s->sync_active || s->display_gen != s->pub_gen) return (struct backmux_row_shift){0};
    return s->published_shift;
}

const struct backmux_row_damage *backmux_screen_delta(const struct backmux_screen *s, uint64_t *base) {
    if (!s || !base || !s->incremental || s->sync_active) return NULL;
    /* The C viewport and retained presenter share this delta. Reject a
     * mismatched span before either consumer narrows its copy. */
    for (int r = 0; r < s->display.rows; r++) {
        struct backmux_row_damage d = s->delta[r];
        if ((d.first || d.end) && (d.first >= d.end || d.end > s->display.cols)) return NULL;
    }
    *base = s->delta_base;
    return s->delta;
}

int backmux_screen_capture_live(const struct backmux_screen *s, struct backmux_snapshot *out) {
    memset(out, 0, sizeof(*out));
    if (backmux_live_header(s, out) != 0) return -1;
    int rows = out->rows, cols = out->cols;
    out->cells = calloc((size_t)rows * (size_t)cols, sizeof(*out->cells));
    if (!out->cells) return -1;
    read_cells(s, out);
    return 0;
}
