/* screen/screen_blood.c - Pure-Blood VT engine adapter (`blood/vt` + `blood/screen`)
 * for live `backmux` and `backmux-test`. Obeys screen layer DAG (no upper-layer includes). */
#include "screen_impl.h"

#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

struct bm_vt_feed_summary {
    uint8_t alt_exited;
    uint8_t clear_history;
    uint8_t sync_released;
    uint8_t pad;
    uint32_t evicted_rows;
    uint32_t scroll_moves;
};

struct bm_vt_scroll_move {
    uint8_t alternate;
    uint8_t full_width;
    uint16_t pad;
    int32_t top_row;
    int32_t bottom_row;
    int32_t left_col;
    int32_t right_col;
    int32_t delta_rows;
};

struct bm_vt_modes {
    uint8_t cursor_visible;
    uint8_t alt_screen;
    uint8_t app_cursor_keys;
    uint8_t app_keypad;
    uint8_t bracketed_paste;
    uint8_t focus_report;
    uint8_t mouse;
    uint8_t mouse_sgr;
};

struct bm_vt_header {
    uint16_t rows;
    uint16_t cols;
    uint16_t cursor_row;
    uint16_t cursor_col;
    struct bm_vt_modes modes;
};

extern uint64_t bm_blood_vt_new(int32_t rows, int32_t cols);
extern void bm_blood_vt_free(uint64_t h);
extern void bm_blood_vt_resize(uint64_t h, int32_t rows, int32_t cols);
extern void bm_blood_vt_size(uint64_t h, int32_t *rows, int32_t *cols);
extern void bm_blood_vt_feed(uint64_t h, const uint8_t *bytes, size_t len, int64_t now_ms, uint64_t marks_fp, struct bm_vt_feed_summary *sum);
extern void bm_blood_vt_set_in_alt_exit(uint64_t h, bool active);
extern uint32_t bm_blood_vt_evicted_row(uint64_t h, uint32_t idx, struct backmux_cell *out_cells, size_t cap);
extern bool bm_blood_vt_scroll_move(uint64_t h, uint32_t idx, struct bm_vt_scroll_move *mv);
extern int32_t bm_blood_vt_header(uint64_t h, struct bm_vt_header *hdr);
extern void bm_blood_vt_cursor_live(uint64_t h, int32_t *row, int32_t *col);
extern int32_t bm_blood_vt_read_cells(uint64_t h, uint64_t marks_fp, struct backmux_cell *out_cells, size_t cap);
extern int32_t bm_blood_vt_take_view_delta(uint64_t h, struct backmux_row_damage *dmg, size_t cap, struct backmux_row_shift *shift);
extern bool bm_blood_vt_row_continues(uint64_t h, int32_t row);
extern bool bm_blood_vt_sync_active(uint64_t h);
extern int64_t bm_blood_vt_sync_due(uint64_t h, int64_t now_ms);
extern void bm_blood_vt_end_sync(uint64_t h);
extern uint64_t bm_blood_vt_pub_gen(uint64_t h);
extern uint64_t bm_blood_vt_title_copy(uint64_t h, uint8_t *buf, size_t cap);
extern int32_t bm_blood_vt_link_copy(uint64_t h, uint32_t id, uint8_t *buf, size_t cap);
extern int32_t bm_blood_vt_cursor_style(uint64_t h);
extern uint32_t bm_blood_vt_take_bells(uint64_t h);
extern uint64_t bm_blood_vt_take_output(uint64_t h, uint8_t *buf, size_t cap);
extern void bm_blood_vt_discard_output(uint64_t h);
extern int32_t bm_blood_vt_take_clipboard(uint64_t h, uint8_t *buf, size_t cap, uint64_t *out_len);
extern void bm_blood_vt_palette(uint64_t h, uint8_t *fg, size_t fg_len, uint8_t *bg, size_t bg_len, uint8_t *pal, size_t pal_len);
extern int32_t bm_blood_vt_send_key(uint64_t h, const uint8_t *name, size_t len);
extern void bm_blood_vt_send_paste(uint64_t h, const uint8_t *text, size_t len);
extern int32_t bm_blood_vt_send_mouse(uint64_t h, const uint8_t *act, size_t len, int32_t btn, int32_t row, int32_t col);
extern void bm_blood_vt_mouse_event(uint64_t h, int32_t ev, int32_t btn, int32_t row, int32_t col, int32_t mods);
extern int32_t bm_blood_vt_char_width(uint32_t cp);

