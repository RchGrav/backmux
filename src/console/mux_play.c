/* Playback reconstructs the active pane's recording at the playhead.
 * The transport and scrubber overlay pane cells at the existing size. */
#include "mux.h"
#include "backmux/recording.h"
#include "backmux/vcr.h"
#include "backmux/timecode.h"

/* How often the recording is looked at again for what its broker has
 * written since: the pane goes on being recorded while its past plays. */
#define PLAY_REFRESH_MS 500

struct mux_play {
    struct pane *pane; /* whose recording */
    int fd;
    th_reader *r;
    uint64_t first_ns, through_ns; /* what the recording covers */
    uint64_t at_ns;                /* the playhead */
    vcr_transport vcr;
    int64_t wall_ms;      /* when the playhead last moved */
    int64_t refreshed_ms; /* when the recording was last looked at again */
    bool big_clock;
    bool have_frame, dragging;
    int frame_cols, frame_rows;
    struct backmux_snapshot frame; /* the screen at the playhead */
    th_cursor cursor;
    th_state *lines;            /* lines laid out at the pane's size, at the playhead */
    struct mux_history_pending pending;
    bool start_at_first;
};

static const struct comp_style ST_PLAY_BAR = {0, 250, 236};
static const struct comp_style ST_PLAY_FWD = {BACKMUX_ATTR_BOLD, 114, 236};  /* green: forward */
static const struct comp_style ST_PLAY_REV = {BACKMUX_ATTR_BOLD, 80, 236};   /* cyan: backward */
static const struct comp_style ST_PLAY_STOP = {BACKMUX_ATTR_BOLD, 221, 236}; /* yellow: stopped */
static const struct comp_style ST_PLAY_CODE = {BACKMUX_ATTR_BOLD, 231, 236};
static const struct comp_style ST_PLAY_DIM = {0, 243, 236};
static const struct comp_style ST_PLAY_BIG = {0, 231, -1};

static int content_rows(const struct pane *p) { return p->rows - (p->rows >= 3 ? 2 : 1); }

static const struct backmux_big_font *clock_font(const struct mux_play *pl, int rows, int cols, char text[16]) {
    if (rows < BACKMUX_BIG_ROWS + 3) return NULL;
    backmux_timecode((pl->at_ns - pl->first_ns) / 1000, text);
    return backmux_big_fit(text, (size_t)cols);
}

/* Moves the reader to the playhead and takes the screen there. A moment
 * the recording holds as lines of text (a shell) is laid out at the pane's
 * size, so its text reflows to the pane as it is now; a moment it holds as
 * a screen (a full-screen program) is that screen. The switch between the
 * two follows the recording. */
static bool take_position(struct mux_play *pl, const th_seek_result *where) {
    const th_state *s = NULL;
    if (where->representation == TH_REPR_LOGICAL) {
        int cols = pl->pane->cols, rows = content_rows(pl->pane);
        if (rows < 1) rows = 1;
        if (!pl->lines && th_state_create(&pl->lines, (uint32_t)cols, (uint32_t)rows) != TH_OK) return false;
        if (th_layout_viewport(pl->r, 0, 0, (uint32_t)cols, (uint32_t)rows, pl->at_ns, pl->lines) != TH_OK) return false;
        s = pl->lines;
    } else if (th_get_state(pl->r, &s) != TH_OK) {
        return false;
    }
    if (!backmux_recording_snapshot(s, &pl->frame)) return false;
    pl->cursor = (th_cursor){0};
    (void)th_state_get_cursor(s, pl->frame.modes.alt_screen, &pl->cursor);
    pl->frame_cols = pl->pane->cols;
    pl->frame_rows = pl->pane->rows;
    pl->have_frame = true;
    return true;
}

static bool take_frame(struct mux_play *pl) {
    th_seek_result where;
    return th_seek_time(pl->r, pl->at_ns, &where) == TH_OK && take_position(pl, &where);
}

static bool refresh_range(struct mux_play *pl) {
    return th_reader_refresh(pl->r) == TH_OK && th_reader_time_range(pl->r, &pl->first_ns, &pl->through_ns) == TH_OK;
}

void mux_play_leave(struct mux *m) {
    struct mux_play *pl = m->play;
    if (!pl) return;
    th_reader_close(pl->r);
    if (pl->fd >= 0) close(pl->fd);
    th_state_destroy(pl->lines);
    free(pl->frame.cells);
    free(pl);
    m->play = NULL;
    m->dirty = true;
}

