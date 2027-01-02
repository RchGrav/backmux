/* console/mux_display_mode.c - Receiving-side Display Mode adapter (Mode 1 / 2 / 3)
 * backed by pure Blood (`blood/receiver/src/{cell_wrap,cell_projection}.blood`). */
#include "mux.h"
#include "mux_display_mode.h"
#include "backmux/app.h"

struct bm_resolved_pane_mode {
    uint8_t mode;
    uint8_t pad;
    uint16_t target_pty_cols;
    uint16_t target_pty_rows;
    bool lock_pty_size;
};

extern struct bm_resolved_pane_mode bm_blood_resolve_display_mode(
    bool is_llm_harness, uint8_t user_mode_override, uint16_t user_cols, uint16_t user_rows,
    uint16_t default_llm_cols, uint16_t default_llm_rows, uint16_t viewport_cols, uint16_t viewport_rows);
extern uint64_t bm_blood_projector_new(void);
extern void bm_blood_projector_free(uint64_t h);
extern int32_t bm_blood_projector_project_mode3(
    uint64_t h, const struct backmux_cell *src_cells, size_t src_len, uint16_t src_rows, uint16_t src_cols,
    const uint8_t *row_wrapped, size_t row_wrapped_len, uint8_t proj_flags, uint16_t cursor_row, uint16_t cursor_col,
    uint16_t view_rows, uint16_t view_cols, uint16_t *out_cr, uint16_t *out_cc, uint8_t *out_cv);
extern int32_t bm_blood_projector_copy_cells(uint64_t h, struct backmux_cell *out_cells, size_t out_len);
extern bool bm_blood_projector_map_mouse(uint64_t h, int32_t vis_row, int32_t vis_col, uint16_t *sr, uint16_t *sc);
extern int32_t bm_blood_projector_copy_meta(
    uint64_t h, uint8_t *wraps, size_t wlen, uint16_t *gutter, size_t glen, uint16_t *cend, size_t clen);

static uint8_t parse_mode_token(const char *s) {
    if (!s || !*s || !strcmp(s, "auto") || !strcmp(s, "0")) return BM_DMODE_AUTO;
    if (!strcmp(s, "1") || !strcmp(s, "viewport") || !strcmp(s, "fit")) return BM_DMODE_VIEWPORT;
    if (!strcmp(s, "2") || !strcmp(s, "pin") || !strcmp(s, "lower-left")) return BM_DMODE_LOWER_LEFT;
    if (!strcmp(s, "3") || !strcmp(s, "behavioral")) return BM_DMODE_BEHAVIORAL;
    return BM_DMODE_AUTO;
}

static void load_display_defaults(uint8_t *cfg_mode, uint16_t *llm_cols, uint16_t *llm_rows) {
    *cfg_mode = BM_DMODE_AUTO;
    *llm_cols = 160;
    *llm_rows = 48;
    const char *env_m = getenv("BACKMUX_DISPLAY_MODE");
    if (env_m && *env_m) *cfg_mode = parse_mode_token(env_m);
    const char *home = backmux_console_home();
    if (!home) return;
    char val[64];
    if ((!env_m || !*env_m) && backmux_settings_get(home, "display-mode", val, sizeof(val)) == 0)
        *cfg_mode = parse_mode_token(val);
    if (backmux_settings_get(home, "llm-size", val, sizeof(val)) == 0) {
        int c = 0, r = 0;
        if ((sscanf(val, "%d %d", &c, &r) == 2 || sscanf(val, "%dx%d", &c, &r) == 2) &&
            backmux_term_size_valid(c, r)) {
            *llm_cols = (uint16_t)c;
            *llm_rows = (uint16_t)r;
        }
    }
}

void mux_pane_display_free(struct pane *p) {
    if (p && p->projector) {
        bm_blood_projector_free(p->projector);
        p->projector = 0;
    }
}

