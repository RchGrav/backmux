/* console/play_bar.c - draws the one-row playback bar and maps a column on
 * it to a part. */
#include "play_bar.h"
#include "backmux/console.h"
#include "backmux/timecode.h"
#include "backmux/vcr.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define BUTTON_W 4     /* each of the three transport buttons */
#define SPEED_W 8      /* "PAUSED", or an arrow and the rate */
#define BAR_MIN 8      /* a progress bar shorter than this is not worth a part's room */

static const struct comp_style ST_BAR = {0, 250, 236};
static const struct comp_style ST_BUTTON = {BACKMUX_ATTR_BOLD, 252, 238};
static const struct comp_style ST_FWD = {BACKMUX_ATTR_BOLD, 114, 236};  /* green: forward */
static const struct comp_style ST_REV = {BACKMUX_ATTR_BOLD, 80, 236};   /* cyan: backward */
static const struct comp_style ST_STOP = {BACKMUX_ATTR_BOLD, 221, 236}; /* yellow: stopped */
static const struct comp_style ST_CODE = {BACKMUX_ATTR_BOLD, 231, 238};
static const struct comp_style ST_DIM = {0, 243, 236};

static int put(struct compositor *comp, int row, int col, int max, const char *text, const struct comp_style *st) {
    return max > 0 ? comp_text(comp, row, col, max, text, strlen(text), st) : 0;
}

static long eighths_of(double fraction, int width) {
    long eighths = lround(fraction * width * 8);
    return eighths < 0 ? 0 : eighths > (long)width * 8 ? (long)width * 8 : eighths;
}

/* The progress bar: full cells from `from` to `to` (fractions), and the
 * cells at its two edges filled in eighths, so an edge moves an eighth of a
 * column at a time. The blocks a font has fill from the left (U+258F one
 * eighth to U+2589 seven): the end edge is one of them; the start edge is
 * one in swapped colours, its left part the track and the rest filled. The
 * rest is the track. Playing, from is 0 and to the playhead. */
static void draw_progress(struct compositor *comp, int row, int col, int width, double from, double to, const struct comp_style *fill) {
    const struct comp_style track = {0, fill->fg, 239}, swapped = {0, 239, fill->fg};
    long a = eighths_of(from, width), b = eighths_of(to, width);
    for (int x = 0; x < width; x++) {
        long lo = (long)x * 8, hi = lo + 8;
        long in = (b < hi ? b : hi) - (a > lo ? a : lo); /* eighths of this cell inside the part */
        if (in >= 8) comp_put(comp, row, col + x, 0x2588, &track);
        else if (in <= 0) comp_put(comp, row, col + x, ' ', &track);
        else if (a > lo && b >= hi) comp_put(comp, row, col + x, (uint32_t)(0x2590 - (8 - in)), &swapped);
        else comp_put(comp, row, col + x, (uint32_t)(0x2590 - in), &track);
    }
}

/* Search match bar: 1/8-block density ONLY at subcolumns where the searched
 * word appears; non-matching regions and zero-match searches draw empty track. */
