// Link the external static archive into a C-only test, never the shipping mux.
// The live experiment uses Rust directly and avoids another full-grid decode.
#include "backmux/screen.h"
#include <fluitty.h>
#include <assert.h>

int fixture_compare(const struct backmux_snapshot *, const char *, size_t);

_Static_assert(BACKMUX_CELL_MAX_CHARS == FLUITTY_MAX_COMBINING_MARKS + 1, "cluster capacity");
_Static_assert(BACKMUX_CELL_FG_DEFAULT == FLUITTY_CELL_FLAG_FG_DEFAULT, "default foreground");
_Static_assert(BACKMUX_CELL_BG_DEFAULT == FLUITTY_CELL_FLAG_BG_DEFAULT, "default background");
_Static_assert(BACKMUX_CELL_FG_INDEXED == FLUITTY_CELL_FLAG_FG_INDEXED, "indexed foreground");
_Static_assert(BACKMUX_CELL_BG_INDEXED == FLUITTY_CELL_FLAG_BG_INDEXED, "indexed background");
_Static_assert(BACKMUX_CELL_WRAPPED == FLUITTY_CELL_FLAG_WRAPPED, "wrap flag");

enum { ROWS = 3, COLS = 16, COUNT = ROWS * COLS };

static FluittyStatus submit(FluittyOutputSession *session, uint64_t rev, const FluittyFfiCell *cells,
                            const uint32_t *marks, const FluittyFfiLink *link,
                            const FluittyFfiModeWant *want, FluittyFfiByteSpan *span) {
    return fluitty_present_clean_frame(session, rev, ROWS, COLS, cells, COUNT, marks,
                                       FLUITTY_MAX_COMBINING_MARKS, link, link ? 1 : 0,
                                       NULL, 0, want, span);
}

_Static_assert(FLUITTY_STATUS_STALE_BATCH_OR_EPOCH == 12, "stale completion ABI");

static void check_late_receipt(FluittyOutputSession *session, uint64_t retired,
                               uint64_t active, const char *wire, size_t len) {
    FluittyFfiByteSpan retry = {0};
    assert(fluitty_output_write_accepted(session, retired, 1, &retry) ==
           FLUITTY_STATUS_STALE_BATCH_OR_EPOCH);
    assert(retry.batch_id == active && retry.len == len);
    if (len) {
        assert(retry.ptr && retry.is_in_flight_retry);
        assert(memcmp(retry.ptr, wire, len) == 0);
    } else {
        assert(!retry.ptr && !retry.is_in_flight_retry);
    }
}