void mux_pane_send_fixed_size(struct pane *p, uint16_t rows, uint16_t cols) {
    if (!p || p->rfd < 0 || p->ended || rows < 1 || cols < 1) return;
    p->logical_rows = rows;
    p->logical_cols = cols;
    unsigned char payload[4];
    console_store_be16(payload, rows);
    console_store_be16(payload + 2, cols);
    if (p->pane_v2) {
        (void)mux_pane_frame(p, CONSOLE_FRAME_SET_FIXED, payload, sizeof(payload));
        p->size_fixed = true;
    } else {
        int r0 = 0, c0 = 0;
        backmux_screen_size(p->scr, &r0, &c0);
        if (r0 != (int)rows || c0 != (int)cols) {
            backmux_screen_resize(p->scr, (int)rows, (int)cols);
            (void)mux_pane_frame(p, CONSOLE_FRAME_RESIZE, payload, sizeof(payload));
        }
    }
}

void mux_pane_sync_display_mode(struct mux *m, struct pane *p, const struct backmux_run_record *rec) {
    if (!m || !p || p->ended) return;
    bool is_llm = mux_pane_harness(p)[0] != '\0';
    uint8_t cfg_mode = BM_DMODE_AUTO;
    uint16_t llm_cols = 160, llm_rows = 48;
    load_display_defaults(&cfg_mode, &llm_cols, &llm_rows);

    uint8_t eff_override = p->user_display_mode ? p->user_display_mode : cfg_mode;
    char rec_agent[AGENT_NAME_MAX] = "";
    bool rec_is_llm = rec && backmux_agent_of_record(rec, rec_agent, sizeof(rec_agent)) && rec_agent[0] != '\0';
    bool use_rec_size = rec_is_llm || eff_override == BM_DMODE_LOWER_LEFT || eff_override == BM_DMODE_BEHAVIORAL;
    uint16_t ucols = p->user_logical_size ? p->logical_cols
                   : (use_rec_size && rec && rec->recipe.has_size && rec->recipe.size_cols > 0 ? (uint16_t)rec->recipe.size_cols : 0);
    uint16_t urows = p->user_logical_size ? p->logical_rows
                   : (use_rec_size && rec && rec->recipe.has_size && rec->recipe.size_rows > 0 ? (uint16_t)rec->recipe.size_rows : 0);
    uint16_t vc = p->cols > 0 ? (uint16_t)p->cols : 80;
    uint16_t vr = p->rows > 0 ? (uint16_t)p->rows : 24;

    struct bm_resolved_pane_mode res = bm_blood_resolve_display_mode(
        is_llm, eff_override, ucols, urows, llm_cols, llm_rows, vc, vr);

    uint8_t prev_mode = p->display_mode;
    p->display_mode = res.mode;
    if (res.mode == BM_DMODE_BEHAVIORAL) {
        p->pan_right = p->pan_up = 0;
        p->pan_bar_until = 0;
    }
    if (res.mode == BM_DMODE_BEHAVIORAL && !p->user_display_mode && is_llm) {
        p->auto_llm_mode = true;
        if (p->logical_cols != res.target_pty_cols || p->logical_rows != res.target_pty_rows || !p->size_fixed) {
            mux_pane_send_fixed_size(p, res.target_pty_rows, res.target_pty_cols);
            m->dirty = true;
        }
    } else if (res.mode == BM_DMODE_VIEWPORT && p->auto_llm_mode && !p->user_display_mode && !is_llm) {
        p->auto_llm_mode = false;
        mux_pane_elect_fit(m, p);
        m->dirty = true;
    } else if (res.lock_pty_size && res.target_pty_cols > 0 && res.target_pty_rows > 0 &&
               (prev_mode != res.mode || (!p->size_fixed && p->logical_cols == 0))) {
        mux_pane_send_fixed_size(p, res.target_pty_rows, res.target_pty_cols);
        m->dirty = true;
    }
    if (prev_mode != p->display_mode) m->dirty = true;
}

