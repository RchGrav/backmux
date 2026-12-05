/* console/record_moves.c - the screen as terminal moves.
 *
 * The screen of a terminal is recorded in libth's format 5 (th_rec.h), in
 * NAME.th5 beside the archive NAME.thst. The screen model reports each
 * change as the program makes it, and each goes to libth in that order.
 * libth drops a write that changes nothing and writes nothing while the
 * screen is still.
 *
 * Every screen is recorded here, also while the program writes lines of
 * text. record_text.c records those lines as well, in the archive: lines
 * can be laid out again at another width, and a screen cannot. */
#include "record_internal.h"
#include "th_rec.h"

/* The Zstandard level for a closed four-minute chunk. libth compresses it
 * once, on its own thread. */
#define MOVES_LEVEL 19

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
    out->attr |= TH_REC_ATTR_WIDTH(c->width == 2 ? 2 : 1);
}

/* A failed recorder lets go: the terminal goes on, and what reached the
 * file stays readable. */
static void moves_fail(struct backmux_recorder *r) {
    if (r->moves) th_rec_abort(r->moves);
    r->moves = NULL;
}

void record_moves_open(struct backmux_recorder *r, const char *archive_path, uint64_t now) {
    char path[BACKMUX_PATH_MAX];
    size_t len = strlen(archive_path);
    int rows = 0, cols = 0;
    backmux_screen_size(r->screen, &rows, &cols);
    if (len < 6 || rows <= 0 || cols <= 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s.th5", (int)(len - 5), archive_path) != 0)
        return;
    if (th_rec_append(path, (uint16_t)rows, (uint16_t)cols, now, MOVES_LEVEL, &r->moves) != TH_OK) {
        r->moves = NULL;
        return;
    }
    r->moves_rows = rows;
    r->moves_cols = cols;
    r->moves_alternate = false;
    /* Under sudo the recording in a person's store stays that person's. */
    struct stat st;
    if (geteuid() == 0 && fstat(r->fd, &st) == 0 && st.st_uid != 0 && chown(path, st.st_uid, st.st_gid) != 0) {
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

/* The screen model's hook: cells changed, in the program's order. */
void record_moves_cells(void *context, const struct backmux_screen_change *change) {
    struct backmux_recorder *r = context;
    if (!r->moves || r->moves_held_until_ns) return;
    uint64_t now = record_now(r);
    if (change->row >= change->rows || change->col + change->count > change->cols ||
        !moves_place(r, now, change->rows, change->cols, change->alternate) ||
        !moves_write(r, now, change->row, change->col, change->count, change->cells))
        moves_fail(r);
}

/* The screen model's hook: whole rows moved. libth records one scroll in
 * place of every cell of the rows. The hook for cells follows with the
 * rows as they are now: libth drops those writes, which change nothing,
 * and keeps the writes to the rows that opened. */
void record_moves_rows(struct backmux_recorder *r, int dest, int source, int count) {
    if (!r->moves || r->moves_held_until_ns || dest == source || count <= 0) return;
    int top = dest < source ? dest : source, bottom = (dest > source ? dest : source) + count - 1;
    if (top < 0 || bottom >= r->moves_rows) return; /* a size not yet told: the cells that follow say it all */
    (void)th_rec_scroll(r->moves, record_now(r), (uint16_t)top, (uint16_t)bottom, source - dest);
}

/* The whole screen as it is now. libth drops the cells it already has. */
void record_moves_sync(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now) {
    struct backmux_snapshot snap;
    if (!r->moves || backmux_screen_snapshot(screen, &snap) != 0) return;
    bool ok = moves_place(r, now, snap.rows, snap.cols, snap.modes.alt_screen);
    for (int row = 0; ok && row < snap.rows; row++)
        ok = moves_write(r, now, row, 0, snap.cols, snap.cells + (size_t)row * snap.cols);
    backmux_snapshot_free(&snap);
    if (!ok) moves_fail(r);
    else record_moves_settle(r, screen, now);
}

/* After a run of the program's output: where the cursor rests, how it
 * looks, the title, and everything so far to the file system. */
void record_moves_settle(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now) {
    if (!r->moves) return;
    if (r->moves_held_until_ns) {
        if (now < r->moves_held_until_ns) return;
        record_moves_hold(r, now, false); /* the program never ended its update */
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
    if (!r->moves) return;
    if (held) {
        r->moves_held_until_ns = now + TH_SECOND_NS;
    } else if (r->moves_held_until_ns) {
        r->moves_held_until_ns = 0;
        record_moves_sync(r, r->screen, now);
    }
}

void record_moves_close(struct backmux_recorder *r, uint64_t now, bool finish) {
    if (!r->moves) return;
    if (finish && r->moves_held_until_ns) record_moves_hold(r, now, false);
    if (!r->moves) return;
    if (finish) (void)th_rec_finish(r->moves, now);
    else th_rec_abort(r->moves);
    r->moves = NULL;
}
