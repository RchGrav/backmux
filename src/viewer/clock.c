/* The log viewer: the playback screen's transport row and its timecodes.
 *
 * The transport row shows playback direction, speed, playhead position,
 * and recording length. Slash toggles the large timecode over the page. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/log_viewer.h"
#include "backmux/timecode.h"
#include "viewer.h"

/* The timecode and the rate as text: backmux/timecode.h, shared with the
 * workspace's playback of a recording. */
void viewer_timecode(uint64_t us, char out[16]) { backmux_timecode(us, out); }

void viewer_rate_text(double v, char out[8]) { backmux_rate_text(v, out); }

static void put(char *row, size_t cap, size_t *len, const char *s) {
    size_t n = strlen(s);
    if (*len + n < cap) {
        memcpy(row + *len, s, n + 1);
        *len += n;
    }
}

#define TRANSPORT_STATE_COLS 8u
struct transport_track { size_t col, width; bool show_total; };

static struct transport_track transport_track(const struct viewer_state *state, size_t now_len, size_t total_len) {
    size_t width = state->cols ? state->cols : 80;
    size_t fixed = 1 + TRANSPORT_STATE_COLS + 1 + now_len + 1 + 1;
    size_t total_cells = total_len + 1;
    bool show_total = width >= fixed + total_cells + 8;
    size_t used = fixed + (show_total ? total_cells : 0);
    return (struct transport_track){.col = fixed, .width = width > used ? width - used : 0, .show_total = show_total};
}

bool viewer_transport_pointer(struct viewer_state *state, const struct viewer_pointer *pointer) {
    char now[16], total[16];
    viewer_timecode(viewer_playback_elapsed_us(state), now);
    viewer_timecode(viewer_playback_total_us(state), total);
    struct transport_track track = transport_track(state, strlen(now), strlen(total));
    if (state->debug_stats || track.width < 4 || track.width >= 300) {
        state->dragging_playhead = false;
        return false;
    }
    size_t end = track.col + track.width - 1;
    if (!state->dragging_playhead && (pointer->motion || pointer->release || pointer->row + 1 != state->rows ||
                                     pointer->col < track.col || pointer->col > end)) return false;
    size_t col = pointer->col < track.col ? track.col : pointer->col > end ? end : pointer->col;
    viewer_playback_scrub(state, col - track.col, track.width - 1);
    state->dragging_playhead = !pointer->release;
    if (pointer->release && col == end && state->follow) viewer_playback_leave(state, true);
    return true;
}

/* The transport row, exactly as wide as the screen, written where the
 * cursor is. One colour says the state before the number is read: green
 * forward, cyan backward, yellow stopped. */
int viewer_render_transport(const struct viewer_state *state) {
    size_t width = state->cols ? state->cols : 80;
    const vcr_transport *t = &state->vcr;
    const bool tinted = state->colors;
    char what[32], now[16], total[16];
    size_t what_cells;
    const char *tint;
    if (t->mode != VCR_PLAYING) {
        snprintf(what, sizeof(what), "PAUSED");
        what_cells = 6;
        tint = "\033[1;33m";
    } else {
        char rate[8];
        viewer_rate_text(t->v, rate);
        snprintf(what, sizeof(what), "%s %s\xc3\x97", t->dir > 0 ? "\xe2\x96\xb6" : "\xe2\x97\x80", rate); /* U+25B6, U+25C0, U+00D7 */
        what_cells = strlen(rate) + 3;
        tint = t->dir > 0 ? "\033[1;32m" : "\033[1;36m";
    }
    viewer_timecode(viewer_playback_elapsed_us(state), now);
    viewer_timecode(viewer_playback_total_us(state), total);

    /* " what     now ━━━●─── total " - the state has eight cells whatever it
     * says, so the timecode never moves sideways as the rate changes. The
     * bar takes what is left. A narrow screen gives up the total first,
     * then the bar. */
    struct transport_track track = transport_track(state, strlen(now), strlen(total));
    size_t bar = track.width;
    if (width < track.col) return viewer_puts("\033[0m\033[K");

    char row[1024];
    size_t len = 0;
    put(row, sizeof(row), &len, "\033[0m ");
    if (tinted) put(row, sizeof(row), &len, tint);
    put(row, sizeof(row), &len, what);
    if (tinted) put(row, sizeof(row), &len, "\033[0m");
    for (size_t i = what_cells; i < TRANSPORT_STATE_COLS + 1; i++) put(row, sizeof(row), &len, " ");
    if (tinted) put(row, sizeof(row), &len, "\033[1;97m");
    put(row, sizeof(row), &len, now);
    if (tinted) put(row, sizeof(row), &len, "\033[0m");
    put(row, sizeof(row), &len, " ");
    if (bar >= 4 && bar < 300) {
        size_t head = (size_t)(viewer_playback_fraction(state) * (double)(bar - 1) + 0.5);
        if (tinted) put(row, sizeof(row), &len, tint);
        for (size_t i = 0; i < head; i++) put(row, sizeof(row), &len, "\xe2\x94\x81"); /* U+2501, heavy: played */
        if (tinted) put(row, sizeof(row), &len, "\033[0;1;97m");
        put(row, sizeof(row), &len, "\xe2\x97\x8f"); /* U+25CF: the playhead */
        if (tinted) put(row, sizeof(row), &len, "\033[0;2m");
        for (size_t i = head + 1; i < bar; i++) put(row, sizeof(row), &len, "\xe2\x94\x80"); /* U+2500, light: to come */
        if (tinted) put(row, sizeof(row), &len, "\033[0m");
    } else {
        for (size_t i = 0; i < bar; i++) put(row, sizeof(row), &len, " ");
    }
    if (track.show_total) {
        put(row, sizeof(row), &len, " ");
        if (tinted) put(row, sizeof(row), &len, "\033[2m");
        put(row, sizeof(row), &len, total);
        if (tinted) put(row, sizeof(row), &len, "\033[0m");
    }
    put(row, sizeof(row), &len, " ");
    return viewer_write_all(STDOUT_FILENO, row, len);
}