static void draw_search_matches(struct compositor *comp, int row, int col, int width,
                                const struct play_bar *bar, const struct comp_style *fill) {
    const struct comp_style empty = {0, fill->fg, 239};
    const struct comp_style match_st = {0, 157, 239}, match_sw = {0, 239, 157};
    const struct comp_style head_st = {BACKMUX_ATTR_BOLD, 221, 241}, head_sw = {BACKMUX_ATTR_BOLD, 241, 221};
    if (width <= 0) return;
    if (!bar->match_count || !bar->match_ns || !bar->total_ns) {
        for (int x = 0; x < width; x++) comp_put(comp, row, col + x, ' ', &empty);
        return;
    }
    const double total = (double)bar->total_ns;
    const double total_e = (double)width * 8.0;
    const uint64_t beat_ns = 62500000ULL;
    double head_frac = (double)bar->done_ns / total;
    if (head_frac < 0.0) head_frac = 0.0;
    if (head_frac > 1.0) head_frac = 1.0;
    int head_x = (int)(head_frac * (double)width);
    if (head_x >= width) head_x = width - 1;

    size_t idx = 0;
    for (int x = 0; x < width; x++) {
        long lo = (long)x * 8, hi = lo + 8;
        uint8_t mask = 0;
        for (size_t k = idx; k < bar->match_count; k++) {
            uint64_t raw = bar->match_ns[k];
            uint64_t rel = raw > bar->origin_ns ? raw - bar->origin_ns : 0;
            if (rel > bar->total_ns) break;
            long e0 = (long)floor(((double)rel / total) * total_e);
            if (e0 >= (long)width * 8) e0 = (long)width * 8 - 1;
            if (e0 >= hi) break;
            uint64_t end_rel = rel + beat_ns > bar->total_ns ? bar->total_ns : rel + beat_ns;
            long e1 = (long)ceil(((double)end_rel / total) * total_e);
            if (e1 <= e0) e1 = e0 + 1;
            if (e1 > (long)width * 8) e1 = (long)width * 8;
            if (e1 <= lo) { idx = k + 1; continue; }
            long s = e0 > lo ? e0 : lo, e = e1 < hi ? e1 : hi;
            for (long sub = s; sub < e; sub++) mask |= (uint8_t)(1u << (sub - lo));
        }
        int in = 0;
        for (uint8_t m = mask; m; m &= (uint8_t)(m - 1)) in++;
        if (in == 0) {
            comp_put(comp, row, col + x, ' ', &empty);
            continue;
        }
        bool at_head = (x == head_x);
        const struct comp_style *fg = at_head ? &head_st : &match_st;
        const struct comp_style *sw = at_head ? &head_sw : &match_sw;
        if (in >= 8) comp_put(comp, row, col + x, 0x2588, fg);
        else if (!(mask & 1u) && (mask & 0x80u)) comp_put(comp, row, col + x, (uint32_t)(0x2590 - (8 - in)), sw);
        else comp_put(comp, row, col + x, (uint32_t)(0x2590 - in), fg);
    }
}

void play_bar_draw(struct compositor *comp, int row, int col, int width, const struct play_bar *bar, struct play_bar_hit *hit) {
    *hit = (struct play_bar_hit){.row = row};
    comp_fill(comp, row, col, width, &ST_BAR);
    if (width < 1) return;
    const struct comp_style *state = !bar->playing ? &ST_STOP : bar->dir < 0 ? &ST_REV : &ST_FWD;
    char speed[32], rate[8], code[20], run[32] = "";
    if (!bar->playing) {
        snprintf(speed, sizeof(speed), "PAUSED");
    } else {
        if (bar->speed >= VCR_VMIN && bar->speed < 1 && exp2(ilogb(bar->speed)) == bar->speed)
            snprintf(rate, sizeof(rate), "1/%d", (int)(1 / bar->speed));
        else backmux_rate_text(bar->speed, rate);
        snprintf(speed, sizeof(speed), "%s %s\xc3\x97", bar->dir > 0 ? "\xe2\x96\xb6" : "\xe2\x97\x80", rate[0] == '0' ? rate + 1 : rate);
    }
    uint64_t shown = bar->remaining && bar->total_ns > bar->done_ns ? bar->total_ns - bar->done_ns : bar->remaining ? 0 : bar->done_ns;
    code[0] = bar->remaining ? '-' : ' ';
    backmux_timecode(shown / 1000, code + 1);
    if (bar->run_count > 1) snprintf(run, sizeof(run), "Run %llu/%llu", (unsigned long long)bar->run, (unsigned long long)bar->run_count);

    /* Keep the seek target the same size when the direction changes. */
    if (bar->pane && width >= SPEED_W + 10) {
        int hint_w = width >= 61 ? 18 : 10;
        width -= hint_w;
        if (hint_w == 18)
            put(comp, row, col + width, 8, !bar->playing ? " ? ◀ 8×" : bar->dir < 0 ? " Reverse" : " Forward", state);
        put(comp, row, col + width + hint_w - 10, 10, "  Esc Live", &ST_CODE);
    }

    if (!bar->range && width >= 44) {
        hit->tools_w = 14;
        width -= hit->tools_w;
        hit->tools_x = col + width;
        put(comp, row, hit->tools_x + 1, 5, " Jog ", &ST_BUTTON);
        put(comp, row, hit->tools_x + 7, 7, "Search ", &ST_BUTTON);
    }

    /* What fits, in the order it is given up: the run label, the buttons
     * (their keys still work), the speed, the timecode. The progress bar
     * takes what is left. */
    int time_w = (int)strlen(code) + 1, run_w = run[0] ? (int)strlen(run) + 1 : 0;
    int buttons_w = 3 * BUTTON_W + 1, speed_w = SPEED_W + 1;
    if (width < buttons_w + speed_w + time_w + run_w + BAR_MIN) run_w = 0;
    if (width < buttons_w + speed_w + time_w + BAR_MIN) buttons_w = 0;
    if (width < speed_w + time_w + BAR_MIN) time_w = 0;
    if (width < speed_w) speed_w = width;

    int x = col;
    if (buttons_w) {
        hit->buttons_x = x, hit->buttons_w = 3 * BUTTON_W;
        put(comp, row, x, BUTTON_W, " \xe2\x97\x80\xe2\x97\x80 ", &ST_BUTTON);
        put(comp, row, x + BUTTON_W, BUTTON_W, bar->playing ? " || " : " \xe2\x96\xb6  ", &ST_BUTTON);
        put(comp, row, x + 2 * BUTTON_W, BUTTON_W, " \xe2\x96\xb6\xe2\x96\xb6 ", &ST_BUTTON);
        x += buttons_w;
    }
    if (speed_w) {
        put(comp, row, x, SPEED_W, speed, state);
        x += speed_w;
    }
    if (time_w) {
        hit->time_x = x, hit->time_w = time_w - 1;
        comp_fill(comp, row, x, time_w - 1, &ST_CODE);
        put(comp, row, x, time_w - 1, code, &ST_CODE);
        x += time_w;
    }
    if (run_w) {
        put(comp, row, x, run_w - 1, run, &ST_DIM);
        x += run_w;
    }
    /* While the clip to export is chosen, a press on the bar drags the
     * nearer end (recording_player_press). */
    hit->bar_x = x, hit->bar_w = col + width - x;
    double total = bar->total_ns ? (double)bar->total_ns : 1.0;
    double from = bar->range ? (double)bar->from_ns / total : 0.0;
    double to = bar->range ? (double)bar->to_ns / total : bar->total_ns ? (double)bar->done_ns / total : 1.0;
    double eighth = hit->bar_w > 0 ? 1.0 / (8.0 * hit->bar_w) : 0;
    if (bar->range && to - from < eighth) { /* Start on End: an eighth, to show where */
        to = from + eighth;
        if (to > 1.0) from = 1.0 - eighth, to = 1.0;
    }
    if (hit->bar_w > 0) {
        if (bar->search_active && !bar->range)
            draw_search_matches(comp, row, hit->bar_x, hit->bar_w, bar, state);
        else
            draw_progress(comp, row, hit->bar_x, hit->bar_w, from, to, state);
    }
}

