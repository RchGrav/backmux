/* console/record_moves.c - the screen as terminal moves.
 *
 * The screen of a terminal is recorded in libth's format 5 (th_rec.h), in
 * NAME.th5 beside the archive NAME.thst. The screen model reports each
 * change as the program makes it, and each goes to libth in that order.
 * libth drops a write that changes nothing and writes nothing while the
 * screen is still.
 *
 * Screens are recorded here only while the archive's span is a screen
 * (libth SPEC 1.1): from the moment the program places the cursor or takes
 * the alternate screen (record_change_mode, record.c) until it leaves the
 * alternate screen or resets the terminal. While it writes lines of text,
 * record_text.c records the lines in the archive and nothing is recorded
 * here: lines can be laid out again at another width, and a screen
 * cannot. */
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
    if (r->moves) th_rec_abort(r->moves);
    r->moves = NULL;
}

void record_moves_open(struct backmux_recorder *r, const char *th5, uint64_t now, bool spool) {
    int rows = 0, cols = 0;
    backmux_screen_size(r->screen, &rows, &cols);
    if (rows <= 0 || cols <= 0) return;
    if ((spool ? th_rec_create_spool(th5, (uint16_t)rows, (uint16_t)cols, now, &r->moves)
               : th_rec_append(th5, (uint16_t)rows, (uint16_t)cols, now, BACKMUX_MOVES_LEVEL, &r->moves)) != TH_OK) {
        r->moves = NULL;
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

/* The screen model's hook: cells changed, in the program's order. */
void record_moves_cells(void *context, const struct backmux_screen_change *change) {
    struct backmux_recorder *r = context;
    if (!r->moves) return;
    if (r->moves_held_until_ns) {
        if (!r->moves_update_held && !r->moves_held_drawn) r->moves_held_drawn = cells_drawn(change);
        return;
    }
    uint64_t now = record_now(r);
    if (change->row >= change->rows || change->col + change->count > change->cols ||
        !moves_place(r, now, change->rows, change->cols, change->alternate) ||
        !moves_write(r, now, change->row, change->col, change->count, change->cells))
        moves_fail(r);
}

/* The screen model's hook: whole rows moved. libth records one scroll in
 * place of every cell of the rows, and the rows that open are empty in it.
 * True: the rows that moved need no cells. The hook for cells then comes
 * only for the rows that opened, as the program erases and writes them.
 * While nothing is recorded (an update held, or no recording) the move
 * is taken too: a held update records the whole screen when it ends. */
bool record_moves_rows(void *context, const struct backmux_screen_move *move) {
    struct backmux_recorder *r = context;
    int dest = move->dest_top, source = move->src_top, count = move->count;
    if (!r->moves || r->moves_held_until_ns || dest == source || count <= 0) return true;
    int top = dest < source ? dest : source, bottom = (dest > source ? dest : source) + count - 1;
    if (top < 0 || bottom >= move->rows) return false; /* not a move libth can take: the cells say it all */
    uint64_t now = record_now(r);
    if (!moves_place(r, now, move->rows, move->cols, move->alternate) ||
        th_rec_scroll(r->moves, now, (uint16_t)top, (uint16_t)bottom, source - dest) != TH_OK)
        moves_fail(r);
    return true;
}

/* The whole screen as it is now, with the cursor and the title, as one
 * change: a player shows it at once, never row by row. libth drops the
 * cells it already has. */
void record_moves_sync(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now) {
    struct backmux_snapshot snap;
    if (!r->moves || backmux_screen_snapshot(screen, &snap) != 0) return;
    bool ok = th_rec_change_begin(r->moves) == TH_OK && moves_place(r, now, snap.rows, snap.cols, snap.modes.alt_screen);
    for (int row = 0; ok && row < snap.rows; row++)
        ok = moves_write(r, now, row, 0, snap.cols, snap.cells + (size_t)row * snap.cols);
    backmux_snapshot_free(&snap);
    if (!ok) {
        moves_fail(r);
        return;
    }
    record_moves_settle(r, screen, now);
    if (r->moves && th_rec_change_end(r->moves) != TH_OK) moves_fail(r);
}

/* A screen span opens: the screen as it is now, recorded at the end of the
 * beat before, where libth allows it. A player then finds it in place as
 * the beat starts, and spreads only the program's own changes across the
 * beat; recorded in the beat, it would be drawn in as the beat plays. */
void record_moves_open_span(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now) {
    uint64_t at = now;
    if (r->moves && th_rec_before_beat(r->moves, now, &at) != TH_OK) at = now;
    record_moves_sync(r, screen, at);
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
    record_moves_sync(r, r->screen, at);
}

/* The program is about to leave the screen: an update it still holds is
 * recorded as the screen shows it now, and the screen model reports no
 * more changes, so the primary screen it restores is not recorded here. */
void record_moves_leave(struct backmux_recorder *r) {
    if (!r->pty || r->text.active) return;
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
    int rows = 0, cols = 0, row = 0, col = 0;
    struct backmux_screen_modes modes;
    backmux_screen_size(screen, &rows, &cols);
    backmux_screen_modes(screen, &modes);
    backmux_screen_cursor(screen, &row, &col);
    int style = backmux_screen_cursor_style(screen); /* DECSCUSR: 0-2 block, 3-4 underline, 5-6 bar; odd blinks */
    uint8_t flags = (uint8_t)((modes.cursor_visible ? 1 : 0) | (style == 0 || (style & 1) ? 2 : 0) |
                              ((style <= 2 ? 0 : style <= 4 ? 1 : 2) << 2));
    const char *title = backmux_screen_title(screen);
    if (!moves_place(r, now, rows, cols, modes.alt_screen) ||
        th_rec_cursor(r->moves, now, (uint16_t)(row < rows ? row : rows - 1), (uint16_t)(col < cols ? col : cols)) != TH_OK ||
        th_rec_cursor_flags(r->moves, now, flags) != TH_OK ||
        th_rec_extra(r->moves, now, (const uint8_t *)title, strlen(title)) != TH_OK ||
        th_rec_flush(r->moves) != TH_OK)
        moves_fail(r);
}

/* A program that draws a synchronized update (DEC mode 2026) asks that the
 * screen is not shown until the update ends. Nothing is recorded while it
 * draws; when it ends, the screen as it is then is recorded, at that
 * moment. A program that never ends its update is recorded again after a
 * second, as a terminal would show it again. */
void record_moves_hold(struct backmux_recorder *r, uint64_t now, bool held) {
    if (!r->moves || r->text.active) return; /* lines of text: no screen is recorded */
    if (held) {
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
 * So nothing is recorded from the clear until the program pauses, and
 * then the screen is recorded as the cells that differ from the screen
 * before the clear, as one change, as version 4 recorded every screen. A
 * hold lasts at most a beat: a program that draws without a pause is
 * recorded once a beat. Another clear ends the hold first when the program
 * has drawn since the last one: each picture is its own change, also when
 * the broker reads two pictures at once (it reads late on a loaded
 * machine, and the pause between them is not seen). A clear that follows
 * a clear or a switch of screen with nothing drawn between stays in the
 * same change, so no empty screen is recorded. Every other change is
 * recorded as a move. */
void record_moves_clear(struct backmux_recorder *r) {
    if (!r->moves || r->text.active || r->moves_update_held) return;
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
    if (!r->moves || r->text.active || !r->moves_held_until_ns) return timeout_ms;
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
    if (finish && r->moves_held_until_ns) record_moves_hold(r, now, false);
    if (!r->moves) return;
    if (finish) (void)th_rec_finish(r->moves, now);
    else th_rec_abort(r->moves);
    r->moves = NULL;
}
