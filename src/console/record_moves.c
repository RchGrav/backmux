/* console/record_moves.c - the screen as terminal moves.
 *
 * The screen of a terminal is recorded in libth's Format 6 (th_rec.h), in
 * NAME.th5 beside the archive NAME.thst. The screen model reports each
 * change as the program makes it, and each goes to libth in that order.
 * libth drops a write that changes nothing and writes nothing while the
 * screen is still.
 *
 * The foreground application and terminal controls select screen spans.
 * record_text.c records logical lines separately so they can reflow. */
#include "record_internal.h"
#include "th_rec.h"

/* A clear is held until the program has written nothing for this long.
 * The live pane draws output at most every 16 ms (MUX_FRAME_MS): a clear
 * and the drawing that follows it within that time are one change on the
 * live screen too. */
#define CLEAR_PAUSE_NS (16 * 1000000ULL)

static uint32_t moves_color(const struct backmux_cell *c, bool fg) {
    uint8_t is_default = fg ? BACKMUX_CELL_FG_DEFAULT : BACKMUX_CELL_BG_DEFAULT;
    uint8_t is_indexed = fg ? BACKMUX_CELL_FG_INDEXED : BACKMUX_CELL_BG_INDEXED;
    const uint8_t *rgb = fg ? c->fg : c->bg;
    if (c->flags & is_default) return TH_REC_COLOR_DEFAULT;
    /* The index is kept where the program chose one: playback then draws
     * with the viewer's palette, as the live terminal does. */
    if (c->flags & is_indexed) return TH_REC_COLOR_INDEXED(fg ? c->fg_idx : c->bg_idx);
    return TH_REC_COLOR_RGB(((uint32_t)rgb[0] << 16) | ((uint32_t)rgb[1] << 8) | rgb[2]);
}

/* One cell of the screen as libth's. A cell that shows only its background
 * (never written, erased, a plain space, or the second half of a wide
 * character) is one value, so a program that clears a line and one that
 * writes spaces over it record the same thing. */
static void moves_cell(const struct backmux_cell *c, char *text, th_rec_cell *out) {
    const uint8_t shows = BACKMUX_ATTR_UNDERLINE | BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_STRIKE;
    *out = (th_rec_cell){.bg = moves_color(c, false)};
    bool blank = c->ch == 0 || c->width == 0 || (c->ch == ' ' && !c->marks);
    if (blank && !(c->attrs & shows)) return;
    size_t n = blank ? 0 : backmux_cell_utf8(c, text);
    if (n == 0) text[n++] = ' ';
    out->text = (const uint8_t *)text;
    out->text_len = n;
    out->fg = moves_color(c, true);
    if (c->attrs & BACKMUX_ATTR_BOLD) out->attr |= 1;
    if (c->attrs & BACKMUX_ATTR_DIM) out->attr |= 2;
    if (c->attrs & BACKMUX_ATTR_ITALIC) out->attr |= 4;
    if (c->attrs & BACKMUX_ATTR_BLINK) out->attr |= 8;
    if (c->attrs & BACKMUX_ATTR_REVERSE) out->attr |= 16;
    if (c->attrs & BACKMUX_ATTR_CONCEAL) out->attr |= 32;
    if (c->attrs & BACKMUX_ATTR_STRIKE) out->attr |= 64;
    if (c->attrs & BACKMUX_ATTR_UNDERLINE) out->attr |= TH_REC_ATTR_UNDERLINE(1);
    /* Only width-2 cells need width bits set: Frame::new and MoveWriter start
     * at 0, and every format 5 reader treats width 0 on a non-empty cell as 1
     * column. Leaving 1-column cells at 0 avoids flipping L_ATTR between
     * 0x1000 and 0 on every space or blank cell. */
    if (c->width == 2) out->attr |= TH_REC_ATTR_WIDTH(2);
}

/* A failed recorder lets go: the terminal goes on, and what reached the
 * file stays readable. */