/* Draws the large timecode over the middle of the page, or only the digits
 * that changed since it was last drawn. `whole` draws all of it, on a
 * cleared box, after the page beneath has been redrawn. */
int viewer_render_big_clock(struct viewer_state *state, bool whole) {
    if (!state->big_clock || !viewer_in_playback(state) || state->help_open) {
        memset(state->clock_drawn, 0, sizeof(state->clock_drawn));
        return 0;
    }
    char text[16];
    viewer_timecode(viewer_playback_elapsed_us(state), text);
    size_t width = state->cols ? state->cols : 80;
    size_t top_row = 2 + ((state->filter[0] || state->jump_active) && !state->screen_kind ? 1 : 0); /* under the header */
    size_t body = state->rows > top_row + 1 ? state->rows - top_row - 1 : 0; /* down to the row above the transport row */
    const struct backmux_big_font *f = backmux_big_fit(text, width);
    if (!f || body < 5) return 0; /* no room: the transport row still shows the timecode */
    size_t w = backmux_big_width(f, text);
    size_t margin = body >= 7 ? 1 : 0; /* a clear row above and below, where there is one */
    size_t top = top_row + (body - 5 - 2 * margin) / 2;
    size_t left = (width - w) / 2 + 1; /* 1-based column of the first digit */
    char buf[256];
    if (whole || strlen(state->clock_drawn) != strlen(text)) {
        /* A clear band across the whole page, so no ends of lines are left
         * showing beside the digits. Every digit is then drawn afresh. */
        memset(state->clock_drawn, 0, sizeof(state->clock_drawn));
        for (size_t r = 0; r < 5 + 2 * margin; r++) {
            snprintf(buf, sizeof(buf), "\033[0m\033[%zu;1H\033[2K", top + r);
            if (viewer_puts(buf) != 0) return -1;
        }
    }
    size_t x = left;
    for (size_t i = 0; text[i]; i++) {
        size_t gw = text[i] == ':' ? f->colon : f->digit;
        if (state->clock_drawn[i] != text[i]) {
            const char *const *glyph = f->glyphs[text[i] == ':' ? 10 : text[i] - '0'];
            for (size_t r = 0; r < 5; r++) {
                size_t n = (size_t)snprintf(buf, sizeof(buf), "\033[%zu;%zuH\033[%sm", top + margin + r, x, state->colors ? "0;97" : "0");
                for (const char *c = glyph[r]; *c && n + 4 < sizeof(buf); c++) {
                    n += (size_t)snprintf(buf + n, sizeof(buf) - n, "%s", *c == '#' ? "\xe2\x96\x88" : " "); /* U+2588 */
                }
                if (viewer_write_all(STDOUT_FILENO, buf, n) != 0) return -1;
            }
        }
        x += gw + f->gap;
    }
    snprintf(state->clock_drawn, sizeof(state->clock_drawn), "%s", text);
    return viewer_puts("\033[0m");
}

/* What changes sixty times a second while playback moves: the transport
 * row and the large timecode. The page is left alone, so nothing flickers. */
int viewer_render_clock(struct viewer_state *state) {
    viewer_frame_begin();
    char at[32];
    snprintf(at, sizeof(at), "\033[%zu;1H", state->rows > 1 ? state->rows - 1 : 1);
    int rc = viewer_puts(at);
    if (rc == 0) rc = viewer_render_transport(state);
    if (rc == 0) rc = viewer_render_big_clock(state, false);
    if (viewer_frame_end() != 0) rc = -1;
    return rc;
}
