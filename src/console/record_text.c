/* Logical lines come from the terminal stream before reflow. The screen
 * journal records spatial changes independently of line layout. */
#include "record_internal.h"
#include <limits.h>

#define COMMIT_NS TH_SECOND_NS
#define COMMIT_LINES 4096u

static bool logical(const struct text_rec *t) {
    return t->active && !t->alternate && !t->spatial && !t->failed;
}

/* Keep the unchanged suffix in the archive. A one-cell overwrite can
 * precede thousands of glyphs, including wide and styled text. */
static void changed(struct text_rec *t, size_t at, size_t end) {
    size_t suffix = t->len - end;
    if (t->dirty == SIZE_MAX || suffix < t->suffix) t->suffix = suffix;
    if (at < t->dirty) t->dirty = at;
}

static uint64_t cursor_glyph(const struct text_rec *t) {
    if (t->source != TH_SOURCE_PTY) return t->cursor;
    struct backmux_screen_modes modes;
    backmux_screen_modes(t->recorder->screen, &modes);
    return modes.cursor_visible ? t->cursor : TH_NO_CURSOR;
}

static int flush_line(struct text_rec *t, th_line_ending ending) {
    if (!t->line) {
        if (!t->len && ending == TH_ENDING_OPEN) return 0;
        if (th_begin_line(t->writer, t->now, t->source, &t->line) != TH_OK) return -1;
        t->recorder->lines_since_commit++;
    }
    uint64_t cursor = cursor_glyph(t);
    if (t->dirty != SIZE_MAX || cursor != t->stored_cursor) {
        size_t start = t->dirty == SIZE_MAX ? t->len : t->dirty;
        size_t suffix = t->dirty == SIZE_MAX ? 0 : t->suffix;
        size_t count = t->len - start - suffix;
        for (size_t i = 0; i < count; i++) {
            const struct text_glyph *g = &t->glyphs[start + i];
            t->edit[i] = (th_glyph){.utf8 = g->utf8, .utf8_len = g->len, .display_width = g->width, .style = g->style};
        }
        struct backmux_recorder *r = t->recorder;
        if (!r->theme_id && th_register_theme(r->w, &r->initial_theme, &r->theme_id) != TH_OK) return -1;
        th_text_edit edit = {.start_glyph = start, .removed_glyphs = t->stored - start - suffix,
                             .inserted_glyphs = count ? t->edit : NULL, .inserted_count = count,
                             .theme_id = r->theme_id, .cursor_glyph = cursor};
        if (th_edit_line(t->writer, t->now, t->line, &edit) != TH_OK) return -1;
        t->dirty = SIZE_MAX;
        t->stored = t->len;
        t->stored_cursor = cursor;
    }
    t->written_lo = SIZE_MAX;
    t->written_hi = 0;
    if (ending != TH_ENDING_OPEN) {
        if (th_end_line(t->writer, t->now, t->line, ending) != TH_OK) return -1;
        t->line = 0;
        t->len = t->stored = t->cursor = t->stored_cursor = 0;
    }
    if (!t->recorder->dirty_since) t->recorder->dirty_since = t->now;
    t->recorder->lines_ns = t->now;
    return 0;
}

/* Each version holds one run of adjacent writes. A new run can start
 * anywhere, including before a previous write that it leaves intact. */
static void keep_written(struct text_rec *t) {
    if (t->written_lo >= t->written_hi) return;
    /* In one read every version has the read's time: libth keeps this one
     * apart from the next instead of folding the two (th_keep_line). */
    if (flush_line(t, TH_ENDING_OPEN) != 0 || (t->line && th_keep_line(t->writer, t->line) != TH_OK)) t->failed = true;
}

static void mark_written(struct text_rec *t, size_t from, size_t to) {
    if (from < t->written_lo) t->written_lo = from;
    if (to > t->written_hi) t->written_hi = to;
}