static void load_playback(struct mux *m) {
    struct mux_play *pl = m->play;
    bool ok = refresh_range(pl);
    pl->at_ns = pl->start_at_first ? pl->first_ns : pl->through_ns;
    if (!ok || !take_frame(pl)) {
        mux_play_leave(m);
        mux_notice(m, "No recording is available for this pane.");
        return;
    }
    pl->wall_ms = pl->refreshed_ms = mux_mono_ms();
    m->dirty = true;
}

void mux_play_enter(struct mux *m) {
    struct pane *p = m->active;
    if (!p || m->play) return;
    if (m->scroll) mux_scroll_leave(m); /* one look at the past at a time */
    struct mux_play *pl = calloc(1, sizeof(*pl));
    if (!pl) return;
    pl->pane = p;
    m->play = pl;
    pl->r = mux_th_open(m, p, &pl->fd, &pl->pending);
    if (!pl->r) {
        mux_play_leave(m);
        mux_notice(m, "No recording is available for this pane.");
        return;
    }
    vcr_stop(&pl->vcr);
    if (!pl->pending.deadline) load_playback(m);
    m->dirty = true;
}

bool mux_play_on(const struct mux *m, const struct pane *p) { return m->play && m->play->pane == p; }

void mux_play_cursor(const struct mux *m, const struct pane *p, struct comp_want *want) {
    const struct mux_play *pl = m->play;
    const th_cursor *cursor = &pl->cursor;
    int rows = content_rows(p);
    if (!pl->have_frame || !cursor->visible || rows <= 0 || cursor->row >= (uint32_t)rows ||
        cursor->column >= (uint32_t)p->cols) return;
    if (pl->big_clock) {
        char text[16];
        int top = (p->rows - 1 - BACKMUX_BIG_ROWS) / 2;
        if ((int)cursor->row >= top - 1 && (int)cursor->row <= top + BACKMUX_BIG_ROWS &&
            clock_font(pl, p->rows, p->cols, text)) return;
    }
    want->cursor_row = p->row + (int)cursor->row;
    want->cursor_col = p->col + (int)cursor->column;
    want->cursor_style = 2 * (cursor->shape + 1);
    /* The playhead determines the phase, including during reverse and pause. */
    want->cursor_visible = !cursor->blink || (pl->at_ns - pl->first_ns) % TH_SECOND_NS < TH_SECOND_NS / 2;
}

/* While the playhead moves, the next frame is due at the frame rate. */
bool mux_play_moving(const struct mux *m) {
    return m->play && (m->play->pending.deadline || m->play->vcr.mode == VCR_PLAYING);
}

static void jump_to(struct mux_play *pl, uint64_t time_ns) {
    vcr_stop(&pl->vcr);
    pl->at_ns = time_ns;
    (void)take_frame(pl);
}

static bool key_is(const unsigned char *k, size_t n, const char *key) {
    return strlen(key) == n && memcmp(k, key, n) == 0;
}

/* A key while a pane plays back. True when playback took it. */
bool mux_play_key(struct mux *m, const unsigned char *k, size_t n) {
    struct mux_play *pl = m->play;
    if (!pl) return false;
    m->dirty = true;
    if (n != 1) {
        int mod;
        char arrow = mux_arrow_of(k, n, &mod, false);
        if (arrow && mod == 1) {
            if (arrow == 'C' || arrow == 'D')
                vcr_step_direction(&pl->vcr, arrow == 'C' ? 1 : -1, VCR_EXPONENTIAL);
            else
                vcr_scale_speed(&pl->vcr, arrow == 'A' ? 1.10 : 0.90);
            pl->wall_ms = m->now;
        } else if (key_is(k, n, "\x1b[H") || key_is(k, n, "\x1bOH") || key_is(k, n, "\x1b[1~")) {
            if (pl->pending.deadline) {
                pl->start_at_first = true;
                vcr_stop(&pl->vcr);
            } else jump_to(pl, pl->first_ns);
        } else if (key_is(k, n, "\x1b[F") || key_is(k, n, "\x1bOF") || key_is(k, n, "\x1b[4~")) {
            if (pl->pane->ended) {
                (void)refresh_range(pl);
                jump_to(pl, pl->through_ns);
            } else {
                mux_play_leave(m);
            }
        }
        return true;
    }
    switch (k[0]) {
    case ',':
    case '.':
        vcr_step_direction(&pl->vcr, k[0] == '.' ? 1 : -1, VCR_HYPERBOLIC);
        pl->wall_ms = m->now;
        break;
    case ' ':
        if (pl->vcr.mode == VCR_PLAYING) jump_to(pl, pl->at_ns);
        pl->wall_ms = m->now;
        break;
    case '/':
        pl->big_clock = !pl->big_clock;
        break;
    case '?': /* playback's own keys, as ? in a mode shows that mode's */
        m->help = true;
        break;
    case 0x1b:
    case 'q':
        mux_play_leave(m);
        break;
    default:
        break;
    }
    return true;
}