static int64_t mono_now_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0;
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static void unpack_modes(const struct bm_vt_modes *in, struct backmux_screen_modes *out) {
    memset(out, 0, sizeof(*out));
    out->cursor_visible = in->cursor_visible != 0;
    out->alt_screen = in->alt_screen != 0;
    out->app_cursor_keys = in->app_cursor_keys != 0;
    out->app_keypad = in->app_keypad != 0;
    out->bracketed_paste = in->bracketed_paste != 0;
    out->focus_report = in->focus_report != 0;
    out->mouse = in->mouse;
    out->mouse_sgr = in->mouse_sgr != 0;
}

static bool blood_init(struct backmux_screen *s, int rows, int cols) {
    s->blood_vt = bm_blood_vt_new(rows, cols);
    return s->blood_vt != 0;
}

static void blood_free(struct backmux_screen *s) {
    if (s->blood_vt) {
        bm_blood_vt_free(s->blood_vt);
        s->blood_vt = 0;
    }
}

static void blood_feed(struct backmux_screen *s, const char *bytes, size_t n) {
    struct bm_vt_feed_summary sum = {0};
    bm_blood_vt_feed(s->blood_vt, (const uint8_t *)bytes, n, mono_now_ms(), (uint64_t)(uintptr_t)backmux_marks_of, &sum);
    if (sum.alt_exited && s->before_alt_exit) {
        bm_blood_vt_set_in_alt_exit(s->blood_vt, true);
        s->before_alt_exit(s->alt_ctx);
        bm_blood_vt_set_in_alt_exit(s->blood_vt, false);
    }
    if (s->hooks) {
        if (sum.clear_history && s->hooks->clear_history) s->hooks->clear_history(s->hooks_ctx);
        int rows = 0, cols = 0;
        bm_blood_vt_size(s->blood_vt, &rows, &cols);
        if (sum.evicted_rows > 0 && s->hooks->pushline && cols > 0) {
            if (cols > s->pushcap) {
                struct backmux_cell *p = realloc(s->pushrow, (size_t)cols * sizeof(*p));
                if (p) { s->pushrow = p; s->pushcap = cols; }
            }
            if (s->pushrow) {
                for (uint32_t i = 0; i < sum.evicted_rows; i++) {
                    uint32_t got = bm_blood_vt_evicted_row(s->blood_vt, i, s->pushrow, (size_t)cols);
                    if (got > 0) s->hooks->pushline(s->hooks_ctx, (int)got, s->pushrow);
                }
            }
        }
        if (sum.scroll_moves > 0 && s->hooks->moverows) {
            for (uint32_t i = 0; i < sum.scroll_moves; i++) {
                struct bm_vt_scroll_move mv = {0};
                if (!bm_blood_vt_scroll_move(s->blood_vt, i, &mv) || !mv.delta_rows) continue;
                int reg = mv.bottom_row - mv.top_row + 1;
                int k = mv.delta_rows < 0 ? -mv.delta_rows : mv.delta_rows;
                if (k <= 0 || k >= reg) continue;
                struct backmux_screen_move hm = {
                    .rows = rows,
                    .cols = cols,
                    .alternate = mv.alternate != 0,
                    .left = mv.left_col,
                    .right = mv.right_col,
                    .dest_top = mv.delta_rows < 0 ? mv.top_row : mv.top_row + k,
                    .src_top = mv.delta_rows < 0 ? mv.top_row + k : mv.top_row,
                    .count = reg - k,
                };
                (void)s->hooks->moverows(s->hooks_ctx, &hm);
            }
        }
        if (s->hooks->cursor) {
            struct bm_vt_header hdr = {0};
            if (bm_blood_vt_header(s->blood_vt, &hdr) == 0)
                s->hooks->cursor(s->hooks_ctx, hdr.cursor_row, hdr.cursor_col, hdr.modes.cursor_visible != 0);
        }
        if (sum.sync_released && s->hooks->publish) s->hooks->publish(s->hooks_ctx);
    }
}

static void blood_resize(struct backmux_screen *s, int rows, int cols) {
    bm_blood_vt_resize(s->blood_vt, rows, cols);
    s->repaint = true;
}

static void blood_size(const struct backmux_screen *s, int *rows, int *cols) {
    int32_t r = 0, c = 0;
    bm_blood_vt_size(s->blood_vt, &r, &c);
    if (rows) *rows = r;
    if (cols) *cols = c;
}

static bool blood_row_continues(const struct backmux_screen *s, int row) {
    return bm_blood_vt_row_continues(s->blood_vt, row);
}

static void blood_modes(const struct backmux_screen *s, struct backmux_screen_modes *out) {
    struct bm_vt_header hdr = {0};
    if (bm_blood_vt_header(s->blood_vt, &hdr) == 0) unpack_modes(&hdr.modes, out);
    else memset(out, 0, sizeof(*out));
}

static size_t blood_take_output(struct backmux_screen *s, char *buf, size_t cap) {
    if (!buf || !cap) return 0;
    return (size_t)bm_blood_vt_take_output(s->blood_vt, (uint8_t *)buf, cap);
}