enum play_bar_part play_bar_part_at(const struct play_bar_hit *hit, int col) {
    if (hit->buttons_w && col >= hit->buttons_x && col < hit->buttons_x + hit->buttons_w) {
        int which = (col - hit->buttons_x) / BUTTON_W;
        return which == 0 ? PLAY_BAR_REWIND : which == 1 ? PLAY_BAR_TOGGLE : PLAY_BAR_FORWARD;
    }
    if (hit->tools_w && col > hit->tools_x && col < hit->tools_x + hit->tools_w) {
        int x = col - hit->tools_x;
        return x < 6 ? PLAY_BAR_JOG : x == 6 ? PLAY_BAR_NONE : PLAY_BAR_SEARCH;
    }
    if (hit->time_w && col >= hit->time_x && col < hit->time_x + hit->time_w) return PLAY_BAR_TIME;
    if (hit->bar_w > 0 && col >= hit->bar_x && col < hit->bar_x + hit->bar_w) return PLAY_BAR_SEEK;
    return PLAY_BAR_NONE;
}

uint64_t play_bar_block(const struct play_bar_hit *hit, uint64_t span) {
    uint64_t block = span / (hit->bar_w > 1 ? (uint64_t)(hit->bar_w - 1) : 100);
    return block ? block : 1;
}

double play_bar_fraction(const struct play_bar_hit *hit, int col) {
    int last = hit->bar_w - 1, x = col - hit->bar_x;
    if (last < 1 || x >= last) return 1.0;
    return x <= 0 ? 0.0 : (double)x / (double)last;
}

/* Overlay the thumb at the right edge without changing the recorded grid. */
void play_scrollbar(struct compositor *comp, int row, int col, int height, uint64_t count, uint64_t up) {
    if (height <= 0 || !count || up > count) return;
    int size = (int)((double)height * height / ((double)count + height));
    if (size < 1) size = 1;
    int start = (int)lround((double)(height - size) * (double)(count - up) / (double)count);
    for (int i = 0; i < size; i++) comp_scroll_thumb(comp, row + start + i, col);
}