bool mux_play_mouse(struct mux *m, int b, int row, int col, bool release) {
    struct mux_play *pl = m->play;
    if (!pl || pl->pane != m->active) return false;
    const struct pane *p = pl->pane;
    bool inside = p->visible && row >= p->row && row < p->row + p->rows &&
                  col >= p->col && col < p->col + p->cols;
    if (pl->pending.deadline) return inside;
    if ((b & 64) != 0) return inside;
    if (!pl->dragging) {
        if (!inside) return false;
        if (release || (b & 35) != 0 || row != p->row + p->rows - 1) return true;
        (void)refresh_range(pl);
        pl->dragging = true;
    }
    int x = col - p->col;
    int last = p->cols - 1;
    if (x < 0) x = 0;
    if (x > last) x = last;
    uint64_t span = pl->through_ns - pl->first_ns;
    uint64_t offset = last > 0 ? span / (uint64_t)last * (uint64_t)x +
                                span % (uint64_t)last * (uint64_t)x / (uint64_t)last : 0;
    jump_to(pl, pl->first_ns + offset);
    m->dirty = true;
    if (release) {
        pl->dragging = false;
        if (last > 0 && x == last && !p->ended) mux_play_leave(m);
    }
    return true;
}

/* Advance the playhead by elapsed wall time at the selected rate. */
void mux_play_tick(struct mux *m) {
    struct mux_play *pl = m->play;
    if (!pl) return;
    bool there = false;
    for (int i = 0; i < MUX_SLOTS; i++) there = there || m->base[i] == pl->pane;
    if (!there) { /* its pane was closed */
        mux_play_leave(m);
        return;
    }
    if (pl->pending.deadline) {
        if (!mux_th_waiting(&pl->pending, pl->fd, pl->r, m->now)) load_playback(m);
        return;
    }
    if (m->now - pl->refreshed_ms >= PLAY_REFRESH_MS) {
        pl->refreshed_ms = m->now;
        (void)refresh_range(pl);
    }
    if (pl->frame_cols != pl->pane->cols || pl->frame_rows != pl->pane->rows)
        (void)take_frame(pl);
    if (pl->vcr.mode != VCR_PLAYING) {
        pl->wall_ms = m->now;
        return;
    }
    uint64_t elapsed = m->now > pl->wall_ms ? (uint64_t)(m->now - pl->wall_ms) * 1000000 : 0;
    pl->wall_ms = m->now;
    th_seek_result where;
    if (th_advance_playhead(pl->r, elapsed, vcr_signed_rate(&pl->vcr), NULL, &where) != TH_OK) return;
    bool moved = pl->at_ns != where.selected_time_ns;
    pl->at_ns = where.selected_time_ns;
    if (pl->vcr.dir < 0 && pl->at_ns == pl->first_ns) {
        vcr_stop(&pl->vcr);
    } else if (pl->vcr.dir > 0 && pl->at_ns == pl->through_ns) {
        (void)refresh_range(pl);
        if (pl->at_ns == pl->through_ns) {
            if (pl->pane->ended) vcr_stop(&pl->vcr);
            else {
                mux_play_leave(m);
                return;
            }
        }
    }
    if (moved) (void)take_position(pl, &where);
    m->dirty = true; /* the timecode rolls: the next frame is due */
}

/* The transport row over the pane's last row: which way and how fast, the
 * timecode, where the playhead is in the recording, and its length. */
