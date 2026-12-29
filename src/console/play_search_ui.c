/* console/play_search_ui.c - highlights matched cells directly on the
 * full-color playback screen and draws the compact top-right floating
 * search box with [◀ Prev], [Next ▶], and [×] controls. */
#include "mux.h"
#include "play_search.h"

static const struct comp_style ST_MATCH_CELL = {BACKMUX_ATTR_BOLD, 16, 221};
static const struct comp_style ST_PS_BG      = {0, 252, 235};
static const struct comp_style ST_PS_BORDER  = {0, 110, 235};
static const struct comp_style ST_PS_TITLE   = {BACKMUX_ATTR_BOLD, 157, 235};
static const struct comp_style ST_PS_INPUT   = {BACKMUX_ATTR_BOLD, 231, 233};
static const struct comp_style ST_PS_BTN     = {BACKMUX_ATTR_BOLD, 252, 238};
static const struct comp_style ST_PS_DIM     = {0, 243, 238};
static const struct comp_style ST_PS_HINT    = {0, 244, 235};

static bool is_fold_punct(uint32_t cp) {
    return (cp >= '!' && cp <= '#') || (cp >= '%' && cp <= '*') || (cp >= ',' && cp <= '/') ||
           cp == ':' || cp == ';' || cp == '?' || cp == '@' || (cp >= '[' && cp <= ']') ||
           cp == '_' || cp == '{' || cp == '}' || cp == 0x2013 || cp == 0x2014 ||
           cp == 0x2018 || cp == 0x2019 || cp == 0x201c || cp == 0x201d ||
           cp == 0x2026 || cp == 0x3002 || cp == 0xff0c;
}

/* Fold UTF-8 text identically to libth's candidates::fold so visible cell
 * highlighting lines up with worker frame matches. */
size_t play_search_fold(const char *src, size_t len, char *dst, size_t cap, int *col_map, int cell_col) {
    size_t out = 0;
    for (size_t i = 0; i < len;) {
        uint32_t cp;
        i += comp_utf8_next(src + i, len - i, &cp);
        if (cp == ' ' || cp == '\t' || cp == '\r' || cp == '\n' || cp == 0xa0) {
            if (out > 0 && dst[out - 1] != ' ' && out + 1 < cap) {
                if (col_map) col_map[out] = cell_col;
                dst[out++] = ' ';
            }
            continue;
        }
        if (is_fold_punct(cp)) continue;
        if (cp >= 'A' && cp <= 'Z') cp += 32;
        char u[4];
        size_t ulen = 0;
        if (cp < 0x80) { u[0] = (char)cp; ulen = 1; }
        else if (cp < 0x800) { u[0] = (char)(0xc0 | (cp >> 6)); u[1] = (char)(0x80 | (cp & 0x3f)); ulen = 2; }
        else if (cp < 0x10000) {
            u[0] = (char)(0xe0 | (cp >> 12)); u[1] = (char)(0x80 | ((cp >> 6) & 0x3f));
            u[2] = (char)(0x80 | (cp & 0x3f)); ulen = 3;
        } else {
            u[0] = (char)(0xf0 | (cp >> 18)); u[1] = (char)(0x80 | ((cp >> 12) & 0x3f));
            u[2] = (char)(0x80 | ((cp >> 6) & 0x3f)); u[3] = (char)(0x80 | (cp & 0x3f)); ulen = 4;
        }
        if (out + ulen >= cap) break;
        for (size_t k = 0; k < ulen; k++) {
            if (col_map) col_map[out] = cell_col;
            dst[out++] = u[k];
        }
    }
    if (cap) dst[out] = '\0';
    return out;
}

