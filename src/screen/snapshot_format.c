/* The HSNAP3 snapshot format: how a snapshot travels over the console
 * socket and is saved beside a log (docs/screen.md).
 *
 * Little-endian:
 *   "HSNAP3\0\0" | u16 rows cols cursor_row cursor_col | u8 mode_bits mouse
 *   | u64 output_seq | u32 idle_ms | u8 meta_bits | i32 exit_code
 *   | u16 mouse_row mouse_col | u16 title_len, title | cells:
 *   rows*cols x (u32 ch | u8 width attrs flags | u8 fg[3] bg[3]
 *   | u8 fg_idx bg_idx | u8 mark_count | mark_count x u32 mark)
 * A cell's marks are its characters after the base character (at most
 * BACKMUX_CELL_MAX_CHARS - 1), written out: the ids in backmux_cell name
 * entries of one process's table and mean nothing to another. */
#include "backmux/screen.h"

#include <errno.h>
#include <stdlib.h>
#include <string.h>

#define SNAP_MAGIC "HSNAP3\0\0"
#define SNAP_MAGIC_LEN 8
#define SNAP_CELL_BYTES 16 /* a cell without marks */

struct wbuf {
    unsigned char *p;
    size_t len;
};

static void put8(struct wbuf *w, uint8_t v) { w->p[w->len++] = v; }
static void put16(struct wbuf *w, uint16_t v) { put8(w, (uint8_t)v); put8(w, (uint8_t)(v >> 8)); }
static void put32(struct wbuf *w, uint32_t v) { put16(w, (uint16_t)v); put16(w, (uint16_t)(v >> 16)); }
static void put64(struct wbuf *w, uint64_t v) { put32(w, (uint32_t)v); put32(w, (uint32_t)(v >> 32)); }

static size_t mark_count(const uint32_t *marks) {
    size_t n = 0;
    while (n < BACKMUX_CELL_MAX_CHARS - 1 && marks[n]) n++;
    return n;
}

int backmux_snapshot_serialize(const struct backmux_snapshot *snap, unsigned char **out, size_t *out_len) {
    size_t ncells = (size_t)snap->rows * snap->cols;
    size_t title_len = strnlen(snap->title, sizeof(snap->title) - 1);
    size_t cap = SNAP_MAGIC_LEN + 8 + 2 + 8 + 4 + 1 + 4 + 4 + 2 + title_len + ncells * SNAP_CELL_BYTES;
    for (size_t i = 0; i < ncells; i++)
        if (snap->cells[i].marks) cap += 4 * mark_count(backmux_marks(snap->cells[i].marks));
    struct wbuf w = {malloc(cap), 0};
    if (!w.p) return -1;
    memcpy(w.p, SNAP_MAGIC, SNAP_MAGIC_LEN);
    w.len = SNAP_MAGIC_LEN;
    put16(&w, snap->rows);
    put16(&w, snap->cols);
    put16(&w, snap->cursor_row);
    put16(&w, snap->cursor_col);
    const struct backmux_screen_modes *m = &snap->modes;
    put8(&w, (uint8_t)(m->cursor_visible | m->alt_screen << 1 | m->app_cursor_keys << 2 |
                       m->app_keypad << 3 | m->bracketed_paste << 4 | m->focus_report << 5 |
                       m->mouse_sgr << 6));
    put8(&w, m->mouse);
    const struct backmux_screen_meta *mt = &snap->meta;
    put64(&w, mt->output_seq);
    put32(&w, mt->idle_ms);
    put8(&w, (uint8_t)(mt->running | mt->has_exit_code << 1 | mt->has_mouse << 2 | mt->size_by_agent << 3));
    put32(&w, (uint32_t)mt->exit_code);
    put16(&w, mt->mouse_row);
    put16(&w, mt->mouse_col);
    put16(&w, (uint16_t)title_len);
    memcpy(w.p + w.len, snap->title, title_len);
    w.len += title_len;
    for (size_t i = 0; i < ncells; i++) {
        const struct backmux_cell *c = &snap->cells[i];
        put32(&w, c->ch);
        put8(&w, c->width);
        put8(&w, c->attrs);
        put8(&w, c->flags);
        for (int k = 0; k < 3; k++) put8(&w, c->fg[k]);
        for (int k = 0; k < 3; k++) put8(&w, c->bg[k]);
        put8(&w, c->fg_idx);
        put8(&w, c->bg_idx);
        const uint32_t *marks = backmux_marks(c->marks);
        size_t n = mark_count(marks);
        put8(&w, (uint8_t)n);
        for (size_t k = 0; k < n; k++) put32(&w, marks[k]);
    }
    *out = w.p;
    *out_len = w.len;
    return 0;
}

