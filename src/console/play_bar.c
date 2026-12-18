/* console/play_bar.c - draws the one-row playback bar and maps a column on
 * it to a part. */
#include "play_bar.h"
#include "backmux/console.h"
#include "backmux/timecode.h"
#include "backmux/vcr.h"
#include <math.h>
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

void play_bar_draw(struct compositor *comp, int row, int col, int width, const struct play_bar *bar, struct play_bar_hit *hit) {
    *hit = (struct play_bar_hit){.row = row};
    comp_fill(comp, row, col, width, &ST_BAR);
    if (width < 1) return;
    const struct comp_style *state = !bar->playing ? &ST_STOP : bar->dir < 0 ? &ST_REV : &ST_FWD;
    char speed[32], rate[8], code[20], run[32] = "";
    if (!bar->playing) {
        snprintf(speed, sizeof(speed), "PAUSED");
    } else {
        /* between the slowest speed and .01, a fourth digit tells the steps apart */
        if (bar->speed > VCR_VMIN && bar->speed < 0.01) snprintf(rate, sizeof(rate), "%.4f", bar->speed);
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

    /* What fits, in the order it is given up: the run label, the buttons
     * (their keys still work), the speed, the timecode. The progress bar
     * takes what is left. */
    int time_w = (int)strlen(code) + 1, run_w = run[0] ? (int)strlen(run) + 1 : 0;
    int buttons_w = 3 * BUTTON_W + 1, speed_w = SPEED_W + 1;
    if (width < buttons_w + speed_w + time_w + run_w + BAR_MIN) run_w = 0;
    if (width < buttons_w + speed_w + time_w + BAR_MIN) buttons_w = 0;
    if (width < speed_w + time_w + BAR_MIN) {
        if (bar->pane) time_w = 0;
        else speed_w = 0;
    }
    if (width < time_w + BAR_MIN) time_w = 0;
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
    if (hit->bar_w > 0) draw_progress(comp, row, hit->bar_x, hit->bar_w, from, to, state);
}

enum play_bar_part play_bar_part_at(const struct play_bar_hit *hit, int col) {
    if (hit->buttons_w && col >= hit->buttons_x && col < hit->buttons_x + hit->buttons_w) {
        int which = (col - hit->buttons_x) / BUTTON_W;
        return which == 0 ? PLAY_BAR_REWIND : which == 1 ? PLAY_BAR_TOGGLE : PLAY_BAR_FORWARD;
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
