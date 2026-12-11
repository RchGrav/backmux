/* console/folder_browser_draw.c - drawing for the reusable Select Folder and
 * New Folder dialogs (folder_browser.h). */
#include "folder_browser.h"
#include "mux_field.h"

static void put_button(struct mux *m, int y, int x, const char *label, bool focused, struct folder_rect *rect) {
    int w = mux_text_cols(label);
    const struct comp_style *st = focused ? &ST_SEL : &ST_BOX;
    comp_fill(m->comp, y, x, w, st);
    mux_put(m, y, x, w, label, st);
    rect->y = y;
    rect->x = x;
    rect->w = w;
    rect->h = 1;
}

static void put_path_tail(struct mux *m, int y, int x, int w, const char *path, const struct comp_style *st) {
    if (mux_text_cols(path) <= w) {
        mux_put(m, y, x, w, path, st);
        return;
    }
    const char *p = path;
    while (*p && mux_text_cols(p) > w - 1) {
        p++;
        while ((*p & 0xc0) == 0x80) p++;
    }
    mux_put(m, y, x, 1, "\u2026", st);
    mux_put(m, y, x + 1, w - 1, p, st);
}

static void draw_new_folder(struct folder_browser *fb, struct mux *m, struct comp_want *want) {
    int w = m->tcols > 58 ? 56 : m->tcols - 2;
    int h = 11;
    if (w < 26 || m->arows < h) return;
    int y = (m->arows - h) / 2, x = (m->tcols - w) / 2, inner = w - 4;
    const char *hint = w >= 42 ? "Tab Field  Enter Create  Esc Cancel" : "Enter  Esc";
    mux_draw_frame(m, y, x, h, w, "New Folder", hint);
    mux_put(m, y + 2, x + 2, inner, "Create a folder in", &ST_HEAD);
    put_path_tail(m, y + 3, x + 2, inner, fb->dir, &ST_BOX_DIM);
    mux_put(m, y + 5, x + 2, inner, "Folder name", &ST_HEAD);
    fb->rect_new_input = (struct folder_rect){y + 6, x + 2, inner, 1};
    if (fb->new_focus == FB_NEW_INPUT) {
        comp_fill(m->comp, y + 6, x + 2, inner, &ST_NB_EDIT);
        mux_field_draw(m, want, y + 6, x + 2, inner, fb->new_name, fb->new_cursor, &ST_NB_EDIT);
    } else {
        comp_fill(m->comp, y + 6, x + 2, inner, &ST_BOX);
        mux_put(m, y + 6, x + 2, inner, fb->new_name, &ST_BOX);
    }
    if (fb->new_error[0]) mux_put(m, y + 7, x + 2, inner, fb->new_error, &ST_HEAD);
    int bx = x + (w - 24) / 2;
    if (bx < x + 2) bx = x + 2;
    put_button(m, y + 9, bx, "[ Create ]", fb->new_focus == FB_NEW_CREATE, &fb->rect_new_create);
    put_button(m, y + 9, bx + 14, "[ Cancel ]", fb->new_focus == FB_NEW_CANCEL, &fb->rect_new_cancel);
}