static void moves_fail(struct backmux_recorder *r) {
    (void)backmux_capture_gap(r->log_path, ".th5", r->moves_through);
    if (r->moves) th_rec_abort(r->moves);
    r->moves = NULL;
}

void record_moves_open(struct backmux_recorder *r, const char *th5, uint64_t now, bool spool) {
    int rows = 0, cols = 0;
    backmux_screen_size(r->screen, &rows, &cols);
    if (rows <= 0 || cols <= 0) { moves_fail(r); return; }
    if ((spool ? th_rec_create_spool(th5, (uint16_t)rows, (uint16_t)cols, now, &r->moves)
               : th_rec_append(th5, (uint16_t)rows, (uint16_t)cols, now, BACKMUX_MOVES_LEVEL, &r->moves)) != TH_OK) {
        r->moves = NULL;
        moves_fail(r);
        return;
    }
    r->moves_rows = rows;
    r->moves_cols = cols;
    r->moves_alternate = false;
    /* Under sudo the recording in a person's store stays that person's. */
    struct stat st;
    if (geteuid() == 0 && r->fd >= 0 && fstat(r->fd, &st) == 0 && st.st_uid != 0 && chown(th5, st.st_uid, st.st_gid) != 0) {
        /* best effort: the file stays root's */
    }
}

/* Brings libth's screen to the size and the screen (primary or alternate)
 * that a change belongs to. */
static bool moves_place(struct backmux_recorder *r, uint64_t now, int rows, int cols, bool alternate) {
    if (rows != r->moves_rows || cols != r->moves_cols) {
        if (th_rec_resize(r->moves, now, (uint16_t)rows, (uint16_t)cols) != TH_OK) return false;
        r->moves_rows = rows;
        r->moves_cols = cols;
    }
    if (alternate != r->moves_alternate) {
        if (th_rec_screen(r->moves, now, alternate) != TH_OK) return false;
        r->moves_alternate = alternate;
    }
    return true;
}

static bool moves_write(struct backmux_recorder *r, uint64_t now, int row, int col, int count,
                        const struct backmux_cell *cells) {
    enum { RUN = 64 };
    char text[RUN][BACKMUX_CELL_UTF8];
    th_rec_cell out[RUN];
    for (int done = 0; done < count;) {
        int n = count - done < RUN ? count - done : RUN;
        for (int i = 0; i < n; i++) moves_cell(&cells[done + i], text[i], &out[i]);
        if (th_rec_write(r->moves, now, (uint16_t)row, (uint16_t)(col + done), out, (size_t)n) != TH_OK) return false;
        done += n;
    }
    return true;
}

/* Whether any of the cells shows something: a character, an attribute that
 * shows on a blank, or a background color. */
static bool cells_drawn(const struct backmux_screen_change *change) {
    const uint8_t shows = BACKMUX_ATTR_UNDERLINE | BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_STRIKE;
    for (int i = 0; i < change->count; i++) {
        const struct backmux_cell *c = &change->cells[i];
        bool blank = c->ch == 0 || c->width == 0 || (c->ch == ' ' && !c->marks);
        if (!blank || (c->attrs & shows) || !(c->flags & BACKMUX_CELL_BG_DEFAULT)) return true;
    }
    return false;
}

static uint8_t cursor_flags(const struct backmux_screen *screen, bool visible) {
    int style = backmux_screen_cursor_style(screen); /* DECSCUSR: 0-2 block, 3-4 underline, 5-6 bar; odd blinks */
    return (uint8_t)((visible ? 1 : 0) | (style == 0 || (style & 1) ? 2 : 0) |
                              ((style <= 2 ? 0 : style <= 4 ? 1 : 2) << 2));
}

/* Cursor-only operations between writes share the same stream. A held
 * update or staged read batch publishes its final cursor with the completed screen. */
