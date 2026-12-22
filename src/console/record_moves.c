/* Record each terminal change once in the Format 6 stream. */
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
    return th_rec_palette(rgb[0], rgb[1], rgb[2]);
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
     * at 0, and playback treats width 0 on a non-empty cell as 1
     * column. Leaving 1-column cells at 0 avoids flipping L_ATTR between
     * 0x1000 and 0 on every space or blank cell. */
    if (c->width == 2) out->attr |= TH_REC_ATTR_WIDTH(2);
}

/* A failed recorder lets go: the terminal goes on, and what reached the
 * file stays readable. */
static void moves_fail(struct backmux_recorder *r) {
    (void)backmux_capture_gap(r->log_path, ".th6", r->moves_through);
    if (r->moves) th_rec_abort(r->moves);
    r->moves = NULL;
}

void record_moves_open(struct backmux_recorder *r, const char *th6, uint64_t now, bool spool) {
    int rows = 0, cols = 0;
    backmux_screen_size(r->screen, &rows, &cols);
    if (rows <= 0 || cols <= 0) { moves_fail(r); return; }
    if ((spool ? th_rec_create_spool(th6, (uint16_t)rows, (uint16_t)cols, now, &r->moves)
               : th_rec_append(th6, (uint16_t)rows, (uint16_t)cols, now, BACKMUX_MOVES_LEVEL, &r->moves)) != TH_OK) {
        r->moves = NULL;
        moves_fail(r);
        return;
    }
    r->moves_rows = rows;
    r->moves_cols = cols;
    r->moves_alternate = false;
    /* Under sudo the recording in a person's store stays that person's. */
    struct stat st;
    if (geteuid() == 0 && r->fd >= 0 && fstat(r->fd, &st) == 0 && st.st_uid != 0 && chown(th6, st.st_uid, st.st_gid) != 0) {
        /* best effort: the file stays root's */
    }
}

/* Brings libth's screen to the size and the screen (primary or alternate)
 * that a change belongs to. */
