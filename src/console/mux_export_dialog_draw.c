/* console/mux_export_dialog_draw.c - Save Export dialog rendering,
 * supporting full HTML Playback Settings & Visible Player Controls as well
 * as MP4, Archive, Log, and compact small-terminal layouts. */
#include "mux_export_dialog.h"
#include "mux_manager.h"

static void draw_text_field(struct mux *m, struct comp_want *want, struct export_dialog *dlg,
                            enum export_field f, int y, int x, int w, const char *text, size_t cursor) {
    if (w < 2) return;
    dlg->rects[f] = (struct folder_rect){y, x, w, 1};
    if (dlg->focus == f && !dlg->browser.open) {
        comp_fill(m->comp, y, x, w, &ST_NB_EDIT);
        mux_field_draw(m, want, y, x, w, text, cursor, &ST_NB_EDIT);
    } else {
        comp_fill(m->comp, y, x, w, &ST_BOX);
        if (mux_text_cols(text) <= w) {
            mux_put(m, y, x, w, text, &ST_BOX);
        } else {
            const char *p = text;
            while (*p && mux_text_cols(p) > w - 1) {
                p++;
                while ((*p & 0xc0) == 0x80) p++;
            }
            mux_put(m, y, x, 1, "\u2026", &ST_BOX);
            mux_put(m, y, x + 1, w - 1, p, &ST_BOX);
        }
    }
}

static void draw_checkbox(struct mux *m, struct export_dialog *dlg, enum export_field f,
                          int y, int x, int max_w, const char *label, bool checked) {
    char buf[64];
    snprintf(buf, sizeof(buf), "[%c] %s", checked ? 'x' : ' ', label);
    int bw = mux_text_cols(buf);
    if (bw > max_w) bw = max_w;
    if (bw <= 0) return;
    const struct comp_style *st = dlg->focus == f ? &ST_SEL : &ST_BOX;
    comp_fill(m->comp, y, x, bw, st);
    mux_put(m, y, x, bw, buf, st);
    dlg->rects[f] = (struct folder_rect){y, x, bw, 1};
}

static void draw_button(struct mux *m, struct export_dialog *dlg, enum export_field f,
                        int y, int x, const char *label) {
    int bw = mux_text_cols(label);
    const struct comp_style *st = dlg->focus == f ? &ST_SEL : &ST_BOX;
    comp_fill(m->comp, y, x, bw, st);
    mux_put(m, y, x, bw, label, st);
    dlg->rects[f] = (struct folder_rect){y, x, bw, 1};
}

static void draw_rule(struct mux *m, int y, int x, int w, const char *title) {
    int used = mux_put(m, y, x, w, title, &ST_HEAD);
    if (used + 2 >= w) return;
    for (int i = used + 1; i < w; i++) mux_put(m, y, x + i, 1, "\u2500", &ST_BOX_DIM);
}

