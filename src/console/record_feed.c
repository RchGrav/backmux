/* Feed screen and line models in the same order. Recording boundaries need
 * a separate update when several terminal modes change in one read. */
#include "record_internal.h"

enum parse_state { PLAIN, ESCAPE, CSI, CSI_TOO_LONG };

static bool private_mode(const char *arg, size_t len) {
    if (!len || *arg != '?') return false;
    const char *end = arg + len;
    for (const char *p = arg + 1; p < end;) {
        unsigned mode = 0;
        while (p < end && isdigit((unsigned char)*p)) {
            if (mode <= 2026) mode = mode * 10 + (unsigned)(*p - '0');
            p++;
        }
        if (mode == 25 || mode == 47 || mode == 1000 || mode == 1002 || mode == 1003 ||
             mode == 1047 || mode == 1049 || mode == 2026) return true;
        if (p == end || *p++ != ';') return false;
    }
    return false;
}

static bool boundary(struct backmux_recorder *r, unsigned char c) {
    if (r->wire.state == ESCAPE) {
        r->wire.state = c == '[' ? CSI : PLAIN;
        r->wire.len = 0;
        return c == 'c';
    }
    if (r->wire.state == PLAIN) return false;
    if (c >= 0x40 && c <= 0x7e) {
        bool found = false;
        if (r->wire.state == CSI) {
            if (c == 'h' || c == 'l') found = private_mode(r->wire.args, r->wire.len);
            else if ((c == 'J' || (r->text.active && strchr("HfABdr", c))) &&
                     (!r->wire.len || r->wire.args[0] != '?'))
                found = true;
        }
        r->wire.state = PLAIN;
        return found;
    }
    if (c == 0x18 || c == 0x1a) r->wire.state = PLAIN;
    else if (r->wire.len >= sizeof(r->wire.args)) r->wire.state = CSI_TOO_LONG;
    else r->wire.args[r->wire.len++] = (char)c;
    return false;
}

/* Whether `part`, one escape sequence, takes (`final` 'h') or leaves ('l')
 * the alternate screen: CSI ? 47, 1047 or 1049. */
static bool alternate_screen(const char *part, size_t len, char final) {
    if (len < 5 || part[0] != 0x1b || part[1] != '[' || part[2] != '?' || part[len - 1] != final) return false;
    for (size_t i = 3; i < len - 1;) {
        unsigned mode = 0;
        while (i < len - 1 && isdigit((unsigned char)part[i])) {
            if (mode <= 1049) mode = mode * 10 + (unsigned)(part[i] - '0');
            i++;
        }
        if (mode == 47 || mode == 1047 || mode == 1049) return true;
        i++; /* the ';' */
    }
    return false;
}

/* Whether `part`, one escape sequence, ends a screen: it leaves the
 * alternate screen or resets the terminal (ESC c). record_text.c returns
 * to lines of text on either. */
static bool leaves_screen(const char *part, size_t len) {
    return (len == 2 && part[0] == 0x1b && part[1] == 'c') || alternate_screen(part, len, 'l');
}

/* Whether `part`, one escape sequence, replaces the whole screen at once:
 * it erases all of it (CSI 2 J, CSI J from the first cell, or CSI 1 J from
 * the last), or takes the alternate screen. `screen` is as the sequences
 * before it left it. */
static bool replaces_screen(const struct backmux_screen *screen, const char *part, size_t len) {
    if (alternate_screen(part, len, 'h')) return true;
    if (len < 3 || part[0] != 0x1b || part[1] != '[' || part[len - 1] != 'J') return false;
    unsigned mode = 0;
    for (size_t i = 2; i < len - 1; i++) {
        if (!isdigit((unsigned char)part[i]) || mode > 9) return false;
        mode = mode * 10 + (unsigned)(part[i] - '0');
    }
    if (mode == 2) return true;
    int rows = 0, cols = 0, row = 0, col = 0;
    backmux_screen_size(screen, &rows, &cols);
    backmux_screen_cursor(screen, &row, &col);
    return (mode == 0 && row == 0 && col == 0) || (mode == 1 && row == rows - 1 && col >= cols - 1);
}

static void apply(struct backmux_recorder **rp, struct backmux_screen *screen,
                  void (*feed)(void *, const char *, size_t), void *context,
                  unsigned channel, const char *part, size_t len) {
    if (!len) return;
    /* The screen's last state is recorded before the terminal restores the
     * primary screen: that restore is the lines of text coming back, and
     * they are recorded as lines. */
    if (*rp && leaves_screen(part, len)) record_moves_leave(*rp);
    /* A clear and the drawing after it are recorded as one change: see
     * record_moves_clear. */
    if (*rp && replaces_screen(screen, part, len)) {
        record_moves_reset_inherited(*rp);
        record_moves_clear(*rp);
    }
    feed(context, part, len);
    backmux_recorder_feed(rp, channel, part, len);
    backmux_recorder_read(rp, screen);
}

void backmux_recorder_output(struct backmux_recorder **rp, struct backmux_screen *screen,
                          void (*feed)(void *, const char *, size_t), void *context,
                          unsigned channel, const char *buf, size_t len) {
    size_t consumed = 0, start = 0;
    if (*rp && (*rp)->pty) {
        for (size_t i = 0; i < len && *rp; i++) {
            struct backmux_recorder *r = *rp;
            unsigned char c = (unsigned char)buf[i];
            if (c == 0x1b) {
                r->wire.state = ESCAPE;
                start = i;
            } else if (boundary(r, c)) {
                apply(rp, screen, feed, context, channel, buf + consumed, start - consumed);
                apply(rp, screen, feed, context, channel, buf + start, i + 1 - start);
                consumed = start = i + 1;
            }
        }
    }
    apply(rp, screen, feed, context, channel, buf + consumed, len - consumed);
}