static bool moves_place(struct backmux_recorder *r, uint64_t now, int rows, int cols, bool alternate) {
    if (rows != r->moves_rows || cols != r->moves_cols) {
        r->sync_deltas = false;
        if (th_rec_resize(r->moves, now, (uint16_t)rows, (uint16_t)cols) != TH_OK) return false;
        r->moves_rows = rows;
        r->moves_cols = cols;
    }
    if (alternate != r->moves_alternate) {
        r->sync_deltas = false;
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

static bool ordered_end(struct backmux_recorder *r) {
    if (!r->moves_until_ns) return true;
    r->moves_until_ns = 0;
    if (!r->moves) return false;
    if (th_rec_change_end(r->moves) == TH_OK) return true;
    moves_fail(r);
    return false;
}

/* A PTY read can split a redraw at any byte. Compare the completed rows
 * across reads in this beat while preserving each actual cell mutation. */
static bool ordered_begin(struct backmux_recorder *r, uint64_t now) {
    if (r->moves_until_ns) {
        if (now < r->moves_until_ns) return true;
        /* Continuous output can cross a deadline inside one read. */
        if (!ordered_end(r)) return false;
        if (th_rec_flush(r->moves) != TH_OK) { moves_fail(r); return false; }
    }
    if (th_rec_ordered_begin(r->moves) != TH_OK) {
        moves_fail(r);
        return false;
    }
    r->moves_until_ns = now + TH_BEAT_NS - (now - r->moves_origin_ns) % TH_BEAT_NS;
    return true;
}

/* The live tail can be read before the terminal reaches the end of its
 * beat. Expose only real mutations until the resting cursor is known. */
void record_moves_publish(struct backmux_recorder *r) {
    if (r->moves && th_rec_flush(r->moves) != TH_OK) moves_fail(r);
}

void record_moves_cursor(void *context, int row, int col, bool visible) {
    struct backmux_recorder *r = context;
    (void)row;
    (void)col;
    (void)visible;
    if (r->moves && !r->moves_held_until_ns) (void)ordered_begin(r, record_now(r));
}

/* Stage damage at a single timestamp until the update is released.
 * libth compares staged cells before each scroll and at the final draw. */
static bool stage_held(struct backmux_recorder *r) {
    if (!r->moves_held_until_ns || r->held_start_ns) return true;
    if (!ordered_end(r)) return false;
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
    }
    uint64_t now = r->held_start_ns ? r->held_start_ns : record_now(r);
    if (!r->held_start_ns && !ordered_begin(r, now)) return;
    if (!moves_place(r, now, change->rows, change->cols, change->alternate) ||
        !moves_write(r, now, change->row, change->col, change->count, change->cells))
        moves_fail(r);
}

/* Preserve displaced rows before applying a full-width move. */
bool record_moves_rows(void *context, const struct backmux_screen_move *move) {
    struct backmux_recorder *r = context;
    int dest = move->dest_top, source = move->src_top, count = move->count;
    if (!r->moves || dest == source || count <= 0) return true;
    if (!r->moves_held_until_ns && !ordered_end(r)) return true;
    if (!stage_held(r)) return true;
    int top = dest < source ? dest : source, bottom = (dest > source ? dest : source) + count - 1;
    if (top < 0 || bottom >= move->rows) return false; /* not a move libth can take: the cells say it all */
    uint64_t now = r->held_start_ns ? r->held_start_ns : record_now(r);
    int up = source - dest;
    if (move->left != 0 || move->right + 1 != move->cols) {
        return false; /* libvterm reports the destination as cell damage */
    }
    if (top == 0 && up > 0 && !move->alternate) {
        r->fixed = false;
        r->displaced = true;
        r->inherited_rows = r->inherited_rows > up ? r->inherited_rows - up : 0;
        if (bottom < move->rows - 1) r->hybrid = true;
    }
    if (!moves_place(r, now, move->rows, move->cols, move->alternate)) {
        moves_fail(r);
        return true;
    }
    /* Each Format 6 scroll carries up to 64 continuation bits. */
    for (int offset = 0; ; offset += 64) {
        int step = up - offset > 64 ? 64 : up - offset;
        uint64_t wraps = up < 0 ? 0 : offset == 0 ? move->wraps :
                         move->more_wraps ? move->more_wraps[offset / 64 - 1] : 0;
        if ((offset && !move->more_wraps) ||
            th_rec_scroll_rows(r->moves, now, (uint16_t)top, (uint16_t)bottom, step, wraps) != TH_OK) {
            moves_fail(r);
            break;
        }
        if (step == up - offset) break;
    }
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
    bool soft = !r->moves_alternate && !r->fixed && (mouse == BACKMUX_MOUSE_NONE || r->hybrid);
    uint8_t extra[8 + (BACKMUX_TERM_MAX_DIM + 7) / 8 + 256] = {0, 'B', 'M', '6', 'T'};
    extra[5] = (r->agent ? 1 : 0) | bm6t_mouse_bits(mouse) | (r->scoped ? 4 : 0) |
               (soft ? (r->hybrid ? 64 : 32) : 0);
    size_t n = 6;
    if (soft) {
        size_t mask = 0;
        if (r->moves_rows > BACKMUX_TERM_MAX_DIM) return false;
        for (int row = 0; row + 1 < r->moves_rows; row++) {
            if (backmux_screen_row_continues(screen, row + 1)) {
                extra[8 + row / 8] |= 1u << (row % 8);
                mask = 1 + row / 8;
            }
        }
        if (mask) {
            extra[5] |= 128;
            extra[6] = (uint8_t)mask;
            extra[7] = (uint8_t)(mask >> 8);
            n = 8 + mask;
        }
    }
    size_t len = strnlen(title, 256);
    memcpy(extra + n, title, len);
    return th_rec_extra(r->moves, now, extra, n + len) == TH_OK;
}

/* The whole screen as it is now, with the cursor and the title, as one
 * change: a player shows it at once, never row by row. libth drops the
 * cells it already has. */
void record_moves_sync(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now) {
    struct backmux_snapshot snap;
    if (!r->moves || !ordered_end(r) || backmux_screen_snapshot(screen, &snap) != 0) return;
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
    if (!r->moves || (!r->moves_held_until_ns && !ordered_end(r)) || !stage_held(r)) return;
    uint64_t now = r->held_start_ns ? r->held_start_ns : record_now(r);
    uint8_t boundary[] = {0, 'B', 'M', '6', 'A', 0, 0};
    if (th_rec_extra(r->moves, now, boundary, sizeof(boundary)) != TH_OK) moves_fail(r);
}

void record_moves_reset_inherited(struct backmux_recorder *r) {
    if (r->foreground_job && !r->scoped) {
        r->scoped = true;
        record_moves_discard(r);
    }
    if (!r->inherited_rows) return;
    r->inherited_rows = 0;
    if (!r->moves || !r->scoped || r->moves_alternate) return;
    if (!r->moves_held_until_ns && !ordered_end(r)) return;
    uint8_t mark[] = {0, 'B', 'M', '6', 'A', 0, 0};
    uint64_t now = r->held_start_ns ? r->held_start_ns : record_now(r);
    if (th_rec_extra(r->moves, now, mark, sizeof(mark)) != TH_OK) moves_fail(r);
}

/* A foreground job starts at the current screen, on the same clock. */
void record_moves_open_span(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t at) {
    record_moves_sync(r, screen, at);
    if (r->moves && r->scoped) {
        unsigned skip = r->moves_alternate ? 0 : (unsigned)r->inherited_rows;
        uint8_t mark[] = {0, 'B', 'M', '6', 'A', (uint8_t)skip, (uint8_t)(skip >> 8)};
        if (th_rec_extra(r->moves, at, mark, sizeof(mark)) != TH_OK) moves_fail(r);
    }
}

/* Ends a hold: the screen as it is now, recorded at `at`, as the cells
 * that differ from the screen before the hold. */
static void moves_release(struct backmux_recorder *r, uint64_t at) {
    r->moves_held_until_ns = 0;
    r->moves_update_held = false;
    r->moves_held_drawn = false;
    uint64_t now = r->held_start_ns ? r->held_start_ns : at;
    r->held_start_ns = 0;
    bool tracked = r->sync_deltas;
    r->sync_deltas = false;
    if (tracked) {
        /* Cell damage and row moves were staged in order. Commit that
         * group once, including mode changes, without rereading every cell. */
        struct backmux_screen_modes modes;
        int rows, cols;
        backmux_screen_modes(r->screen, &modes);
        backmux_screen_size(r->screen, &rows, &cols);
        if (rows == r->moves_rows && cols == r->moves_cols && modes.alt_screen == r->moves_alternate) {
            if (th_rec_change_begin(r->moves) != TH_OK ||
                !moves_metadata(r, r->screen, now, modes.mouse) ||
                th_rec_change_end(r->moves) != TH_OK) {
                moves_fail(r);
                return;
            }
            record_moves_settle(r, r->screen, now);
            return;
        }
    }
    record_moves_sync(r, r->screen, now);
}

void record_moves_end_read(struct backmux_recorder *r) {
    (void)ordered_end(r);
}

/* End the previous update before a buffer switch. Keep the hooks
 * attached so restoring the primary screen is captured as well. */
void record_moves_leave(struct backmux_recorder *r) {
    (void)ordered_end(r);
    record_moves_hold(r, record_now(r), false);
}

/* After a run of the program's output: where the cursor rests, how it
 * looks, the title, and everything so far to the file system. */
void record_moves_settle(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now) {
    if (!r->moves) return;
    if (r->moves_held_until_ns) {
        if (now >= r->moves_held_until_ns) moves_release(r, now); /* the hold's time is up */
        return;
    }
    if (r->moves_until_ns && now < r->moves_until_ns) return;
    if (!ordered_end(r)) return;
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
    if (!r->moves) return;
    if (held) {
        if (!ordered_end(r)) return;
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
    if (!r->moves || r->moves_update_held || !ordered_end(r)) return;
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

/* A click can leave a move pending for the following beat, even if
 * the program has stopped drawing. */
static int64_t mouse_tick(struct backmux_recorder *r, uint64_t now, int64_t timeout_ms) {
    uint64_t end = th_rec_mouse_deadline_ns(r->moves);
    if (end <= now) {
        if (th_rec_flush_mouse(r->moves, now) != TH_OK) {
            moves_fail(r);
            return timeout_ms;
        }
        end = th_rec_mouse_deadline_ns(r->moves);
    }
    if (end == UINT64_MAX) return timeout_ms;
    int64_t due = (int64_t)((end - now + 999999ULL) / 1000000ULL);
    return due < timeout_ms ? due : timeout_ms;
}

/* Ends a hold for a clear once the program has paused, at the moment it
 * last wrote, or any hold whose time is up. Returns when to look again. */
int64_t record_moves_tick(struct backmux_recorder *r, uint64_t now, int64_t timeout_ms) {
    if (!r->moves) return timeout_ms;
    if (r->moves_until_ns) {
        if (now < r->moves_until_ns) {
            int64_t due = (int64_t)((r->moves_until_ns - now + 999999ULL) / 1000000ULL);
            return mouse_tick(r, now, due < timeout_ms ? due : timeout_ms);
        }
        if (!ordered_end(r)) return timeout_ms;
        record_moves_settle(r, r->screen, r->moves_output_ns);
        if (!r->moves) return timeout_ms;
    }
    timeout_ms = mouse_tick(r, now, timeout_ms);
    if (!r->moves || !r->moves_held_until_ns) return timeout_ms;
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
    if (finish) (void)ordered_end(r);
    if (finish && r->moves_held_until_ns) record_moves_hold(r, now, false);
    r->moves_until_ns = 0;
    if (!r->moves) return;
    if (finish) {
        if (th_rec_finish(r->moves, now) != TH_OK)
            (void)backmux_capture_gap(r->log_path, ".th6", r->moves_through);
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
    if (!r || !r->moves || !buf || len < 6) return;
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