void mux_export_dialog_draw(struct mux *m, struct comp_want *want) {
    struct mux_manager *g = m->manager;
    struct export_dialog *dlg = &g->export_dlg;
    memset(dlg->rects, 0, sizeof(dlg->rects));
    if (dlg->browser.open) {
        folder_browser_draw(&dlg->browser, m, want);
        return;
    }
    enum export_kind kind = g->export_kind;
    bool is_html = kind == EXPORT_HTML;
    bool has_crt = kind <= EXPORT_VIDEO;
    want->mouse = BACKMUX_MOUSE_DRAG;

    int w = m->tcols > 68 ? 66 : m->tcols - 2;
    int full_h = is_html ? 20 : (has_crt ? 11 : 10);
    bool compact = m->arows < full_h || (is_html && w < 52);
    int h = compact ? (m->arows > 10 ? 10 : m->arows - 1) : full_h;
    if (w < 22 || h < 8) return;
    int y = (m->arows - h) / 2, x = (m->tcols - w) / 2, inner = w - 4;
    bool on_box = dlg->focus == EXF_CRT || dlg->focus == EXF_AUTOPLAY || dlg->focus == EXF_LOOP ||
                  (dlg->focus >= EXF_CTRL_PLAYBACK && dlg->focus <= EXF_CTRL_CRT);
    const char *hint = !has_crt ? (w >= 46 ? "Up/Down Field  Enter Save/Browse  Esc Back"
                                           : w >= 27 ? "Enter Save  Esc Back" : "Enter  Esc")
                       : w >= 56 ? (on_box ? "Up/Down Field  Space Toggle  Enter Save  Esc Back"
                                           : "Up/Down Field  Space Change  Enter Save  Esc Back")
                       : w >= 33 ? "Up/Down  Space  Enter  Esc"
                       : "Space Enter Esc";
    mux_draw_frame(m, y, x, h, w, "Save Export", hint);
    mux_put(m, y + 1, x + 2, inner, export_choices[kind].label, &ST_HEAD);

    const char *fname = g->input[0] ? g->input : export_choices[kind].filename;
    mux_put(m, y + 2, x + 2, inner, "Filename", &ST_BOX);
    draw_text_field(m, want, dlg, EXF_FILENAME, y + 3, x + 2, inner, fname, g->input[0] ? g->cursor : 0);

    int browse_w = 12; /* "[ Browse… ]" = 11 cols + 1 gap */
    int dest_w = inner > browse_w + 6 ? inner - browse_w : inner;
    mux_put(m, y + 4, x + 2, inner, "Destination", &ST_BOX);
    draw_text_field(m, want, dlg, EXF_DEST, y + 5, x + 2, dest_w, dlg->dest, dlg->dest_cursor);
    if (dest_w < inner)
        draw_button(m, dlg, EXF_BROWSE, y + 5, x + 2 + dest_w + 1, "[ Browse\u2026 ]");

    if (compact) {
        if (has_crt && y + 6 < y + h - 1)
            draw_checkbox(m, dlg, EXF_CRT, y + 6, x + 2, inner, "CRT view", dlg->crt);
        if (g->status[0] && y + 7 < y + h - 1)
            mux_put(m, y + 7, x + 2, inner, g->status, &ST_BOX_DIM);
        if (y + 8 < y + h - 1) {
            int bx = x + (w - 22) / 2;
            if (bx < x + 2) bx = x + 2;
            draw_button(m, dlg, EXF_SAVE, y + 8, bx, "[ Save ]");
            draw_button(m, dlg, EXF_CANCEL, y + 8, bx + 11, "[ Cancel ]");
        }
        return;
    }

    if (!is_html) {
        int row = y + 6;
        if (has_crt) {
            draw_checkbox(m, dlg, EXF_CRT, row++, x + 2, inner, "CRT view", dlg->crt);
        }
        const char *detail = g->status[0] ? g->status
                             : kind == EXPORT_VIDEO ? "Requires FFmpeg with libx264." : "Edit fields, then press Enter to save.";
        mux_put(m, row++, x + 2, inner, detail, &ST_BOX_DIM);
        int bx = x + (w - 22) / 2;
        if (bx < x + 2) bx = x + 2;
        draw_button(m, dlg, EXF_SAVE, row, bx, "[ Save ]");
        draw_button(m, dlg, EXF_CANCEL, row, bx + 11, "[ Cancel ]");
        return;
    }

    /* Full HTML Save Export layout. */
    draw_rule(m, y + 6, x + 2, inner, "Playback Settings");
    mux_put(m, y + 7, x + 2, 24, "Initial playback speed", &ST_BOX);
    draw_text_field(m, want, dlg, EXF_SPEED, y + 7, x + 27, 10, dlg->speed_text, dlg->speed_cursor);
    mux_put(m, y + 7, x + 38, 2, "\u00d7", &ST_BOX_DIM);
    mux_put(m, y + 8, x + 2, 24, "Initial font size", &ST_BOX);
    draw_text_field(m, want, dlg, EXF_FONT, y + 8, x + 27, 10, dlg->font_text, dlg->font_cursor);
    mux_put(m, y + 8, x + 38, inner - 36, "(8-128 or Fit)", &ST_BOX_DIM);

    draw_checkbox(m, dlg, EXF_CRT, y + 9, x + 2, inner, "CRT view", dlg->crt);
    draw_checkbox(m, dlg, EXF_AUTOPLAY, y + 10, x + 2, inner, "Autoplay", dlg->autoplay);
    draw_checkbox(m, dlg, EXF_LOOP, y + 11, x + 2, inner, "Loop playback", dlg->loop);

    draw_rule(m, y + 12, x + 2, inner, "Visible Player Controls");
    int col2 = x + 2 + inner / 2;
    int col_w = inner / 2 - 1;
    uint32_t c = dlg->controls;
    draw_checkbox(m, dlg, EXF_CTRL_PLAYBACK, y + 13, x + 2, col_w, "Playback controls", (c & BACKMUX_HTML_CTRL_PLAYBACK) != 0);
    draw_checkbox(m, dlg, EXF_CTRL_SCRUB, y + 13, col2, inner - inner / 2, "Scrubbing bar", (c & BACKMUX_HTML_CTRL_SCRUB) != 0);
    draw_checkbox(m, dlg, EXF_CTRL_SPEED, y + 14, x + 2, col_w, "Playback speed", (c & BACKMUX_HTML_CTRL_SPEED) != 0);
    draw_checkbox(m, dlg, EXF_CTRL_JOG, y + 14, col2, inner - inner / 2, "Jog control", (c & BACKMUX_HTML_CTRL_JOG) != 0);
    draw_checkbox(m, dlg, EXF_CTRL_FONT, y + 15, x + 2, col_w, "Font size", (c & BACKMUX_HTML_CTRL_FONT_SIZE) != 0);
    draw_checkbox(m, dlg, EXF_CTRL_TIME, y + 15, col2, inner - inner / 2, "Time display", (c & BACKMUX_HTML_CTRL_TIME) != 0);
    draw_checkbox(m, dlg, EXF_CTRL_CRT, y + 16, x + 2, col_w, "CRT control", (c & BACKMUX_HTML_CTRL_CRT) != 0);

    if (g->status[0]) mux_put(m, y + 17, x + 2, inner, g->status, &ST_HEAD);
    int bx = x + (w - 22) / 2;
    if (bx < x + 2) bx = x + 2;
    draw_button(m, dlg, EXF_SAVE, y + 18, bx, "[ Save ]");
    draw_button(m, dlg, EXF_CANCEL, y + 18, bx + 11, "[ Cancel ]");
}
