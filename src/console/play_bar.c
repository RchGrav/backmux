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
    if (hit->bar_w > 0) draw_progress(comp, row, hit->bar_x, hit->bar_w, from, to, state);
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

bool play_jog_key(struct play_jog *j, unsigned char key) {
    if (key != 'j' && !(key == 27 && j->open)) return false;
    *j = (struct play_jog){.open = !j->open, .width = j->width};
    return true;
}

/* An odd number of columns gives the stop a unique position. Keep the
 * right edge fixed while the left handle changes the resolution. */
void play_jog_draw(struct play_jog *j, struct compositor *comp, int bottom, int col, int rows, int cols, const vcr_transport *t) {
    if (!j->open) return;
    if (rows < 4 || cols < 23) {
        j->open = false;
        return;
    }
    /* Each half has a real-time tick midway between the two limits. */
    j->limit = (cols - 3) / 4 * 4 + 3;
    if (!j->width) j->width = 51;
    int width = j->width < j->limit ? j->width : j->limit;
    j->right = col + cols - 1;
    j->left = j->right + 1 - width;
    j->top = bottom - 3;
    int mid = j->left + width / 2, radius = width / 2;
    int thumb = vcr_jog_position(t, radius);
    for (int y = 0; y < 3; y++) comp_fill(comp, j->top + y, j->left, width, &ST_BAR);
    put(comp, j->top, j->left, 3, " ↔ ", &ST_BUTTON);
    put(comp, j->top, j->left + 3, width - 6, width >= 47 ? " Jog   Drag ↔ to resize   .001× to 1000×" : " Jog", &ST_CODE);
    put(comp, j->top, j->right - 2, 3, "[x]", &ST_BUTTON);
    int label = j->top + 2;
    put(comp, label, j->left, 5, "1000×", &ST_REV);
    put(comp, label, j->right - 4, 5, "1000×", &ST_FWD);
    put(comp, label, mid - 2, 5, "Pause", &ST_STOP);
    if (width >= 39) {
        put(comp, label, mid - 10, 7, "Reverse", &ST_REV);
        put(comp, label, mid + 4, 7, "Forward", &ST_FWD);
    }
    if (width >= 51) {
        put(comp, label, mid - (radius + 1) / 2 - 1, 2, "1×", &ST_REV);
        put(comp, label, mid + (radius + 1) / 2, 2, "1×", &ST_FWD);
    }
    for (int x = -radius; x <= radius; x++) {
        const struct comp_style *st = x < 0 ? &ST_REV : x > 0 ? &ST_FWD : &ST_STOP;
        bool mark = abs(x) == (radius + 1) / 2;
        comp_put(comp, j->top + 1, mid + x, x == thumb ? 0x25c6 : x == 0 ? 0x2502 : mark ? 0x253c : 0x2500, st);
    }
}

bool play_jog_mouse(struct play_jog *j, vcr_transport *t, int b, int row, int col, bool release) {
    if (!j->open || !j->limit || (b & 64)) return false;
    if (!j->resizing && !j->sliding) {
        if (release || (b & 35) || row < j->top || row > j->top + 2 || col < j->left || col > j->right)
            return false;
        if (row == j->top) {
            if (col >= j->right - 2) j->open = false;
            else if (col < j->left + 3) {
                j->resizing = true;
                j->grip = col - j->left;
            }
            return true;
        }
        j->sliding = true;
    }
    if (j->resizing) {
        int width = (j->right - col + j->grip) / 4 * 4 + 3;
        j->width = width < 23 ? 23 : width > j->limit ? j->limit : width;
    } else {
        int radius = (j->right - j->left) / 2;
        int offset = col - j->left - radius;
        if (row == j->top + 2 && abs(offset) <= 2) offset = 0;
        vcr_jog(t, offset, radius);
    }
    if (release) j->sliding = j->resizing = false;
    return true;
}