void record_moves_cursor(void *context, int row, int col, bool visible) {
    struct backmux_recorder *r = context;
    if (!r->moves || r->moves_held_until_ns || r->moves_read_staged || row < 0 || row >= r->moves_rows ||
        col < 0 || col > r->moves_cols) return;
    uint64_t now = record_now(r);
    uint8_t flags = cursor_flags(r->screen, visible);
    if (th_rec_cursor(r->moves, now, (uint16_t)row, (uint16_t)col) != TH_OK ||
        th_rec_cursor_flags(r->moves, now, flags) != TH_OK) moves_fail(r);
}

static bool read_batch_end(struct backmux_recorder *r) {
    if (!r->moves_read_staged) return true;
    r->moves_read_staged = false;
    r->moves_read_ns = 0;
    if (!r->moves) return false;
    if (th_rec_change_end(r->moves) == TH_OK) return true;
    moves_fail(r);
    return false;
}

/* Disjoint cell writes within one un-held PTY read are staged together so
 * libth's MotionStage can infer multi-row and sub-rectangle scrolls. If a
 * cell already touched in this read is overwritten (a spinner step or two
 * coalesced frames), flush the earlier state first so every frame is kept. */
static bool read_batch_touch(struct backmux_recorder *r, int rows, int cols, int row, int col, int count) {
    if (rows <= 0 || cols <= 0 || count <= 0) return true;
    size_t total = (size_t)rows * (size_t)cols;
    size_t words = (total + 63) / 64;
    if (r->moves_read_staged && (rows != r->moves_read_rows || cols != r->moves_read_cols)) {
        if (!read_batch_end(r)) return false;
    }
    if (words > r->moves_read_words) {
        uint64_t *next = realloc(r->moves_read_written, words * sizeof(uint64_t));
        if (!next) { moves_fail(r); return false; }
        r->moves_read_written = next;
        r->moves_read_words = words;
    }
    size_t start = (size_t)row * (size_t)cols + (size_t)col;
    size_t end = start + (size_t)count;
    bool overlap = false;
    if (r->moves_read_staged) {
        for (size_t idx = start; idx < end; idx++) {
            if ((r->moves_read_written[idx >> 6] >> (idx & 63)) & 1ULL) {
                overlap = true;
                break;
            }
        }
        if (overlap && !read_batch_end(r)) return false;
    }
    if (!r->moves_read_staged) {
        memset(r->moves_read_written, 0, words * sizeof(uint64_t));
        r->moves_read_rows = rows;
        r->moves_read_cols = cols;
        r->moves_read_ns = record_now(r);
        if (th_rec_change_begin(r->moves) != TH_OK) { moves_fail(r); return false; }
        r->moves_read_staged = true;
    }
    for (size_t idx = start; idx < end; idx++)
        r->moves_read_written[idx >> 6] |= (1ULL << (idx & 63));
    return true;
}

/* Stage damage at a single timestamp until the update is released.
 * libth compares staged cells before each scroll and at the final draw. */
static bool stage_held(struct backmux_recorder *r) {
    if (!r->moves_held_until_ns || r->held_start_ns) return true;
    if (!read_batch_end(r)) return false;
    r->held_start_ns = record_now(r);
    if (th_rec_change_begin(r->moves) == TH_OK) return true;
    moves_fail(r);
    return false;
}

void record_moves_cells(void *context, const struct backmux_screen_change *change) {
    struct backmux_recorder *r = context;
    if (!r->moves) return;
    if (change->row >= change->rows || change->col + change->count > change->cols) {
        moves_fail(r);
        return;
    }
    if (r->moves_held_until_ns) {
        if (!r->moves_update_held && !r->moves_held_drawn) r->moves_held_drawn = cells_drawn(change);
        if (!stage_held(r)) return;
    } else if (!read_batch_touch(r, change->rows, change->cols, change->row, change->col, change->count)) {
        return;
    }
    uint64_t now = r->held_start_ns ? r->held_start_ns : (r->moves_read_ns ? r->moves_read_ns : record_now(r));
    if (!moves_place(r, now, change->rows, change->cols, change->alternate) ||
        !moves_write(r, now, change->row, change->col, change->count, change->cells))
        moves_fail(r);
}