static bool run_mode3_project(struct pane *p, const struct backmux_snapshot *snap, uint16_t vrows, uint16_t vcols) {
    if (!p || !snap || !snap->cells || snap->rows < 1 || snap->cols < 1 || vrows < 1 || vcols < 1) return false;
    if (!p->projector) p->projector = bm_blood_projector_new();
    if (!p->projector) return false;

    uint8_t wraps_stack[256];
    uint8_t *wraps = snap->rows <= 256 ? wraps_stack : calloc(snap->rows, 1);
    if (!wraps) return false;
    for (int r = 0; r < snap->rows; r++)
        wraps[r] = backmux_screen_row_continues(p->scr, r) ? 1 : 0;

    uint8_t flags = (snap->modes.alt_screen ? 1u : 0u) | (snap->modes.cursor_visible ? 2u : 0u);
    uint16_t cr = 0, cc = 0;
    uint8_t cv = 0;
    int32_t rc = bm_blood_projector_project_mode3(
        p->projector, snap->cells, (size_t)snap->rows * (size_t)snap->cols,
        snap->rows, snap->cols, wraps, (size_t)snap->rows, flags,
        snap->cursor_row, snap->cursor_col, vrows, vcols, &cr, &cc, &cv);
    if (wraps != wraps_stack) free(wraps);
    if (rc != 0) return false;
    p->vis_cursor_row = cr;
    p->vis_cursor_col = cc;
    p->vis_cursor_visible = cv != 0;
    return true;
}

bool mux_display_mode_blit(struct mux *m, struct pane *p, const struct backmux_snapshot *snap) {
    if (!m || !m->comp || !p || p->display_mode != BM_DMODE_BEHAVIORAL || p->rows <= 0 || p->cols <= 0)
        return false;
    uint16_t vrows = (uint16_t)p->rows, vcols = (uint16_t)p->cols;
    if (!run_mode3_project(p, snap, vrows, vcols)) return false;

    size_t total = (size_t)vrows * (size_t)vcols;
    struct backmux_cell *buf = malloc(total * sizeof(*buf));
    if (!buf) return false;
    if (bm_blood_projector_copy_cells(p->projector, buf, total) != 0) {
        free(buf);
        return false;
    }
    struct backmux_snapshot proj = {.rows = vrows, .cols = vcols, .cells = buf};
    comp_blit(m->comp, &proj, p->row, p->col, p->rows, p->cols);
    free(buf);
    return true;
}

bool mux_display_mode_cursor(const struct pane *p, struct comp_want *want) {
    if (!p || !want || p->display_mode != BM_DMODE_BEHAVIORAL || !p->projector) return false;
    if (p->vis_cursor_visible && p->vis_cursor_row < (uint16_t)p->rows && p->vis_cursor_col < (uint16_t)p->cols) {
        want->cursor_row = p->row + (int)p->vis_cursor_row;
        want->cursor_col = p->col + (int)p->vis_cursor_col;
        want->cursor_visible = true;
    } else {
        want->cursor_visible = false;
    }
    return true;
}

bool mux_display_mode_map_mouse(const struct pane *p, int prow, int pcol, uint16_t *src_row, uint16_t *src_col) {
    if (!p || p->display_mode != BM_DMODE_BEHAVIORAL || !p->projector) return false;
    return bm_blood_projector_map_mouse(p->projector, prow, pcol, src_row, src_col);
}

bool mux_display_mode_copy_snapshot(struct pane *p, struct backmux_snapshot *out,
                                    uint8_t **wraps_out, uint16_t **gutter_out, uint16_t **content_end_out) {
    if (!p || p->display_mode != BM_DMODE_BEHAVIORAL || p->rows <= 0 || p->cols <= 0) return false;
    struct backmux_snapshot raw = {0};
    if (backmux_screen_snapshot(p->scr, &raw) != 0) return false;
    uint16_t vr = (uint16_t)p->rows, vc = (uint16_t)p->cols;
    bool ok = run_mode3_project(p, &raw, vr, vc);
    backmux_snapshot_free(&raw);
    if (!ok) return false;
    size_t total = (size_t)vr * (size_t)vc;
    struct backmux_cell *cells = calloc(total, sizeof(*cells));
    uint8_t *wraps = calloc(vr, sizeof(*wraps));
    uint16_t *gutter = calloc(vr, sizeof(*gutter));
    uint16_t *cend = calloc(vr, sizeof(*cend));
    if (!cells || !wraps || !gutter || !cend ||
        bm_blood_projector_copy_cells(p->projector, cells, total) != 0 ||
        bm_blood_projector_copy_meta(p->projector, wraps, vr, gutter, vr, cend, vr) != 0) {
        free(cells); free(wraps); free(gutter); free(cend);
        return false;
    }
    memset(out, 0, sizeof(*out));
    out->rows = vr;
    out->cols = vc;
    out->cells = cells;
    *wraps_out = wraps;
    *gutter_out = gutter;
    *content_end_out = cend;
    return true;
}