static void highlight_visible_cells(struct compositor *c, int y, int x, int vis_rows, int vis_cols,
                                    const char *needle, size_t nlen) {
    if (!nlen || vis_rows <= 0 || vis_cols <= 0) return;
    int comp_rows = 0, comp_cols = 0;
    comp_size(c, &comp_rows, &comp_cols);
    const struct backmux_cell *frame = comp_frame_cells(c);
    if (!frame) return;

    char folded[2048];
    int col_start[2048], col_end[2048];
    for (int r = 0; r < vis_rows; r++) {
        int sr = y + r;
        if (sr < 0 || sr >= comp_rows) continue;
        size_t flen = 0;
        for (int col = 0; col < vis_cols; col++) {
            int sc = x + col;
            if (sc < 0 || sc >= comp_cols) continue;
            const struct backmux_cell *cell = &frame[(size_t)sr * (size_t)comp_cols + (size_t)sc];
            if (cell->width == 0) continue;
            int w = cell->width == 2 ? 2 : 1;
            char u[BACKMUX_CELL_UTF8];
            size_t ulen = cell->ch ? backmux_cell_utf8(cell, u) : 1;
            if (!cell->ch) u[0] = ' ';
            if (flen + 16 >= sizeof(folded)) break;
            char piece[32];
            size_t plen = play_search_fold(u, ulen, piece, sizeof(piece), NULL, 0);
            if (plen == 1 && piece[0] == ' ' && (flen == 0 || folded[flen - 1] == ' ')) continue;
            for (size_t k = 0; k < plen && flen + 1 < sizeof(folded); k++) {
                col_start[flen] = col;
                col_end[flen] = col + w;
                folded[flen++] = piece[k];
            }
        }
        folded[flen] = '\0';
        if (flen < nlen) continue;
        for (size_t pos = 0; pos + nlen <= flen;) {
            const char *hit = strstr(folded + pos, needle);
            if (!hit) break;
            size_t idx = (size_t)(hit - folded);
            int c0 = col_start[idx];
            int c1 = col_end[idx + nlen - 1];
            if (c1 > c0) comp_restyle(c, sr, x + c0, c1 - c0, &ST_MATCH_CELL, false);
            pos = idx + nlen;
        }
    }
}

static int display_width(const char *s, size_t len) {
    int w = 0;
    for (size_t i = 0; i < len;) {
        uint32_t cp;
        i += comp_utf8_next(s + i, len - i, &cp);
        w += cp < 128 ? 1 : backmux_char_width(cp);
    }
    return w;
}

static const char *tail_fitting(const char *s, int budget, bool *out_clipped) {
    size_t len = strlen(s);
    int w = display_width(s, len);
    *out_clipped = false;
    if (w <= budget) return s;
    *out_clipped = true;
    budget = budget > 1 ? budget - 1 : 0;
    while (len && w > budget) {
        uint32_t cp;
        size_t step = comp_utf8_next(s, len, &cp);
        w -= cp < 128 ? 1 : backmux_char_width(cp);
        s += step;
        len -= step;
    }
    return s;
}