/* A full-width move flushes the staged cells before the scroll. This
 * retains rows that leave a partial region during a synchronized update. */
bool record_moves_rows(void *context, const struct backmux_screen_move *move) {
    struct backmux_recorder *r = context;
    int dest = move->dest_top, source = move->src_top, count = move->count;
    if (!r->moves || dest == source || count <= 0) return true;
    if (!r->moves_held_until_ns && !read_batch_end(r)) return true;
    if (!stage_held(r)) return true;
    int top = dest < source ? dest : source, bottom = (dest > source ? dest : source) + count - 1;
    if (top < 0 || bottom >= move->rows) return false; /* not a move libth can take: the cells say it all */
    uint64_t now = r->held_start_ns ? r->held_start_ns : record_now(r);
    /* libvterm has moved the line metadata before this callback. The
     * first surviving row tells whether the last displaced row wrapped. */
    int up = source - dest;
    if (move->left != 0 || move->right + 1 != move->cols) {
        th_region_change region = {.top = top, .bottom = bottom, .left = move->left,
                                   .right = move->right, .rows_up = up};
        if (!moves_place(r, now, move->rows, move->cols, move->alternate) ||
            th_rec_region(r->moves, now, &region) != TH_OK) moves_fail(r);
        return false; /* libvterm reports the destination as cell damage */
    }
    if (top == 0 && up > 0 && !move->alternate)
        r->inherited_rows = r->inherited_rows > up ? r->inherited_rows - up : 0;
    uint64_t wraps = up > 0 && up <= 64 && backmux_screen_row_continues(r->screen, top)
                         ? UINT64_C(1) << (up - 1) : 0;
    if (!moves_place(r, now, move->rows, move->cols, move->alternate) ||
        th_rec_scroll_rows(r->moves, now, (uint16_t)top, (uint16_t)bottom, up, wraps) != TH_OK)
        moves_fail(r);
    return true;
}

static uint8_t bm6t_mouse_bits(enum backmux_mouse_mode mode) {
    if (mode == BACKMUX_MOUSE_NONE) return 0;
    uint8_t detail = mode == BACKMUX_MOUSE_MOVE ? 2 : (mode == BACKMUX_MOUSE_DRAG ? 1 : 0);
    return (uint8_t)(2 | (detail << 3));
}

static bool moves_metadata(struct backmux_recorder *r, const struct backmux_screen *screen,
                           uint64_t now, enum backmux_mouse_mode mouse) {
    const char *title = backmux_screen_title(screen);
    uint8_t extra[256 + 6] = {0, 'B', 'M', '6', 'T', (uint8_t)((r->agent ? 1 : 0) |
                              bm6t_mouse_bits(mouse) | (r->scoped ? 4 : 0))};
    size_t len = strnlen(title, sizeof(extra) - 6);
    memcpy(extra + 6, title, len);
    return th_rec_extra(r->moves, now, extra, len + 6) == TH_OK;
}

/* The whole screen as it is now, with the cursor and the title, as one
 * change: a player shows it at once, never row by row. libth drops the
 * cells it already has. */
void record_moves_sync(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now) {
    struct backmux_snapshot snap;
    if (!r->moves || !read_batch_end(r) || backmux_screen_snapshot(screen, &snap) != 0) return;
    bool ok = th_rec_change_begin(r->moves) == TH_OK && moves_place(r, now, snap.rows, snap.cols, snap.modes.alt_screen);
    for (int row = 0; ok && row < snap.rows; row++)
        ok = moves_write(r, now, row, 0, snap.cols, snap.cells + (size_t)row * snap.cols);
    /* The mouse mode belongs to the same change as the screen it controls. */
    if (ok) ok = moves_metadata(r, screen, now, snap.modes.mouse);
    backmux_snapshot_free(&snap);
    if (!ok) {
        moves_fail(r);
        return;
    }
    if (th_rec_change_end(r->moves) != TH_OK) moves_fail(r);
    record_moves_settle(r, screen, now);
}