void folder_browser_draw(struct folder_browser *fb, struct mux *m, struct comp_want *want) {
    if (!fb || !fb->open) return;
    want->mouse = BACKMUX_MOUSE_DRAG;
    want->cursor_visible = false;
    fb->rect_loc = fb->rect_list = fb->rect_hidden = (struct folder_rect){0};
    fb->rect_new = fb->rect_select = fb->rect_cancel = (struct folder_rect){0};
    fb->rect_new_input = fb->rect_new_create = fb->rect_new_cancel = (struct folder_rect){0};

    int w = m->tcols > 62 ? 60 : m->tcols - 2;
    int h = m->arows > 20 ? 18 : m->arows - 2;
    if (w < 30 || h < 13) return;
    int y = (m->arows - h) / 2, x = (m->tcols - w) / 2, inner = w - 4;
    const char *hint = w < 44 ? "Tab  Enter  Esc"
                       : fb->focus == FB_FOCUS_LOCATION ? "Tab Complete  Enter Go  Esc Cancel"
                       : fb->focus == FB_FOCUS_LIST ? "Tab Field  Enter Open  Esc Cancel"
                       : fb->focus == FB_FOCUS_HIDDEN ? "Tab Field  Space Toggle  Esc Cancel"
                       : "Tab Field  Enter Activate  Esc Cancel";
    mux_draw_frame(m, y, x, h, w, "Select Folder", hint);

    mux_put(m, y + 2, x + 2, inner, "Location", &ST_HEAD);
    fb->rect_loc = (struct folder_rect){y + 3, x + 2, inner, 1};
    if (fb->focus == FB_FOCUS_LOCATION && !fb->new_open) {
        comp_fill(m->comp, y + 3, x + 2, inner, &ST_NB_EDIT);
        mux_field_draw(m, want, y + 3, x + 2, inner, fb->location, fb->loc_cursor, &ST_NB_EDIT);
    } else {
        comp_fill(m->comp, y + 3, x + 2, inner, &ST_BOX);
        put_path_tail(m, y + 3, x + 2, inner, fb->location, &ST_BOX);
    }

    int list_y = y + 5, list_h = h - 10;
    if (list_h < 2) list_h = 2;
    fb->rect_list = (struct folder_rect){list_y, x + 2, inner, list_h};
    if (fb->count <= (size_t)list_h) fb->scroll = 0;
    else if (fb->scroll + (size_t)list_h > fb->count) fb->scroll = fb->count - (size_t)list_h;
    if (fb->selected < fb->scroll) fb->scroll = fb->selected;
    else if (fb->selected >= fb->scroll + (size_t)list_h) fb->scroll = fb->selected - (size_t)list_h + 1;

    for (int i = 0; i < list_h; i++) {
        size_t idx = fb->scroll + (size_t)i;
        bool sel = fb->count > 0 && idx == fb->selected;
        const struct comp_style *st = sel && fb->focus == FB_FOCUS_LIST ? &ST_SEL
                                      : sel ? &ST_HEAD : &ST_BOX;
        comp_fill(m->comp, list_y + i, x + 2, inner, st);
        if (idx >= fb->count) continue;
        char line[BACKMUX_PATH_MAX + 8];
        if (!strcmp(fb->entries[idx], "..")) snprintf(line, sizeof(line), "..");
        else snprintf(line, sizeof(line), "\u25b8 %s", fb->entries[idx]);
        mux_put(m, list_y + i, x + 2, inner, line, st);
    }

    int hidden_y = list_y + list_h + 1;
    const char *hlabel = fb->show_hidden ? "[x] Show hidden folders" : "[ ] Show hidden folders";
    const struct comp_style *hst = fb->focus == FB_FOCUS_HIDDEN ? &ST_SEL : &ST_BOX;
    int hw = mux_text_cols(hlabel);
    comp_fill(m->comp, hidden_y, x + 2, hw, hst);
    mux_put(m, hidden_y, x + 2, inner, hlabel, hst);
    fb->rect_hidden = (struct folder_rect){hidden_y, x + 2, hw, 1};

    int btn_y = hidden_y + 2;
    if (btn_y < y + h - 1) {
        const char *new_lbl = inner >= 38 ? "[ New Folder ]" : inner >= 29 ? "[ New ]" : "[New]";
        const char *sel_lbl = inner >= 29 ? "[ Select ]" : "[Select]";
        const char *can_lbl = inner >= 29 ? "[ Cancel ]" : "[Cancel]";
        int new_w = mux_text_cols(new_lbl);
        int sel_w = mux_text_cols(sel_lbl);
        int can_w = mux_text_cols(can_lbl);
        int gap = (inner - new_w - sel_w - can_w) / 2;
        if (gap < 1) gap = 1;
        int new_x = x + 2;
        int sel_x = new_x + new_w + gap;
        int can_x = x + 2 + inner - can_w;
        if (can_x < sel_x + sel_w + 1) can_x = sel_x + sel_w + 1;
        put_button(m, btn_y, new_x, new_lbl, fb->focus == FB_FOCUS_NEW, &fb->rect_new);
        put_button(m, btn_y, sel_x, sel_lbl, fb->focus == FB_FOCUS_SELECT, &fb->rect_select);
        put_button(m, btn_y, can_x, can_lbl, fb->focus == FB_FOCUS_CANCEL, &fb->rect_cancel);
    }

    if (fb->status[0] && hidden_y + 1 < btn_y)
        mux_put(m, hidden_y + 1, x + 2, inner, fb->status, &ST_BOX_DIM);

    if (fb->new_open) draw_new_folder(fb, m, want);
}
