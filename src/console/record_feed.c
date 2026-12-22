/* Split terminal controls that delimit synchronized redraws. */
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
    if (!r) return false;
    if (r->wire.state == ESCAPE) {
        r->wire.state = c == '[' ? CSI : PLAIN;
        r->wire.len = 0;
        return c == 'c';
    }
    if (r->wire.state == PLAIN) return false;
    if (c >= 0x40 && c <= 0x7e) {
        bool found = false;
        if (r->wire.state == CSI) {
            if (c == 'H' || c == 'f') found = true;
            else if (c == 'h' || c == 'l') found = private_mode(r->wire.args, r->wire.len);
            else if (c == 'J' &&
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

/* A CSI can cross PTY reads. Inspect the accumulated parameters. */
static bool alternate_screen(const char *arg, size_t len) {
    if (!len || arg[0] != '?') return false;
    for (size_t i = 1; i < len;) {
        unsigned mode = 0;
        while (i < len && isdigit((unsigned char)arg[i])) {
            if (mode <= 1049) mode = mode * 10 + (unsigned)(arg[i] - '0');
            i++;
        }
        if (mode == 47 || mode == 1047 || mode == 1049) return true;
        if (i < len && arg[i++] != ';') return false;
    }
    return false;
}

static bool replaces_screen(const struct backmux_screen *screen, const char *part, size_t len) {
    unsigned mode = 0;
    for (size_t i = 0; i < len; i++) {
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
    feed(context, part, len);
    (void)channel;
    backmux_recorder_read(rp, screen);
}

void backmux_recorder_output(struct backmux_recorder **rp, struct backmux_screen *screen,
                          void (*feed)(void *, const char *, size_t), void *context,
                          unsigned channel, const char *buf, size_t len) {
    size_t consumed = 0, start = 0;
    if (*rp) {
        for (size_t i = 0; i < len && *rp; i++) {
            struct backmux_recorder *r = *rp;
            unsigned char c = (unsigned char)buf[i];
            if (c == 0x1b) {
                r->wire.state = ESCAPE;
                start = i;
            } else if (boundary(r, c)) {
                apply(rp, screen, feed, context, channel, buf + consumed, start - consumed);
                if (*rp) {
                    if (c == 'c') r->fixed = r->hybrid = false;
                    bool home = (c == 'H' || c == 'f') && (r->wire.len == 0 ||
                                 (r->wire.len == 3 && memcmp(r->wire.args, "1;1", 3) == 0));
                    bool alt = alternate_screen(r->wire.args, r->wire.len);
                    if (c == 'c' || (alt && c == 'l')) {
                        record_moves_leave(r);
                        record_moves_hold(r, record_now(r), true);
                    }
                    if ((alt && c == 'h') ||
                        (c == 'J' && replaces_screen(screen, r->wire.args, r->wire.len))) {
                        if (c == 'J' && r->home && !r->hybrid && !r->agent) r->fixed = true;
                        record_moves_reset_inherited(r);
                        record_moves_clear(r);
                    }
                    r->home = home;
                }
                apply(rp, screen, feed, context, channel, buf + start, i + 1 - start);
                if (*rp && (c == 'c' || (c == 'l' && alternate_screen(r->wire.args, r->wire.len))))
                    record_moves_hold(r, record_now(r), false);
                if (*rp && r->wire.len) {
                    if (c == 'J' && r->wire.len == 1 && r->wire.args[0] == '3')
                        record_moves_discard(r);
                    if ((c == 'h' || c == 'l') && r->wire.args[0] == '?') {
                        unsigned v = 0;
                        for (unsigned j = 1; j <= r->wire.len; j++) {
                            if (j == r->wire.len || r->wire.args[j] == ';') {
                                if (v == 2026) {
                                    if (c == 'h' && !r->moves_held_until_ns) r->sync_deltas = true;
                                    record_moves_hold(r, record_now(r), c == 'h');
                                }
                                v = 0;
                            } else if (isdigit((unsigned char)r->wire.args[j]) && v <= 2026) {
                                v = v * 10 + (unsigned)(r->wire.args[j] - '0');
                            }
                        }
                    }
                }
                consumed = start = i + 1;
            } else if (*rp && r->wire.state == PLAIN && c >= 32) r->home = false;
        }
    }
    apply(rp, screen, feed, context, channel, buf + consumed, len - consumed);
}