static void blood_discard_output(struct backmux_screen *s) {
    bm_blood_vt_discard_output(s->blood_vt);
}

static const char *blood_title(const struct backmux_screen *s) {
    struct backmux_screen *ms = (struct backmux_screen *)s;
    (void)bm_blood_vt_title_copy(s->blood_vt, (uint8_t *)ms->title, sizeof(ms->title));
    return ms->title;
}

static int blood_cursor_style(const struct backmux_screen *s) {
    return (int)bm_blood_vt_cursor_style(s->blood_vt);
}

static unsigned blood_take_bells(struct backmux_screen *s) {
    return (unsigned)bm_blood_vt_take_bells(s->blood_vt);
}

static bool blood_take_clipboard(struct backmux_screen *s, char **out, size_t *len) {
    uint8_t probe[256];
    uint64_t n = 0;
    int32_t rc = bm_blood_vt_take_clipboard(s->blood_vt, probe, sizeof(probe), &n);
    if (rc == 0 || n == 0) return false;
    char *buf = malloc((size_t)n);
    if (!buf) return false;
    if (rc == 1) {
        memcpy(buf, probe, (size_t)n);
    } else {
        uint64_t n2 = 0;
        if (bm_blood_vt_take_clipboard(s->blood_vt, (uint8_t *)buf, (size_t)n, &n2) != 1) {
            free(buf);
            return false;
        }
        n = n2;
    }
    *out = buf;
    *len = (size_t)n;
    return true;
}

static int blood_char_width(uint32_t cp) {
    return (int)bm_blood_vt_char_width(cp);
}

static int blood_send_key(struct backmux_screen *s, const char *name) {
    return (int)bm_blood_vt_send_key(s->blood_vt, (const uint8_t *)name, strlen(name));
}

static void blood_send_paste(struct backmux_screen *s, const char *text, size_t n) {
    bm_blood_vt_send_paste(s->blood_vt, (const uint8_t *)text, n);
}

static int blood_send_mouse(struct backmux_screen *s, const char *action, int button, int row, int col) {
    return (int)bm_blood_vt_send_mouse(s->blood_vt, (const uint8_t *)action, strlen(action), button, row, col);
}

static void blood_mouse_event(struct backmux_screen *s, enum backmux_mouse_event ev, int button, int row, int col, int mods) {
    bm_blood_vt_mouse_event(s->blood_vt, (int32_t)ev, button, row, col, mods);
}

static bool blood_display_cursor(const struct backmux_screen *s, int *row, int *col, bool *visible) {
    struct bm_vt_header hdr = {0};
    if (bm_blood_vt_header(s->blood_vt, &hdr) != 0) return false;
    *row = hdr.cursor_row;
    *col = hdr.cursor_col;
    *visible = hdr.modes.cursor_visible != 0;
    return true;
}

static void blood_cursor(const struct backmux_screen *s, int *row, int *col) {
    int32_t r = 0, c = 0;
    bm_blood_vt_cursor_live(s->blood_vt, &r, &c);
    *row = r;
    *col = c;
}

static void blood_palette(const struct backmux_screen *s, uint8_t fg[3], uint8_t bg[3], uint8_t palette[256][3]) {
    bm_blood_vt_palette(s->blood_vt, fg, 3, bg, 3, &palette[0][0], 256u * 3u);
}

static uint64_t blood_pub_gen(const struct backmux_screen *s) {
    return bm_blood_vt_pub_gen(s->blood_vt);
}

static int blood_snapshot(const struct backmux_screen *s, struct backmux_snapshot *out) {
    memset(out, 0, sizeof(*out));
    struct bm_vt_header hdr = {0};
    if (bm_blood_vt_header(s->blood_vt, &hdr) != 0) return -1;
    size_t count = (size_t)hdr.rows * (size_t)hdr.cols;
    out->cells = calloc(count, sizeof(*out->cells));
    if (!out->cells) return -1;
    if (bm_blood_vt_read_cells(s->blood_vt, (uint64_t)(uintptr_t)backmux_marks_of, out->cells, count) != 0) {
        free(out->cells);
        out->cells = NULL;
        return -1;
    }
    out->rows = hdr.rows;
    out->cols = hdr.cols;
    out->cursor_row = hdr.cursor_row;
    out->cursor_col = hdr.cursor_col;
    unpack_modes(&hdr.modes, &out->modes);
    (void)bm_blood_vt_title_copy(s->blood_vt, (uint8_t *)out->title, sizeof(out->title));
    return 0;
}