void mux_display_mode_follow_cursor(struct pane *p) {
    if (!p || p->display_mode != BM_DMODE_LOWER_LEFT || !p->cursor_follow_pan || !p->keystroke_pan_pending)
        return;
    p->keystroke_pan_pending = false;
    uint64_t rid;
    const struct backmux_snapshot *snap = backmux_screen_view(p->scr, &rid);
    if (!snap || p->cols <= 0 || p->rows <= 0) return;
    uint16_t keep_up = p->pan_up;
    bm_viewport_reveal_cursor(snap->cols, snap->rows, (uint16_t)p->cols, (uint16_t)p->rows,
                              snap->cursor_col, snap->cursor_row, &p->pan_right, &keep_up);
}

int mux_display_mode_control(struct mux *m, struct pane *p, const char *cmd, char *why, size_t cap) {
    if (!strcmp(cmd, "follow,on")) {
        p->cursor_follow_pan = true;
        return 0;
    }
    if (!strcmp(cmd, "follow,off")) {
        p->cursor_follow_pan = false;
        return 0;
    }
    int cols = 0, rows = 0, mode_n = 0;
    char extra = 0;
    if (sscanf(cmd, "size,%9d,%9d%c", &cols, &rows, &extra) == 2) {
        if (!backmux_term_size_valid(cols, rows)) {
            snprintf(why, cap, "Invalid logical size.");
            return -1;
        }
        p->user_logical_size = true;
        if (p->display_mode == BM_DMODE_VIEWPORT) {
            p->display_mode = BM_DMODE_LOWER_LEFT;
            p->user_display_mode = BM_DMODE_LOWER_LEFT;
        }
        mux_pane_send_fixed_size(p, (uint16_t)rows, (uint16_t)cols);
        m->dirty = true;
        mux_render(m);
        return 0;
    }
    if (sscanf(cmd, "mode,%9d,%9d,%9d%c", &mode_n, &cols, &rows, &extra) == 3) {
        if (mode_n < 1 || mode_n > 3 || !backmux_term_size_valid(cols, rows)) {
            snprintf(why, cap, "Invalid mode or logical size.");
            return -1;
        }
        p->user_display_mode = (uint8_t)mode_n;
        p->display_mode = (uint8_t)mode_n;
        if (mode_n == BM_DMODE_VIEWPORT) {
            p->user_logical_size = false;
            mux_pane_elect_fit(m, p);
        } else {
            p->user_logical_size = true;
            mux_pane_send_fixed_size(p, (uint16_t)rows, (uint16_t)cols);
        }
        m->dirty = true;
        mux_render(m);
        return 0;
    }
    if (!strncmp(cmd, "mode,", 5)) {
        const char *tok = cmd + 5;
        if (!strcmp(tok, "auto")) {
            p->user_display_mode = BM_DMODE_AUTO;
            p->user_logical_size = false;
            mux_pane_identify(m, p);
            m->dirty = true;
            mux_render(m);
            return 0;
        }
        uint8_t dm = parse_mode_token(tok);
        if (dm == BM_DMODE_AUTO) {
            snprintf(why, cap, "Unknown display mode.");
            return -1;
        }
        p->user_display_mode = dm;
        p->display_mode = dm;
        if (dm == BM_DMODE_VIEWPORT) {
            mux_pane_elect_fit(m, p);
        } else {
            uint16_t tc = p->logical_cols ? p->logical_cols : (dm == BM_DMODE_BEHAVIORAL ? 160 : (uint16_t)p->cols);
            uint16_t tr = p->logical_rows ? p->logical_rows : (dm == BM_DMODE_BEHAVIORAL ? 48 : (uint16_t)p->rows);
            mux_pane_send_fixed_size(p, tr, tc);
        }
        m->dirty = true;
        mux_render(m);
        return 0;
    }
    return 1; /* not handled */
}