struct rbuf {
    const unsigned char *p;
    size_t len, pos;
    bool bad;
};

static uint8_t get8(struct rbuf *r) {
    if (r->pos + 1 > r->len) { r->bad = true; return 0; }
    return r->p[r->pos++];
}
static uint16_t get16(struct rbuf *r) { uint16_t lo = get8(r); return (uint16_t)(lo | (uint16_t)get8(r) << 8); }
static uint32_t get32(struct rbuf *r) { uint32_t lo = get16(r); return lo | (uint32_t)get16(r) << 16; }
static uint64_t get64(struct rbuf *r) { uint64_t lo = get32(r); return lo | (uint64_t)get32(r) << 32; }

static int malformed(struct backmux_snapshot *snap) {
    backmux_snapshot_free(snap);
    errno = EINVAL;
    return -1;
}

int backmux_snapshot_parse(const unsigned char *buf, size_t len, struct backmux_snapshot *snap) {
    memset(snap, 0, sizeof(*snap));
    if (len < SNAP_MAGIC_LEN || memcmp(buf, SNAP_MAGIC, SNAP_MAGIC_LEN) != 0) return malformed(snap);
    struct rbuf r = {buf, len, SNAP_MAGIC_LEN, false};
    snap->rows = get16(&r);
    snap->cols = get16(&r);
    snap->cursor_row = get16(&r);
    snap->cursor_col = get16(&r);
    uint8_t mb = get8(&r);
    snap->modes.cursor_visible = mb & 1;
    snap->modes.alt_screen = mb >> 1 & 1;
    snap->modes.app_cursor_keys = mb >> 2 & 1;
    snap->modes.app_keypad = mb >> 3 & 1;
    snap->modes.bracketed_paste = mb >> 4 & 1;
    snap->modes.focus_report = mb >> 5 & 1;
    snap->modes.mouse_sgr = mb >> 6 & 1;
    snap->modes.mouse = get8(&r);
    snap->meta.output_seq = get64(&r);
    snap->meta.idle_ms = get32(&r);
    uint8_t xb = get8(&r);
    snap->meta.running = xb & 1;
    snap->meta.has_exit_code = xb >> 1 & 1;
    snap->meta.has_mouse = xb >> 2 & 1;
    snap->meta.size_by_agent = xb >> 3 & 1;
    snap->meta.exit_code = (int32_t)get32(&r);
    snap->meta.mouse_row = get16(&r);
    snap->meta.mouse_col = get16(&r);
    uint16_t tl = get16(&r);
    if (r.bad || r.pos + tl > len || tl >= sizeof(snap->title) || snap->rows == 0 || snap->cols == 0 ||
        snap->rows > 1000 || snap->cols > 1000)
        return malformed(snap);
    memcpy(snap->title, buf + r.pos, tl);
    snap->title[tl] = '\0';
    r.pos += tl;
    size_t ncells = (size_t)snap->rows * snap->cols;
    if (len - r.pos < ncells * SNAP_CELL_BYTES) return malformed(snap);
    snap->cells = calloc(ncells, sizeof(*snap->cells));
    if (!snap->cells) return -1;
    for (size_t i = 0; i < ncells && !r.bad; i++) {
        struct backmux_cell *c = &snap->cells[i];
        c->ch = get32(&r);
        c->width = get8(&r);
        c->attrs = get8(&r);
        c->flags = get8(&r);
        for (int k = 0; k < 3; k++) c->fg[k] = get8(&r);
        for (int k = 0; k < 3; k++) c->bg[k] = get8(&r);
        c->fg_idx = get8(&r);
        c->bg_idx = get8(&r);
        uint8_t n = get8(&r);
        if (n > BACKMUX_CELL_MAX_CHARS - 1 || (n && !c->ch)) return malformed(snap);
        uint32_t marks[BACKMUX_CELL_MAX_CHARS];
        for (uint8_t k = 0; k < n; k++)
            if ((marks[k] = get32(&r)) == 0) return malformed(snap);
        if (!r.bad) c->marks = backmux_marks_of(marks, n);
    }
    if (r.bad || r.pos != len) return malformed(snap);
    if (snap->cursor_row >= snap->rows) snap->cursor_row = (uint16_t)(snap->rows - 1);
    if (snap->cursor_col >= snap->cols) snap->cursor_col = (uint16_t)(snap->cols - 1);
    return 0;
}