static const uint16_t idle_stops[] = {1, 2, 4, 8, 16, 32, 64, 128, 240, 0};
static int idle_position(const struct play_jog *j) {
    for (int i = 0; i < 9; i++) if (idle_stops[i] == j->idle_beats) return i;
    return 9;
}

bool play_jog_key(struct play_jog *j, unsigned char key) {
    if (j->open && (key == '-' || key == '+' || key == '=')) {
        int next = idle_position(j) + (key == '-' ? -1 : 1);
        if (next >= 0 && next <= 9) j->idle_beats = idle_stops[next];
        return true;
    }
    if (key != 'j' && !(key == 27 && j->open)) return false;
    *j = (struct play_jog){.open = !j->open, .idle_beats = j->idle_beats};
    return true;
}

static void draw_idle(const struct play_jog *j, struct compositor *comp) {
    int y = j->top - 1, thumb = idle_position(j) * 2;
    char label[32] = " IdleSkip Off";
    if (j->idle_beats && j->idle_beats < 16)
        snprintf(label, sizeof(label), " IdleSkip 1/%ds", 16 / j->idle_beats);
    else if (j->idle_beats) snprintf(label, sizeof(label), " IdleSkip %ds", j->idle_beats / 16);
    comp_fill(comp, y, j->left, VCR_WIDTH, &ST_BAR);
    put(comp, y, j->left, 17, label, &ST_CODE);
    for (int i = 0; i <= 18; i++)
        comp_put(comp, y, j->right - 18 + i, i == thumb ? 0x25c6 : i % 2 ? 0x2500 : 0x253c,
                 i == thumb ? &ST_STOP : &ST_BAR);
}

void play_jog_draw(struct play_jog *j, struct compositor *comp, int bottom, int col, int rows, int cols, const vcr_transport *t) {
    if (!j->open) return;
    j->visible = rows >= 4 && cols >= VCR_WIDTH;
    j->idle_visible = j->visible && rows >= 5;
    if (!j->idle_visible) j->idle_drag = false;
    if (!j->visible) {
        j->sliding = false;
        j->left = col;
        if (rows >= 2) put(comp, bottom - 1, col, cols, "Jog needs 37 columns", &ST_CODE);
        return;
    }
    j->right = col + cols - 1;
    j->left = j->right + 1 - VCR_WIDTH;
    j->top = bottom - 3;
    if (j->idle_visible) draw_idle(j, comp);
    int mid = j->left + VCR_RADIUS;
    int thumb = vcr_jog_position(t);
    for (int y = 0; y < 3; y++) comp_fill(comp, j->top + y, j->left, VCR_WIDTH, &ST_BAR);
    put(comp, j->top, j->left, VCR_WIDTH - 3, " Jog     1/128× to 1024×", &ST_CODE);
    put(comp, j->top, j->right - 2, 3, "[x]", &ST_BUTTON);
    int label = j->top + 2;
    put(comp, label, j->left, 5, "1024×", &ST_REV);
    put(comp, label, j->right - 4, 5, "1024×", &ST_FWD);
    put(comp, label, mid - 2, 5, "Pause", &ST_STOP);
    put(comp, label, mid - 9, 2, "1×", &ST_REV);
    put(comp, label, mid + 8, 2, "1×", &ST_FWD);
    for (int x = -VCR_RADIUS; x <= VCR_RADIUS; x++) {
        const struct comp_style *st = x < 0 ? &ST_REV : x > 0 ? &ST_FWD : &ST_STOP;
        bool mark = abs(x) == 8;
        comp_put(comp, j->top + 1, mid + x, x == thumb ? 0x25c6 : x == 0 ? 0x2502 : mark ? 0x253c : 0x2500, st);
    }
}

bool play_jog_mouse(struct play_jog *j, vcr_transport *t, int b, int row, int col, bool release) {
    if (!j->open || !j->visible || (b & 64)) return false;
    if (j->idle_drag || (j->idle_visible && !j->sliding && !release && !(b & 35) &&
                         row == j->top - 1 && col >= j->left && col <= j->right)) {
        int x = (col - (j->right - 18) + 1) / 2;
        j->idle_beats = idle_stops[x < 0 ? 0 : x > 9 ? 9 : x];
        j->idle_drag = !release;
        return true;
    }
    if (!j->sliding) {
        if (release || (b & 35) || row < j->top || row > j->top + 2 || col < j->left || col > j->right)
            return false;
        if (row == j->top) {
            if (col >= j->right - 2) j->open = false;
            return true;
        }
    }
    vcr_jog(t, col - j->left - VCR_RADIUS);
    j->sliding = !release;
    return true;
}
