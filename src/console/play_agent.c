/* console/play_agent.c - Agent View ruler framing, cyan mouse overlay,
 * and shared large timecode overlay for native recording playback. */
#include "play_agent.h"

static const struct comp_style ST_PLAY_BIG = {0, 231, -1};
static const struct comp_style ST_RULER_BG = {0, 248, 236};
static const struct comp_style ST_RULER_DIM = {0, 241, 236};
static const struct comp_style ST_RULER_CUR = {BACKMUX_ATTR_BOLD, 196, 236};
static const struct comp_style ST_RULER_MOUSE = {BACKMUX_ATTR_BOLD, 51, 236};
static const struct comp_style ST_AGENT_FOOT = {0, 252, 235};
static const struct comp_style ST_AGENT_MOUSE = {BACKMUX_ATTR_BOLD | BACKMUX_ATTR_UNDERLINE, 16, 51};

const struct backmux_big_font *play_big_clock_font(int rows, int cols, uint64_t elapsed_ns, char text[16]) {
    if (rows < BACKMUX_BIG_ROWS + 3) return NULL;
    backmux_timecode(elapsed_ns / 1000, text);
    return backmux_big_fit(text, (size_t)cols);
}

void play_big_clock_draw(struct compositor *comp, int row, int col, int rows, int cols, uint64_t elapsed_ns) {
    char text[16];
    const struct backmux_big_font *f = play_big_clock_font(rows, cols, elapsed_ns, text);
    if (!f) return;
    int top = row + (rows - 1 - BACKMUX_BIG_ROWS) / 2;
    int left = col + (cols - (int)backmux_big_width(f, text)) / 2;
    for (int r = -1; r <= BACKMUX_BIG_ROWS; r++)
        if (top + r >= row) comp_fill(comp, top + r, col, cols, &ST_PLAY_BIG);
    int x = left;
    for (size_t i = 0; text[i]; i++) {
        const char *const *glyph = f->glyphs[text[i] == ':' ? 10 : text[i] - '0'];
        for (int r = 0; r < BACKMUX_BIG_ROWS; r++)
            for (int c = 0; glyph[r][c]; c++)
                if (glyph[r][c] == '#') comp_text(comp, top + r, x + c, 1, "\xe2\x96\x88", 3, &ST_PLAY_BIG);
        x += (int)((text[i] == ':' ? f->colon : f->digit) + f->gap);
    }
}

bool play_agent_enabled(int body_rows, int cols) { return body_rows >= 9 && cols >= 24; }

int play_agent_left_w(int body_rows) {
    int inner = body_rows > 2 ? body_rows - 2 : 1;
    return inner >= 1000 ? 5 : 4;
}

void play_agent_content_size(bool agent_view, int body_rows, int cols, int *out_rows, int *out_cols) {
    if (agent_view && play_agent_enabled(body_rows, cols)) {
        int lw = play_agent_left_w(body_rows);
        *out_rows = body_rows - 2;
        *out_cols = cols - lw;
    } else {
        *out_rows = body_rows;
        *out_cols = cols;
    }
}

static bool sample_mouse(th_play *play, uint64_t at_ns, int rows, int cols, th_play_mouse_sample *out) {
    memset(out, 0, sizeof(*out));
    if (!play) return false;
    if (th_play_mouse(play, at_ns, out) != TH_OK || !out->valid) return false;
    return out->row < (uint16_t)rows && out->col < (uint16_t)cols;
}

void play_agent_mouse_overlay(struct compositor *comp, th_play *play, uint64_t at_ns,
                              int row, int col, int rows, int cols) {
    th_play_mouse_sample ms;
    if (rows <= 0 || cols <= 0 || !sample_mouse(play, at_ns, rows, cols, &ms)) return;
    comp_restyle(comp, row + (int)ms.row, col + (int)ms.col, 1, &ST_AGENT_MOUSE, false);
}

