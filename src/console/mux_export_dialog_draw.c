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

static void draw_actions(struct mux *m, struct export_dialog *dlg, int row, int x, int w) {
    bool short_buttons = w < 25;
    int left = x + (w - (short_buttons ? 16 : 21)) / 2;
    draw_button(m, dlg, EXF_SAVE, row, left, short_buttons ? "[Save]" : "[ Save ]");
    draw_button(m, dlg, EXF_CANCEL, row, left + (short_buttons ? 8 : 11), short_buttons ? "[Cancel]" : "[ Cancel ]");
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

    struct export_layout box = mux_export_dialog_layout(m);
    int w = box.width, h = box.height;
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

    char fname[sizeof(g->input) + 8];
    snprintf(fname, sizeof(fname), "%s%s", g->input, mux_export_suffix(m));
    mux_put(m, y + 2, x + 2, inner, "Filename", &ST_BOX);
    draw_text_field(m, want, dlg, EXF_FILENAME, y + 3, x + 2, inner, fname, g->input[0] ? g->cursor : 0);

    int browse_w = 12; /* "[ Browse… ]" = 11 cols + 1 gap */
    int dest_w = inner > browse_w + 6 ? inner - browse_w : inner;
    mux_put(m, y + 4, x + 2, inner, "Destination", &ST_BOX);
    draw_text_field(m, want, dlg, EXF_DEST, y + 5, x + 2, dest_w, dlg->dest, dlg->dest_cursor);
    if (dest_w < inner)
        draw_button(m, dlg, EXF_BROWSE, y + 5, x + 2 + dest_w + 1, "[ Browse\u2026 ]");

    if (box.compact) {
        if (has_crt && y + 6 < y + h - 1)
            draw_checkbox(m, dlg, EXF_CRT, y + 6, x + 2, inner, "CRT view", dlg->crt);
        if (g->status[0] && y + 7 < y + h - 1)
            mux_put(m, y + 7, x + 2, inner, g->status, &ST_BOX_DIM);
        if (y + 8 < y + h - 1) {
            draw_actions(m, dlg, y + 8, x, w);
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
        draw_actions(m, dlg, row, x, w);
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
    draw_checkbox(m, dlg, EXF_AUTOPLAY, y + 9, x + 17, inner - 15, "Autoplay", dlg->autoplay);
    draw_checkbox(m, dlg, EXF_LOOP, y + 9, x + 32, inner - 30, "Loop playback", dlg->loop);
    draw_rule(m, y + 10, x + 2, inner, "Include with terminal");
    draw_checkbox(m, dlg, EXF_CLASSIC, y + 11, x + 2, 16, "Classic 4:3", dlg->classic);
    draw_checkbox(m, dlg, EXF_STUDIO, y + 11, x + 19, 15, "Studio 4:3", dlg->studio);
    draw_checkbox(m, dlg, EXF_WIDE, y + 11, x + 35, inner - 33, "Wide 16:9", dlg->wide);
    draw_checkbox(m, dlg, EXF_FILTER, y + 16, x + 2 + inner / 2, inner / 2, "Include search", dlg->filter);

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

    if (!g->status[0]) {
        draw_checkbox(m, dlg, EXF_LCD, y + 17, x + 2, 13, "LCD", dlg->lcd);
        draw_checkbox(m, dlg, EXF_POINTER, y + 17, x + 15, 17, "Pointer", dlg->pointer);
        draw_checkbox(m, dlg, EXF_STREAM, y + 17, x + 32, inner - 30, "Live client", dlg->stream);
    }
    if (g->status[0]) mux_put(m, y + 17, x + 2, inner, g->status, &ST_HEAD);
    draw_actions(m, dlg, y + 18, x, w);
}