void record_moves_discard(struct backmux_recorder *r) {
    if (!r->moves || r->text.active || (!r->moves_held_until_ns && !read_batch_end(r)) || !stage_held(r)) return;
    uint64_t now = r->held_start_ns ? r->held_start_ns : record_now(r);
    th_region_change clear = {.action = TH_REGION_CLEAR_ALL};
    if (th_rec_region(r->moves, now, &clear) != TH_OK) moves_fail(r);
}

void record_moves_reset_inherited(struct backmux_recorder *r) {
    if (!r->inherited_rows) return;
    r->inherited_rows = 0;
    if (!r->moves || !r->scoped || r->text.active || r->moves_alternate) return;
    if (!r->moves_held_until_ns && !read_batch_end(r)) return;
    uint8_t mark[] = {0, 'B', 'M', '6', 'A', 0, 0};
    uint64_t now = r->held_start_ns ? r->held_start_ns : record_now(r);
    if (th_rec_extra(r->moves, now, mark, sizeof(mark)) != TH_OK) moves_fail(r);
}

/* A screen span opens: the screen as it is now, recorded at the end of the
 * beat before, where libth allows it. A player then finds it in place as
 * the beat starts, and spreads only the program's own changes across the
 * beat; recorded in the beat, it would be drawn in as the beat plays. */
void record_moves_open_span(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now) {
    uint64_t at = now;
    if (r->moves && th_rec_before_beat(r->moves, now, &at) != TH_OK) at = now;
    record_moves_sync(r, screen, at);
    if (r->moves && r->scoped) {
        unsigned skip = r->moves_alternate ? 0 : (unsigned)r->inherited_rows;
        uint8_t mark[] = {0, 'B', 'M', '6', 'A', (uint8_t)skip, (uint8_t)(skip >> 8)};
        if (th_rec_extra(r->moves, at, mark, sizeof(mark)) != TH_OK) moves_fail(r);
    }
}

/* The start of the beat `now` falls in; `now` when that beat is the
 * recording's first, when the screens have reached it already, or with no
 * screens recorded. */
uint64_t record_moves_beat_start(struct backmux_recorder *r, uint64_t now) {
    uint64_t before = now;
    if (!r->moves || th_rec_before_beat(r->moves, now, &before) != TH_OK || before >= now) return now;
    return before + 1;
}

/* Ends a hold: the screen as it is now, recorded at `at`, as the cells
 * that differ from the screen before the hold. */
static void moves_release(struct backmux_recorder *r, uint64_t at) {
    r->moves_held_until_ns = 0;
    r->moves_update_held = false;
    r->moves_held_drawn = false;
    record_moves_sync(r, r->screen, r->held_start_ns ? r->held_start_ns : at);
    r->held_start_ns = 0;
}

/* The program is about to leave the screen: an update it still holds is
 * recorded as the screen shows it now, and the screen model reports no
 * more changes, so the primary screen it restores is not recorded here. */
void record_moves_end_read(struct backmux_recorder *r) {
    (void)read_batch_end(r);
}

void record_moves_leave(struct backmux_recorder *r) {
    if (!r->pty || r->text.active) return;
    (void)read_batch_end(r);
    record_moves_hold(r, record_now(r), false);
    backmux_screen_set_hooks(r->screen, NULL, NULL);
}

/* After a run of the program's output: where the cursor rests, how it
 * looks, the title, and everything so far to the file system. */