void play_search_draw(struct play_search *s, struct compositor *c, int y, int x, int rows, int cols,
                      int r_off, int c_off, uint64_t at, uint64_t end) {
    s->box_w = s->box_h = 0;
    if (!s->open || rows < 2 || cols < 16) return;
    s->scope.center = at;
    if (s->worker && s->page.done && s->page.generation == s->generation &&
        (s->source_changed || s->scope.end != end)) {
        s->source_changed = false;
        s->scope.end = end;
        s->scope.center = at;
        th_search_source(s->worker, s->scope);
        s->page.done = false;
        th_search_edit(s->worker, s->query, 0, NULL, 20, ++s->generation);
    }

    int body_rows = rows - 1;
    int vis_rows = body_rows - (r_off > 0 ? 2 : 0);
    int vis_cols = cols - c_off;
    char needle[512];
    size_t nlen = play_search_fold(s->query, strlen(s->query), needle, sizeof(needle), NULL, 0);
    if (nlen > 0 && needle[nlen - 1] == ' ') needle[--nlen] = '\0';
    if (nlen > 0) highlight_visible_cells(c, y + r_off, x + c_off, vis_rows, vis_cols, needle, nlen);

    const bool waiting = !s->page.done || s->page.generation != s->generation;
    char status[40] = "";
    if (!s->worker) snprintf(status, sizeof(status), "Unavailable");
    else if (!s->query[0]) snprintf(status, sizeof(status), "Type to find");
    else if (waiting && !s->episode_count) snprintf(status, sizeof(status), "Scanning…");
    else if (s->page.failed) snprintf(status, sizeof(status), "Read error");
    else if (!s->episode_count) snprintf(status, sizeof(status), "No matches");
    else snprintf(status, sizeof(status), "%zu/%zu", s->episode_idx + 1, s->episode_count);

    bool compact_btns = cols < 48;
    const char *prev_lbl = compact_btns ? "[◀]" : "[◀ Prev]";
    const char *next_lbl = compact_btns ? "[▶]" : "[Next ▶]";
    const char *close_lbl = "[×]";
    int prev_w = display_width(prev_lbl, strlen(prev_lbl));
    int next_w = display_width(next_lbl, strlen(next_lbl));
    int close_w = display_width(close_lbl, strlen(close_lbl));
    int btns_total = prev_w + 1 + next_w + 1 + close_w;

    int max_w = cols >= 38 ? cols - 2 : cols;
    int q_w = display_width(s->query, strlen(s->query));
    int want_w = 9 + (q_w < 10 ? 10 : q_w) + 2 + btns_total + 2;
    if (want_w < 34) want_w = 34;
    if (want_w > 58) want_w = 58;
    int box_w = want_w < max_w ? want_w : max_w;
    int box_left_rel = cols - box_w - (cols >= 38 ? 1 : 0);
    if (box_left_rel < 0) box_left_rel = 0;
    int box_top_rel = r_off > 0 && body_rows >= 5 ? r_off : 0;
    bool framed = body_rows - box_top_rel >= 3 && box_w >= 24;

    s->box_left = box_left_rel;
    s->box_top = box_top_rel;
    s->box_w = box_w;
    s->box_h = framed ? 3 : 1;
    s->btn_row = framed ? box_top_rel + 1 : box_top_rel;

    int bx = x + box_left_rel, by = y + box_top_rel;
    if (framed) {
        comp_fill(c, by, bx, box_w, &ST_PS_BG);
        comp_fill(c, by + 1, bx, box_w, &ST_PS_BG);
        comp_fill(c, by + 2, bx, box_w, &ST_PS_BG);
        for (int i = 1; i < box_w - 1; i++) {
            comp_put(c, by, bx + i, 0x2500, &ST_PS_BORDER);
            comp_put(c, by + 2, bx + i, 0x2500, &ST_PS_BORDER);
        }
        comp_put(c, by, bx, 0x256d, &ST_PS_BORDER);
        comp_put(c, by, bx + box_w - 1, 0x256e, &ST_PS_BORDER);
        comp_put(c, by + 1, bx, 0x2502, &ST_PS_BORDER);
        comp_put(c, by + 1, bx + box_w - 1, 0x2502, &ST_PS_BORDER);
        comp_put(c, by + 2, bx, 0x2570, &ST_PS_BORDER);
        comp_put(c, by + 2, bx + box_w - 1, 0x256f, &ST_PS_BORDER);

        comp_text(c, by, bx + 2, box_w - 4, " Frame Search ", 14, &ST_PS_TITLE);
        int st_w = display_width(status, strlen(status));
        if (st_w + 4 < box_w - 14) {
            comp_put(c, by, bx + box_w - st_w - 4, ' ', &ST_PS_BG);
            comp_text(c, by, bx + box_w - st_w - 3, st_w, status, strlen(status), &ST_PS_TITLE);
            comp_put(c, by, bx + box_w - 3, ' ', &ST_PS_BG);
        }
        const char *hint = box_w >= 44 ? " Enter/▼ Next · ▲ Prev · ^G Play · Esc " : " Enter Next · Esc ";
        int hw = display_width(hint, strlen(hint));
        if (hw + 2 < box_w) comp_text(c, by + 2, bx + 2, box_w - 4, hint, strlen(hint), &ST_PS_HINT);
    } else {
        comp_fill(c, by, bx, box_w, &ST_PS_BG);
    }

    int ry = y + s->btn_row;
    int inner_l = framed ? 2 : 1;
    int inner_r = box_w - (framed ? 2 : 1);
    int btn_start = inner_r - btns_total;
    if (btn_start < inner_l + 6) btn_start = inner_l + 6;

    s->prev_x = box_left_rel + btn_start;
    s->prev_w = prev_w;
    s->next_x = s->prev_x + prev_w + 1;
    s->next_w = next_w;
    s->close_x = s->next_x + next_w + 1;
    s->close_w = close_w;

    const struct comp_style *nav_st = s->episode_count > 0 ? &ST_PS_BTN : &ST_PS_DIM;
    if (btn_start + btns_total <= inner_r) {
        comp_text(c, ry, x + s->prev_x, prev_w, prev_lbl, strlen(prev_lbl), nav_st);
        comp_text(c, ry, x + s->next_x, next_w, next_lbl, strlen(next_lbl), nav_st);
        comp_text(c, ry, x + s->close_x, close_w, close_lbl, strlen(close_lbl), &ST_PS_BTN);
    }

    int field_w = btn_start - inner_l - 1;
    if (field_w > 0) {
        comp_fill(c, ry, bx + inner_l, field_w, &ST_PS_INPUT);
        int used = comp_text(c, ry, bx + inner_l, field_w, "Find ", 5, &ST_PS_TITLE);
        int q_budget = field_w - used - 1;
        if (q_budget > 0) {
            bool clipped = false;
            const char *q_tail = tail_fitting(s->query, q_budget, &clipped);
            if (clipped) used += comp_text(c, ry, bx + inner_l + used, 1, "\xe2\x80\xa6", 3, &ST_PS_INPUT);
            used += comp_text(c, ry, bx + inner_l + used, field_w - used, q_tail, strlen(q_tail), &ST_PS_INPUT);
        }
        if (used < field_w) comp_put(c, ry, bx + inner_l + used, 0x258f, &ST_PS_TITLE);
    }
}
