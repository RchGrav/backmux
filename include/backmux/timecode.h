/* backmux/timecode.h - what a playback screen shows of the playhead: the
 * timecode, the rate, and the large digits.
 *
 * Shared by the two players: the log viewer (src/viewer/clock.c) and the
 * workspace's playback of a pane's recording (src/console/mux_play.c). Why a
 * header of its own: both draw the same numbers, on different surfaces (the
 * viewer writes escape sequences, the workspace writes cells), so what is
 * shared is the text and the shapes, not the drawing.
 *
 * The timecode is HH:MM:SS:FF at 60 frames a second. Why frames: stepping
 * in slow motion, two moments inside one second need different names, and
 * whole seconds cannot give them. The large digits are an overlay, off
 * until asked for: they read at a glance, and they cover part of the page. */
#pragma once
#ifndef BACKMUX_TIMECODE_H
#define BACKMUX_TIMECODE_H

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

/* The timecode counts 60 frames a second, and while playback is moving the
 * screen is brought up to date that often. */
#define BACKMUX_TIMECODE_FPS 60

/* HH:MM:SS:FF, with FF counting BACKMUX_TIMECODE_FPS frames a second. Hours go
 * to three digits before they wrap, which is 41 days. */
static inline void backmux_timecode(uint64_t us, char out[16]) {
    uint64_t s = us / 1000000ULL;
    unsigned frame = (unsigned)((us % 1000000ULL) * BACKMUX_TIMECODE_FPS / 1000000ULL);
    unsigned h = (unsigned)(s / 3600 % 1000), m = (unsigned)(s / 60 % 60), sec = (unsigned)(s % 60);
    snprintf(out, 16, "%02u:%02u:%02u:%02u", h, m, sec, frame % BACKMUX_TIMECODE_FPS);
}

/* The rate in three digits that matter: 256, 13.8, 2.33, .638. */
static inline void backmux_rate_text(double v, char out[8]) {
    char num[32];
    if (v >= 99.95) snprintf(num, sizeof(num), "%.0f", v);
    else if (v >= 9.995) snprintf(num, sizeof(num), "%.1f", v);
    else if (v >= 0.9995) snprintf(num, sizeof(num), "%.2f", v);
    else snprintf(num, sizeof(num), "%.3f", v);
    snprintf(out, 8, "%.6s", num[0] == '0' && num[1] == '.' ? num + 1 : num);
}

/* The large timecode's digits, five rows high; '#' is a filled cell. A
 * stroke is two cells wide and one row high, because a cell is about twice
 * as tall as it is wide: drawn so, the strokes look equally thick. A 1
 * stands in the middle of its cell: against the right edge it left a gap
 * that read as a space. The narrow set is for a screen too small for the
 * wide one. Glyph 10 is the colon. */
#define BACKMUX_BIG_ROWS 5
struct backmux_big_font {
    const char *const (*glyphs)[BACKMUX_BIG_ROWS];
    size_t digit, colon, gap;
};

static const char *const BACKMUX_BIG_WIDE[11][BACKMUX_BIG_ROWS] = {
    {"######", "##  ##", "##  ##", "##  ##", "######"}, {"  ##  ", "  ##  ", "  ##  ", "  ##  ", "  ##  "},
    {"######", "    ##", "######", "##    ", "######"}, {"######", "    ##", "######", "    ##", "######"},
    {"##  ##", "##  ##", "######", "    ##", "    ##"}, {"######", "##    ", "######", "    ##", "######"},
    {"######", "##    ", "######", "##  ##", "######"}, {"######", "    ##", "    ##", "    ##", "    ##"},
    {"######", "##  ##", "######", "##  ##", "######"}, {"######", "##  ##", "######", "    ##", "######"},
    {"  ", "##", "  ", "##", "  "},
};
static const char *const BACKMUX_BIG_NARROW[11][BACKMUX_BIG_ROWS] = {
    {"####", "#  #", "#  #", "#  #", "####"}, {"  # ", "  # ", "  # ", "  # ", "  # "},
    {"####", "   #", "####", "#   ", "####"}, {"####", "   #", "####", "   #", "####"},
    {"#  #", "#  #", "####", "   #", "   #"}, {"####", "#   ", "####", "   #", "####"},
    {"####", "#   ", "####", "#  #", "####"}, {"####", "   #", "   #", "   #", "   #"},
    {"####", "#  #", "####", "#  #", "####"}, {"####", "#  #", "####", "   #", "####"},
    {" ", "#", " ", "#", " "},
};
static const struct backmux_big_font BACKMUX_BIG_FONTS[2] = {{BACKMUX_BIG_WIDE, 6, 2, 2}, {BACKMUX_BIG_NARROW, 4, 1, 1}};

/* How many columns `text` (digits and colons) takes in that font. */
static inline size_t backmux_big_width(const struct backmux_big_font *f, const char *text) {
    size_t w = 0;
    for (const char *c = text; *c; c++) w += (*c == ':' ? f->colon : f->digit) + (c[1] ? f->gap : 0);
    return w;
}

/* The widest font in which `text` fits `width` columns with a margin of two
 * a side, or NULL. */
static inline const struct backmux_big_font *backmux_big_fit(const char *text, size_t width) {
    for (size_t i = 0; i < 2; i++)
        if (backmux_big_width(&BACKMUX_BIG_FONTS[i], text) + 4 <= width) return &BACKMUX_BIG_FONTS[i];
    return NULL;
}

#endif