static bool reserve(struct text_rec *t) {
    if (t->len < t->cap) return true;
    if (t->cap > SIZE_MAX / sizeof(*t->edit) / 2) return false;
    size_t cap = t->cap ? t->cap * 2 : 128;
    struct text_glyph *glyphs = realloc(t->glyphs, cap * sizeof(*glyphs));
    if (!glyphs) return false;
    t->glyphs = glyphs;
    th_glyph *edit = realloc(t->edit, cap * sizeof(*edit));
    if (!edit) return false;
    t->edit = edit;
    t->cap = cap;
    return true;
}

static bool same_color(th_color a, th_color b) {
    return a.kind == b.kind && a.value == b.value;
}

static bool same_style(th_style a, th_style b) {
    return a.flags == b.flags && a.underline == b.underline && a.hyperlink_id == b.hyperlink_id &&
           same_color(a.fg, b.fg) && same_color(a.bg, b.bg) && same_color(a.underline_color, b.underline_color);
}

static void put(struct text_rec *t, uint32_t cp) {
    if (!logical(t)) return;
    int width = backmux_char_width(cp);
    if (width < 0 || width > 2) {
        cp = 0xfffd;
        width = 1;
    }
    struct text_glyph next = {.width = (uint8_t)width, .style = t->style};
    next.len = (uint8_t)backmux_utf8_encode(cp, next.utf8, sizeof(next.utf8));
    if (width > 0 && t->cursor < t->len) {
        const struct text_glyph *old = &t->glyphs[t->cursor];
        if (old->width == next.width && old->len == next.len && !memcmp(old->utf8, next.utf8, next.len) &&
            same_style(old->style, next.style)) {
            t->cursor++;
            return;
        }
    }
    if (t->cursor != t->written_hi) keep_written(t);
    if (t->failed) return;
    if (width == 0 && t->cursor < t->len) {
        keep_written(t); /* the glyphs after it move */
        if (!reserve(t)) { t->failed = true; return; }
        memmove(&t->glyphs[t->cursor + 1], &t->glyphs[t->cursor], (t->len - t->cursor) * sizeof(*t->glyphs));
        t->len++;
        mark_written(t, t->cursor, t->len);
    } else if (t->cursor == t->len) {
        if (!reserve(t)) { t->failed = true; return; }
        t->len++;
    }
    t->glyphs[t->cursor] = next;
    mark_written(t, t->cursor, t->cursor + 1);
    changed(t, t->cursor, t->cursor + 1);
    t->cursor++;
}

static void utf8_byte(struct text_rec *t, unsigned char ch) {
    if (t->utf8_left) {
        if ((ch & 0xc0) == 0x80) {
            t->utf8 = (t->utf8 << 6) | (ch & 0x3f);
            if (--t->utf8_left == 0) {
                static const uint32_t min[] = {0, 0, 0x80, 0x800, 0x10000};
                put(t, t->utf8 < min[t->utf8_len] ? 0xfffd : t->utf8);
            }
            return;
        }
        put(t, 0xfffd);
        t->utf8_left = 0;
    }
    if (ch < 0x80) put(t, ch);
    else if (ch >= 0xc2 && ch <= 0xf4) {
        t->utf8_len = ch < 0xe0 ? 2 : ch < 0xf0 ? 3 : 4;
        t->utf8_left = t->utf8_len - 1;
        t->utf8 = ch & (0x7f >> t->utf8_len);
    } else put(t, 0xfffd);
}

static int parse_text(const char *bytes, size_t n, void *ctx) {
    struct text_rec *t = ctx;
    size_t i = 0;
    for (; i < n && i < INT_MAX; i++) {
        unsigned char ch = (unsigned char)bytes[i];
        if (ch < 0x20 || ch == 0x7f) break;
        utf8_byte(t, ch);
    }
    return (int)i;
}

static void finish_utf8(struct text_rec *t) {
    if (t->utf8_left) put(t, 0xfffd);
    t->utf8_left = 0;
}