int main(int argc, char **argv) {
    // Retain the original reproducer invocation. The regression always runs.
    if (argc != 1 && !(argc == 2 && strcmp(argv[1], "--stale-batch") == 0)) return 2;
    FluittyOutputSession *session = NULL;
    assert(fluitty_output_session_new(2048, 2048, &session) == FLUITTY_STATUS_CAPACITY_OVERFLOW);
    assert(fluitty_output_session_new(COLS, ROWS, &session) == FLUITTY_STATUS_OK);
    uint64_t extra = 1;
    FluittyFfiScrollMove move = {.rows = 70, .cols = 252, .right_incl = 251, .src_top = 65,
                                 .count = 5, .more_wraps = &extra, .more_wraps_len = 1};
    size_t words = 0;
    assert(fluitty_validate_scroll_move(&move, &words) == FLUITTY_STATUS_OK && words == 1);
    move.more_wraps_len = 0;
    assert(fluitty_validate_scroll_move(&move, &words) == FLUITTY_STATUS_INVALID_SCROLL_BOUNDS);

    struct backmux_screen *screen = backmux_screen_new(ROWS, COLS);
    assert(screen);
    const char input[] = "\033[38;5;45mA中e\xcc\x81\033[0m\r\n\033[48;2;20;30;40mB\033[0m";
    backmux_screen_feed(screen, input, sizeof(input) - 1);
    struct backmux_snapshot snap;
    assert(backmux_screen_snapshot(screen, &snap) == 0);
    FluittyFfiModeWant want = {.cursor_row = snap.cursor_row, .cursor_col = snap.cursor_col,
                               .cursor_visible = snap.modes.cursor_visible};
    uint32_t pool[FLUITTY_MAX_COMBINING_MARKS] = {0};
    size_t used = 0;
    FluittyFfiCell cells[COUNT] = {0};
    for (size_t i = 0; i < COUNT; ++i) {
        const struct backmux_cell *c = &snap.cells[i];
        cells[i] = (FluittyFfiCell){.ch = c->ch, .width = c->width, .attrs = c->attrs,
                                     .flags = c->flags, .fg_idx = c->fg_idx, .bg_idx = c->bg_idx,
                                     .marks_offset = (uint32_t)used};
        memcpy(cells[i].fg_rgb, c->fg, 3);
        memcpy(cells[i].bg_rgb, c->bg, 3);
        for (const uint32_t *m = backmux_marks(c->marks); *m; ++m) {
            assert(used < FLUITTY_MAX_COMBINING_MARKS);
            pool[used++] = *m;
            cells[i].marks_len++;
        }
    }
    assert(used == 1 && pool[0] == 0x301);
    FluittyFfiByteSpan span = {0};
    cells[0].marks_len = 31;
    assert(submit(session, 42, cells, pool, NULL, &want, &span) == FLUITTY_STATUS_TOO_MANY_MARKS);
    cells[0].marks_len = 0;
    const uint8_t unsafe_url[] = "bad\033";
    FluittyFfiLink bad = {.id = 1, .url_ptr = unsafe_url, .url_len = sizeof(unsafe_url) - 1};
    assert(submit(session, 42, cells, pool, &bad, &want, &span) == FLUITTY_STATUS_INVALID_LINK);

    uint64_t previous = 0;
    for (unsigned pass = 0; pass < 2; ++pass) {
        uint64_t rev = pass ? 1 : 42;
        if (pass) assert(fluitty_output_session_invalidate(session, 2) == FLUITTY_STATUS_OK);
        assert(submit(session, rev, cells, pool, NULL, &want, &span) == FLUITTY_STATUS_OK);
        assert(span.ptr && span.len > 1);
        // Returned bytes are borrowed. Copy before reporting any progress.
        size_t n = span.len;
        char *wire = malloc(n);
        assert(wire);
        memcpy(wire, span.ptr, n);
        uint64_t batch = span.batch_id;
        assert(batch && batch != previous);
        if (pass) check_late_receipt(session, previous, batch, wire, n);
        assert(fluitty_output_write_accepted(session, batch, 1, &span) == FLUITTY_STATUS_OK);
        assert(span.len == n - 1 && span.batch_id == batch && span.is_in_flight_retry);
        assert(memcmp(span.ptr, wire + 1, span.len) == 0);
        if (pass) check_late_receipt(session, previous, batch, wire + 1, n - 1);
        assert(fluitty_output_write_accepted(session, batch, n - 1, &span) == FLUITTY_STATUS_OK);
        assert(span.len == 0);
        check_late_receipt(session, batch, 0, NULL, 0);
        previous = batch;
        assert(fixture_compare(&snap, wire, n) == 0);
        free(wire);
        assert(fluitty_output_presentation_ack(session, rev) == FLUITTY_STATUS_OK);
    }
    // Disconnect while a byte suffix is still outstanding.
    assert(fluitty_output_session_invalidate(session, 3) == FLUITTY_STATUS_OK);
    assert(submit(session, 1, cells, pool, NULL, &want, &span) == FLUITTY_STATUS_OK);
    previous = span.batch_id;
    assert(fluitty_output_write_accepted(session, previous, 1, &span) == FLUITTY_STATUS_OK);
    assert(span.len > 0);
    assert(fluitty_output_session_invalidate(session, 4) == FLUITTY_STATUS_OK);
    check_late_receipt(session, previous, 0, NULL, 0);
    assert(fluitty_output_session_free(session) == FLUITTY_STATUS_OK);
    backmux_snapshot_free(&snap);
    backmux_screen_free(screen);
    puts("C11 static adapter and Backmux screen round trip passed");
    return 0;
}