void record_moves_settle(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now) {
    if (!r->moves || r->text.active) return; /* lines of text: no screen is recorded */
    if (r->moves_held_until_ns) {
        if (now >= r->moves_held_until_ns) moves_release(r, now); /* the hold's time is up */
        return;
    }
    if (!read_batch_end(r)) return;
    int rows = 0, cols = 0, row = 0, col = 0;
    struct backmux_screen_modes modes;
    backmux_screen_size(screen, &rows, &cols);
    backmux_screen_modes(screen, &modes);
    backmux_screen_cursor(screen, &row, &col);
    uint8_t flags = cursor_flags(screen, modes.cursor_visible);
    if (!moves_place(r, now, rows, cols, modes.alt_screen) ||
        th_rec_cursor(r->moves, now, (uint16_t)(row < rows ? row : rows - 1), (uint16_t)(col < cols ? col : cols)) != TH_OK ||
        th_rec_cursor_flags(r->moves, now, flags) != TH_OK ||
        !moves_metadata(r, screen, now, modes.mouse) ||
        th_rec_flush(r->moves) != TH_OK)
        moves_fail(r);
    else r->moves_through = now;
}

/* A program that draws a synchronized update (DEC mode 2026) asks that the
 * screen stays unchanged until the update ends. The recorder publishes
 * displaced rows and the final screen together. A program that never ends its update is recorded again after a
 * second, as a terminal would show it again. */
void record_moves_hold(struct backmux_recorder *r, uint64_t now, bool held) {
    if (!r->moves || r->text.active) return; /* lines of text: no screen is recorded */
    if (held) {
        if (!read_batch_end(r)) return;
        if (r->moves_held_until_ns < now + TH_SECOND_NS) r->moves_held_until_ns = now + TH_SECOND_NS;
        r->moves_update_held = true;
    } else if (r->moves_held_until_ns) {
        moves_release(r, now);
    }
}

/* The program replaces the whole screen at once (record_feed.c): it clears
 * it, or takes the alternate screen. Recorded as moves, the clear would
 * show as an empty screen while a player spreads the beat's moves across
 * the beat, and the picture after it would be drawn in again: a flicker.
 * Stage the clear and subsequent drawing as one change. A
 * hold lasts at most a beat: a program that draws without a pause is
 * recorded once a beat. Another clear ends the hold first when the program
 * has drawn since the last one: each picture is its own change, also when
 * the broker reads two pictures at once (it reads late on a loaded
 * machine, and the pause between them is not seen). A clear that follows
 * a clear or a switch of screen with nothing drawn between stays in the
 * same change, so no empty screen is recorded. Every other change is
 * recorded as a move. */
void record_moves_clear(struct backmux_recorder *r) {
    if (!r->moves || r->text.active || r->moves_update_held || !read_batch_end(r)) return;
    uint64_t now = record_now(r);
    if (r->moves_held_until_ns) {
        if (!r->moves_held_drawn) return;
        moves_release(r, now);
        if (!r->moves) return;
    }
    r->moves_held_until_ns = now + TH_BEAT_NS;
    r->moves_held_drawn = false;
    r->moves_output_ns = now;
}

/* Ends a hold for a clear once the program has paused, at the moment it
 * last wrote, or any hold whose time is up. Returns when to look again. */
int64_t record_moves_tick(struct backmux_recorder *r, uint64_t now, int64_t timeout_ms) {
    if (!r->moves || r->text.active) return timeout_ms;
    (void)th_rec_flush_mouse(r->moves, now);
    if (!r->moves_held_until_ns) return timeout_ms;
    uint64_t paused = r->moves_output_ns + CLEAR_PAUSE_NS;
    if (now >= r->moves_held_until_ns) {
        moves_release(r, now);
        return timeout_ms;
    }
    if (!r->moves_update_held && now >= paused) {
        moves_release(r, r->moves_output_ns);
        return timeout_ms;
    }
    uint64_t next = r->moves_update_held || paused > r->moves_held_until_ns ? r->moves_held_until_ns : paused;
    int64_t due = (int64_t)((next - now) / 1000000ULL) + 1;
    return due < timeout_ms ? due : timeout_ms;
}