static void draw_transport(struct mux *m, const struct mux_play *pl, int row, int col, int width) {
    char what[32], rate[8], now[16], total[16];
    const struct comp_style *st = &ST_PLAY_STOP;
    if (pl->vcr.mode != VCR_PLAYING) {
        snprintf(what, sizeof(what), "PAUSED");
    } else {
        if (pl->vcr.v > VCR_VMIN && pl->vcr.v < 0.01) snprintf(rate, sizeof(rate), "%.4f", pl->vcr.v);
        else backmux_rate_text(pl->vcr.v, rate);
        snprintf(what, sizeof(what), "%s %s\xc3\x97", pl->vcr.dir > 0 ? "\xe2\x96\xb6" : "\xe2\x97\x80",
                 rate[0] == '0' ? rate + 1 : rate);
        st = pl->vcr.dir > 0 ? &ST_PLAY_FWD : &ST_PLAY_REV;
    }
    uint64_t span = pl->through_ns - pl->first_ns, done = pl->at_ns - pl->first_ns;
    backmux_timecode(done / 1000, now);
    backmux_timecode(span / 1000, total);
    comp_fill(m->comp, row, col, width, &ST_PLAY_BAR);
    if (width < 2) return;
    int x = col;
    if (width >= 21) x += mux_put(m, row, x, 8, what, st) + 1;
    x += mux_put(m, row, x, col + width - x, now, &ST_PLAY_CODE);
    if (col + width - x > (int)strlen(total) + 2)
        mux_put(m, row, col + width - (int)strlen(total), (int)strlen(total), total, &ST_PLAY_DIM);
}

/* The large timecode over the middle of the pane, on a cleared band. */
static void draw_big_clock(struct mux *m, const struct mux_play *pl, int row, int col, int rows, int cols) {
    char text[16];
    const struct backmux_big_font *f = clock_font(pl, rows, cols, text);
    if (!f) return;
    int top = row + (rows - 1 - BACKMUX_BIG_ROWS) / 2;
    int left = col + (cols - (int)backmux_big_width(f, text)) / 2;
    for (int r = -1; r <= BACKMUX_BIG_ROWS; r++)
        if (top + r >= row) comp_fill(m->comp, top + r, col, cols, &ST_PLAY_BIG);
    int x = left;
    for (size_t i = 0; text[i]; i++) {
        const char *const *glyph = f->glyphs[text[i] == ':' ? 10 : text[i] - '0'];
        for (int r = 0; r < BACKMUX_BIG_ROWS; r++)
            for (int c = 0; glyph[r][c]; c++)
                if (glyph[r][c] == '#') mux_put(m, top + r, x + c, 1, "\xe2\x96\x88", &ST_PLAY_BIG); /* U+2588 */
        x += (int)((text[i] == ':' ? f->colon : f->digit) + f->gap);
    }
}

static void draw_scrubber(struct mux *m, const struct mux_play *pl, const struct pane *p) {
    uint64_t span = pl->through_ns - pl->first_ns;
    double position = span ? (double)(pl->at_ns - pl->first_ns) / (double)span : 1.0;
    int head = (int)lround(position * (p->cols - 1));
    const struct comp_style *style = pl->vcr.mode == VCR_PAUSED ? &ST_PLAY_STOP :
                                     pl->vcr.dir < 0 ? &ST_PLAY_REV : &ST_PLAY_FWD;
    int row = p->row + p->rows - 1;
    comp_fill(m->comp, row, p->col, p->cols, &ST_PLAY_BAR);
    for (int col = 0; col < p->cols; col++) {
        if (col == head) comp_put(m->comp, row, p->col + col, 0x25cf, &ST_PLAY_CODE);
        else comp_put(m->comp, row, p->col + col, col < head ? 0x2501 : 0x2500,
                      col < head ? style : &ST_PLAY_DIM);
    }
}

/* Draws p as its recording when it is the pane playing back. False for a
 * live pane, which the caller draws. */
bool mux_play_blit(struct mux *m, const struct pane *p) {
    const struct mux_play *pl = m->play;
    if (!pl || pl->pane != p || !pl->have_frame) return false;
    comp_blit(m->comp, &pl->frame, p->row, p->col, p->rows, p->cols);
    if (pl->big_clock) draw_big_clock(m, pl, p->row, p->col, p->rows, p->cols);
    if (p->rows >= 3) draw_transport(m, pl, p->row + p->rows - 2, p->col, p->cols);
    draw_scrubber(m, pl, p);
    return true;
}