static int parse_control(unsigned char ch, void *ctx) {
    struct text_rec *t = ctx;
    finish_utf8(t);
    if (!logical(t)) return 1;
    switch (ch) {
    case '\n':
    case '\v':
    case '\f':
        if (flush_line(t, TH_ENDING_HARD_LF) != 0) t->failed = true;
        break;
    case '\r':
        t->cursor = 0;
        break;
    case '\b':
        while (t->cursor && !t->glyphs[--t->cursor].width) {}
        break;
    case '\t': {
        size_t columns = 0;
        for (size_t i = 0; i < t->cursor; i++) columns += t->glyphs[i].width;
        for (size_t i = 0; i < 8 - columns % 8; i++) put(t, ' ');
        break;
    }
    }
    return 1;
}

static void enter_spatial(struct text_rec *t) {
    if (!t->failed && record_change_mode(t->recorder, true, t->now) != 0) t->failed = true;
    t->spatial = true;
}

static int parse_escape(const char *bytes, size_t n, void *ctx) {
    struct text_rec *t = ctx;
    finish_utf8(t);
    if (n == 1 && bytes[0] == 'c') {
        if (t->source == TH_SOURCE_PTY) {
            record_moves_hold(t->recorder, t->now, false);
            t->alternate = t->spatial = false;
            if (!t->failed && record_change_mode(t->recorder, false, t->now) != 0) t->failed = true;
        }
        memset(&t->style, 0, sizeof(t->style));
    } else if (n == 1 && (bytes[0] == 'D' || bytes[0] == 'E')) {
        parse_control('\n', ctx);
    }
    return 1;
}

static int parse_csi(const char *leader, const long args[], int n, const char *intermed, char cmd, void *ctx) {
    struct text_rec *t = ctx;
    finish_utf8(t);
    if (t->source == TH_SOURCE_PTY && !intermed && leader && !strcmp(leader, "?") && (cmd == 'h' || cmd == 'l')) {
        for (int i = 0; i < n; i++) {
            if (cmd == 'h' && (args[i] == 1000 || args[i] == 1002 || args[i] == 1003))
                enter_spatial(t);
            if (args[i] == 2026) record_moves_hold(t->recorder, t->now, cmd == 'h');
            if (args[i] != 47 && args[i] != 1047 && args[i] != 1049) continue;
            if (cmd == 'h') enter_spatial(t);
            else {
                t->spatial = false;
                if (!t->failed && record_change_mode(t->recorder, false, t->now) != 0) t->failed = true;
            }
            t->alternate = cmd == 'h';
        }
        return 1;
    }
    if (leader || intermed) return 1;
    /* Erasing saved lines discards history. Erasing the visible screen
     * alone also occurs during redraws and leaves scrollback intact. */
    if (t->source == TH_SOURCE_PTY && cmd == 'J' && n == 1 && args[0] == 3) {
        enter_spatial(t);
        record_moves_discard(t->recorder);
        return 1;
    }
    if (cmd == 'm') {
        record_sgr(&t->style, args, n);
        return 1;
    }
    if (t->source == TH_SOURCE_PTY && (cmd == 'H' || cmd == 'f' || cmd == 'J' || cmd == 'A' ||
                                       cmd == 'B' || cmd == 'd' || cmd == 'r')) {
        enter_spatial(t);
        return 1;
    }
    if (!logical(t)) return 1;
    size_t arg = n > 0 ? (size_t)CSI_ARG_COUNT(args[0]) : 1;
    switch (cmd) {
    case 'K':
        if (n > 0 && args[0] == 2) t->cursor = 0;
        if (!n || CSI_ARG_OR(args[0], 0) != 1) {
            keep_written(t);
            t->len = t->cursor;
            changed(t, t->cursor, t->cursor);
        }
        break;
    case 'D':
        t->cursor -= arg < t->cursor ? arg : t->cursor;
        break;
    case 'C':
        t->cursor += arg < t->len - t->cursor ? arg : t->len - t->cursor;
        break;
    case 'G':
        t->cursor = arg - 1 < t->len ? arg - 1 : t->len;
        break;
    case 'P': {
        size_t count = arg < t->len - t->cursor ? arg : t->len - t->cursor;
        if (count) {
            keep_written(t); /* the glyphs after them move */
            memmove(&t->glyphs[t->cursor], &t->glyphs[t->cursor + count], (t->len - t->cursor - count) * sizeof(*t->glyphs));
            t->len -= count;
            changed(t, t->cursor, t->cursor);
        }
        break;
    }
    }
    return 1;
}