void record_moves_close(struct backmux_recorder *r, uint64_t now, bool finish) {
    if (!r->moves) return;
    if (finish) (void)read_batch_end(r);
    if (finish && r->moves_held_until_ns) record_moves_hold(r, now, false);
    r->moves_read_staged = false;
    r->moves_read_ns = 0;
    if (!r->moves) return;
    if (finish) {
        if (th_rec_finish(r->moves, now) != TH_OK)
            (void)backmux_capture_gap(r->log_path, ".th5", r->moves_through);
    }
    else th_rec_abort(r->moves);
    r->moves = NULL;
}

static bool emit_sgr_mouse(struct backmux_recorder *r, uint64_t now, unsigned cb, unsigned cx, unsigned cy, bool rel) {
    uint8_t low = (uint8_t)(cb & 3u);
    uint8_t ctrl = 0;
    if (cb & 64u) ctrl = (uint8_t)(0x10u | low);
    else if (cb & 32u) ctrl = (uint8_t)(0x08u | low);
    else if (low >= 3u) return false;
    else ctrl = (uint8_t)((rel ? 0x04u : 0u) | low);
    if (cb & 4u) ctrl |= 0x20u;
    if (cb & 8u) ctrl |= 0x40u;
    if (cb & 16u) ctrl |= 0x80u;
    uint16_t col = cx > 0 ? (cx - 1u > 65535u ? 65535u : (uint16_t)(cx - 1u)) : 0;
    uint16_t row = cy > 0 ? (cy - 1u > 65535u ? 65535u : (uint16_t)(cy - 1u)) : 0;
    return th_rec_mouse(r->moves, now, ctrl, col, row) == TH_OK;
}

void record_moves_input(struct backmux_recorder *r, const struct backmux_screen *screen,
                        const unsigned char *buf, size_t len) {
    if (!r || !r->moves || r->text.active || !buf || len < 6) return;
    struct backmux_screen_modes modes = {0};
    if (screen) backmux_screen_modes(screen, &modes);
    uint64_t now = record_now(r);
    for (size_t i = 0; i + 5 < len;) {
        if (buf[i] == 0x1b && buf[i + 1] == '[' && buf[i + 2] == '<') {
            size_t j = i + 3;
            unsigned vals[3] = {0, 0, 0};
            int part = 0;
            bool digits = false;
            while (j < len && part < 3) {
                if (buf[j] >= '0' && buf[j] <= '9') {
                    vals[part] = vals[part] * 10u + (unsigned)(buf[j] - '0');
                    digits = true;
                    j++;
                } else if (buf[j] == ';' && digits && part < 2) {
                    part++;
                    digits = false;
                    j++;
                } else break;
            }
            if (j < len && part == 2 && digits && (buf[j] == 'M' || buf[j] == 'm')) {
                if (!emit_sgr_mouse(r, now, vals[0], vals[1], vals[2], buf[j] == 'm')) {
                    moves_fail(r);
                    return;
                }
                i = j + 1;
                continue;
            }
        } else if (modes.mouse != BACKMUX_MOUSE_NONE && buf[i] == 0x1b && buf[i + 1] == '[' &&
                   buf[i + 2] == 'M' && buf[i + 3] >= 32 && buf[i + 4] >= 33 && buf[i + 5] >= 33) {
            unsigned cb = (unsigned)(buf[i + 3] - 32);
            bool rel = !(cb & 96u) && (cb & 3u) == 3u;
            if (rel) cb &= ~3u;
            if (!emit_sgr_mouse(r, now, cb, (unsigned)(buf[i + 4] - 32), (unsigned)(buf[i + 5] - 32), rel)) {
                moves_fail(r);
                return;
            }
            i += 6;
            continue;
        }
        i++;
    }
}