bool play_agent_blit(struct compositor *comp, const struct backmux_snapshot *frame, const th_cursor *cursor,
                     th_play *play, uint64_t at_ns, int row, int col, int body_rows, int cols,
                     bool agent_view, int *row_off, int *col_off) {
    if (row_off) *row_off = 0;
    if (col_off) *col_off = 0;
    if (!agent_view || !play_agent_enabled(body_rows, cols)) {
        comp_blit(comp, frame, row, col, body_rows, cols);
        play_agent_mouse_overlay(comp, play, at_ns, row, col, body_rows, cols);
        return false;
    }
    int lw = play_agent_left_w(body_rows);
    int inner_rows = body_rows - 2;
    int inner_cols = cols - lw;
    int vx = col + lw;
    int vy = row + 1;

    int cur_r = cursor ? (int)cursor->row : -1;
    int cur_c = cursor ? (int)cursor->column : -1;
    if (cur_r < 0 || cur_r >= inner_rows) cur_r = -1;
    if (cur_c < 0 || cur_c >= inner_cols) cur_c = -1;

    th_play_mouse_sample ms;
    bool has_mouse = sample_mouse(play, at_ns, inner_rows, inner_cols, &ms);
    int m_r = has_mouse ? (int)ms.row : -1;
    int m_c = has_mouse ? (int)ms.col : -1;

    /* Top column ruler. */
    comp_fill(comp, row, col, cols, &ST_RULER_BG);
    for (int c = 0; c < inner_cols; c++) {
        uint32_t tick = (c % 10 == 0) ? '0' + ((c / 10) % 10) : (c % 5 == 0) ? '|' : '.';
        const struct comp_style *st = (c == cur_c) ? &ST_RULER_CUR
                                    : (c == m_c)   ? &ST_RULER_MOUSE
                                    : (c % 10 == 0) ? &ST_RULER_BG
                                                    : &ST_RULER_DIM;
        if (c == cur_c || c == m_c) tick = 'v';
        comp_put(comp, row, vx + c, tick, st);
    }

    /* Left row ruler (numbers right-aligned before a divider). */
    for (int r = 0; r < inner_rows; r++) {
        char num[16];
        int nw = lw - 1;
        snprintf(num, sizeof(num), "%*d", nw, r);
        const struct comp_style *st = (r == cur_r) ? &ST_RULER_CUR
                                    : (r == m_r)   ? &ST_RULER_MOUSE
                                                   : &ST_RULER_BG;
        comp_fill(comp, vy + r, col, lw, st);
        comp_text(comp, vy + r, col, nw, num, strlen(num), st);
        comp_put(comp, vy + r, vx - 1, 0x2502, (r == cur_r || r == m_r) ? st : &ST_RULER_DIM);
    }

    /* Inset viewport + cyan mouse cell accent. */
    comp_blit(comp, frame, vy, vx, inner_rows, inner_cols);
    if (has_mouse) comp_restyle(comp, vy + m_r, vx + m_c, 1, &ST_AGENT_MOUSE, false);

    /* Status footer matching Backmux screenshot wording. */
    int foot_row = row + body_rows - 1;
    comp_fill(comp, foot_row, col, cols, &ST_AGENT_FOOT);
    char foot[160];
    if (has_mouse) {
        snprintf(foot, sizeof(foot), "CURSOR: col %d, row %d   SIZE: %dx%d   MOUSE: col %d, row %d",
                 cur_c < 0 ? 0 : cur_c, cur_r < 0 ? 0 : cur_r,
                 (int)frame->cols, (int)frame->rows, m_c, m_r);
    } else {
        snprintf(foot, sizeof(foot), "CURSOR: col %d, row %d   SIZE: %dx%d",
                 cur_c < 0 ? 0 : cur_c, cur_r < 0 ? 0 : cur_r,
                 (int)frame->cols, (int)frame->rows);
    }
    comp_text(comp, foot_row, col, cols, foot, strlen(foot), &ST_AGENT_FOOT);

    if (row_off) *row_off = 1;
    if (col_off) *col_off = lw;
    return true;
}