static const VTermParserCallbacks parser = {
    .text = parse_text, .control = parse_control, .escape = parse_escape, .csi = parse_csi,
};

static int text_init(struct backmux_recorder *r, struct text_rec *t, th_line_source source) {
    t->parser = vterm_new(1, 1);
    if (!t->parser) return -1;
    vterm_set_utf8(t->parser, 1);
    vterm_parser_set_callbacks(t->parser, &parser, t);
    t->recorder = r;
    t->writer = r->w;
    t->source = source;
    t->dirty = SIZE_MAX;
    t->written_lo = SIZE_MAX;
    return 0;
}

int text_start(struct backmux_recorder *r, uint64_t now) {
    if (!r->text.parser) {
        /* Preserve the original palette even if the terminal changes it.
         * A screen-only run needs no theme in the line archive. */
        th_theme *theme = &r->initial_theme;
        th_line_source source = r->pty ? TH_SOURCE_PTY : r->split_output ? TH_SOURCE_STDOUT : TH_SOURCE_MERGED;
        backmux_screen_palette(r->screen, theme->fg_rgb, theme->bg_rgb, (uint8_t(*)[3])theme->palette_rgb);
        memcpy(theme->cursor_rgb, theme->fg_rgb, 3);
        if (text_init(r, &r->text, source) != 0 ||
            (r->split_output && text_init(r, &r->stderr_text, TH_SOURCE_STDERR) != 0)) return -1;
    }
    if (th_begin_logical_span(r->w, now, NULL) != TH_OK) return -1;
    r->lines_ns = now;
    r->text.active = true;
    r->stderr_text.active = r->split_output;
    return 0;
}

int text_feed(struct backmux_recorder *r, unsigned channel, uint64_t now, const char *data, size_t len) {
    struct text_rec *t = channel == BACKMUX_OUTPUT_STDERR ? &r->stderr_text : &r->text;
    t->now = now;
    if (t->parser && len) vterm_input_write(t->parser, data, len);
    if (logical(t) && (t->dirty != SIZE_MAX || cursor_glyph(t) != t->stored_cursor) && flush_line(t, TH_ENDING_OPEN) != 0)
        t->failed = true;
    if (t->active && r->lines_since_commit >= COMMIT_LINES && text_tick(r, now, 0) < 0) t->failed = true;
    return t->failed ? -1 : 0;
}

static int text_end(struct text_rec *t, uint64_t now, th_line_ending ending) {
    if (!t->active) return 0;
    t->now = now;
    finish_utf8(t);
    if (t->failed || ((t->line || t->len) && flush_line(t, ending) != 0)) return -1;
    t->active = false;
    return 0;
}

int text_stop(struct backmux_recorder *r, uint64_t now, th_line_ending ending) {
    if (text_end(&r->text, now, ending) != 0 || text_end(&r->stderr_text, now, ending) != 0) return -1;
    r->dirty_since = 0;
    r->lines_since_commit = 0;
    return th_end_span(r->w, now) == TH_OK ? 0 : -1;
}

int64_t text_tick(struct backmux_recorder *r, uint64_t now, int64_t timeout_ms) {
    if (!r->text.active || !r->dirty_since) return timeout_ms;
    uint64_t at = r->dirty_since + COMMIT_NS;
    if (now >= at || r->lines_since_commit >= COMMIT_LINES) {
        if (th_commit(r->w) != TH_OK) return -1;
        r->dirty_since = 0;
        r->lines_since_commit = 0;
        return timeout_ms;
    }
    int64_t due = (int64_t)((at - now) / 1000000ULL) + 1;
    return due < timeout_ms ? due : timeout_ms;
}

void text_free(struct text_rec *t) {
    if (t->parser) vterm_free(t->parser);
    free(t->glyphs);
    free(t->edit);
}