static const struct backmux_snapshot *blood_view(struct backmux_screen *s, uint64_t *id) {
    static atomic_uint_fast64_t next_id = 1;
    if (!s || !id) return NULL;
    if (!s->surface_id) s->surface_id = atomic_fetch_add_explicit(&next_id, 1, memory_order_relaxed);
    *id = s->surface_id;
    uint64_t gen = bm_blood_vt_pub_gen(s->blood_vt);
    struct backmux_snapshot *v = &s->display;
    if (v->cells && s->display_gen == gen) return v;
    struct bm_vt_header hdr = {0};
    if (bm_blood_vt_header(s->blood_vt, &hdr) != 0) return NULL;
    size_t count = (size_t)hdr.rows * (size_t)hdr.cols;
    bool resized = !v->cells || v->rows != hdr.rows || v->cols != hdr.cols;
    if (resized) {
        struct backmux_cell *nc = realloc(v->cells, count * sizeof(*nc));
        if (!nc) return NULL;
        v->cells = nc;
        free(s->delta);
        s->delta = calloc(hdr.rows, sizeof(*s->delta));
    }
    struct backmux_row_shift sh = {0};
    int32_t inc = s->delta ? bm_blood_vt_take_view_delta(s->blood_vt, s->delta, hdr.rows, &sh) : 0;
    if (bm_blood_vt_read_cells(s->blood_vt, (uint64_t)(uintptr_t)backmux_marks_of, v->cells, count) != 0) return NULL;
    bool alt_changed = !resized && (v->modes.alt_screen != (hdr.modes.alt_screen != 0));
    s->delta_base = s->display_gen;
    s->incremental = !resized && !alt_changed && inc != 0 && !bm_blood_vt_sync_active(s->blood_vt);
    s->published_shift = s->incremental ? sh : (struct backmux_row_shift){0};
    v->rows = hdr.rows;
    v->cols = hdr.cols;
    v->cursor_row = hdr.cursor_row;
    v->cursor_col = hdr.cursor_col;
    unpack_modes(&hdr.modes, &v->modes);
    (void)bm_blood_vt_title_copy(s->blood_vt, (uint8_t *)v->title, sizeof(v->title));
    s->display_gen = gen;
    s->pub_gen = gen;
    return v;
}

static bool blood_sync_active(const struct backmux_screen *s) {
    return bm_blood_vt_sync_active(s->blood_vt);
}

static int64_t blood_sync_due(struct backmux_screen *s, int64_t now_ms) {
    int64_t rem = bm_blood_vt_sync_due(s->blood_vt, now_ms);
    if (rem == 0 && s->hooks && s->hooks->publish) s->hooks->publish(s->hooks_ctx);
    return rem;
}

static void blood_end_sync(struct backmux_screen *s) {
    bool was = bm_blood_vt_sync_active(s->blood_vt);
    bm_blood_vt_end_sync(s->blood_vt);
    if (was && s->hooks && s->hooks->publish) s->hooks->publish(s->hooks_ctx);
}

static const char *blood_link(const struct backmux_screen *s, unsigned id) {
    struct backmux_screen *ms = (struct backmux_screen *)s;
    if (!ms->link_scratch) {
        ms->link_scratch = malloc(8192);
        if (!ms->link_scratch) return NULL;
    }
    int32_t n = bm_blood_vt_link_copy(s->blood_vt, (uint32_t)id, (uint8_t *)ms->link_scratch, 8192);
    return n > 0 ? ms->link_scratch : NULL;
}

static const struct backmux_vt_ops backmux_blood_vt_ops = {
    .init = blood_init,
    .free_screen = blood_free,
    .feed = blood_feed,
    .resize = blood_resize,
    .size = blood_size,
    .row_continues = blood_row_continues,
    .modes = blood_modes,
    .take_output = blood_take_output,
    .discard_output = blood_discard_output,
    .title = blood_title,
    .cursor_style = blood_cursor_style,
    .take_bells = blood_take_bells,
    .take_clipboard = blood_take_clipboard,
    .char_width = blood_char_width,
    .send_key = blood_send_key,
    .send_paste = blood_send_paste,
    .send_mouse = blood_send_mouse,
    .mouse_event = blood_mouse_event,
    .display_cursor = blood_display_cursor,
    .cursor = blood_cursor,
    .palette = blood_palette,
    .pub_gen = blood_pub_gen,
    .snapshot = blood_snapshot,
    .view = blood_view,
    .sync_active = blood_sync_active,
    .sync_due = blood_sync_due,
    .end_sync = blood_end_sync,
    .link = blood_link,
};

void backmux_screen_enable_blood_vt(void) {
    backmux_screen_install_vt_ops(&backmux_blood_vt_ops);
}

bool backmux_screen_is_blood_vt(const struct backmux_screen *s) {
    return s && s->blood_vt != 0 && s->vt == NULL;
}

__attribute__((constructor)) static void init_blood_vt(void) {
    backmux_screen_enable_blood_vt();
}
