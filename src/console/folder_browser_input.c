/* console/folder_browser_input.c - keyboard and mouse input handling for the
 * reusable Select Folder and New Folder dialogs (folder_browser.h). */
#include "folder_browser.h"
#include "mux_field.h"
#include <string.h>

static void open_new_dialog(struct folder_browser *fb) {
    fb->new_open = true;
    fb->new_name[0] = '\0';
    fb->new_cursor = 0;
    fb->new_focus = FB_NEW_INPUT;
    fb->new_error[0] = '\0';
}

static void ensure_visible(struct folder_browser *fb) {
    size_t rows = fb->rect_list.h > 0 ? (size_t)fb->rect_list.h : 8;
    if (fb->selected < fb->scroll) fb->scroll = fb->selected;
    else if (fb->selected >= fb->scroll + rows) fb->scroll = fb->selected - rows + 1;
}

static void new_dialog_key(struct folder_browser *fb, const unsigned char *key, size_t len) {
    bool enter = len == 1 && (key[0] == '\r' || key[0] == '\n');
    bool esc = len == 1 && key[0] == 27;
    bool tab = len == 1 && key[0] == '\t';
    bool shift_tab = len == 3 && !memcmp(key, "\033[Z", 3);
    int mod = 0;
    char arrow = mux_arrow_of(key, len, &mod, false);
    if (esc) {
        fb->new_open = false;
        fb->new_error[0] = '\0';
        return;
    }
    if (tab || arrow == 'B' || (fb->new_focus != FB_NEW_INPUT && arrow == 'C')) {
        fb->new_focus = (enum folder_new_focus)((fb->new_focus + 1) % FB_NEW_COUNT);
        return;
    }
    if (shift_tab || arrow == 'A' || (fb->new_focus != FB_NEW_INPUT && arrow == 'D')) {
        fb->new_focus = (enum folder_new_focus)((fb->new_focus + FB_NEW_COUNT - 1) % FB_NEW_COUNT);
        return;
    }
    if (enter || (fb->new_focus != FB_NEW_INPUT && len == 1 && key[0] == ' ')) {
        if (fb->new_focus == FB_NEW_CANCEL) {
            fb->new_open = false;
            fb->new_error[0] = '\0';
        } else {
            (void)folder_browser_create_dir(fb);
        }
        return;
    }
    if (fb->new_focus == FB_NEW_INPUT) {
        fb->new_error[0] = '\0';
        (void)mux_field_key(fb->new_name, sizeof(fb->new_name) - 1, &fb->new_cursor, key, len, NULL);
    }
}

enum folder_browser_action folder_browser_key(struct folder_browser *fb, const unsigned char *key, size_t len) {
    if (!fb || !fb->open || !len) return FB_OPEN;
    if (fb->new_open) {
        new_dialog_key(fb, key, len);
        return FB_OPEN;
    }
    bool enter = len == 1 && (key[0] == '\r' || key[0] == '\n');
    bool esc = len == 1 && key[0] == 27;
    bool tab = len == 1 && key[0] == '\t';
    bool shift_tab = len == 3 && !memcmp(key, "\033[Z", 3);
    int mod = 0;
    char arrow = mux_arrow_of(key, len, &mod, false);
    if (esc) return FB_CANCELLED;
    if (fb->focus == FB_FOCUS_LOCATION) {
        if (tab) {
            if (!folder_browser_complete(fb)) fb->focus = FB_FOCUS_LIST;
            return FB_OPEN;
        }
        if (shift_tab) {
            fb->focus = FB_FOCUS_CANCEL;
            return FB_OPEN;
        }
        if (arrow == 'B') {
            fb->focus = FB_FOCUS_LIST;
            return FB_OPEN;
        }
        if (enter) {
            if (folder_browser_navigate(fb, fb->location)) fb->focus = FB_FOCUS_LIST;
            return FB_OPEN;
        }
        fb->status[0] = '\0';
        (void)mux_field_key(fb->location, sizeof(fb->location) - 1, &fb->loc_cursor, key, len, NULL);
        return FB_OPEN;
    }
    if (tab) {
        fb->focus = (enum folder_browser_focus)((fb->focus + 1) % FB_FOCUS_COUNT);
        return FB_OPEN;
    }
    if (shift_tab) {
        fb->focus = (enum folder_browser_focus)((fb->focus + FB_FOCUS_COUNT - 1) % FB_FOCUS_COUNT);
        return FB_OPEN;
    }
    if (fb->focus == FB_FOCUS_LIST) {
        if (arrow == 'A') {
            if (fb->selected > 0) {
                fb->selected--;
                ensure_visible(fb);
            } else {
                fb->focus = FB_FOCUS_LOCATION;
            }
            return FB_OPEN;
        }
        if (arrow == 'B') {
            if (fb->selected + 1 < fb->count) {
                fb->selected++;
                ensure_visible(fb);
            } else {
                fb->focus = FB_FOCUS_HIDDEN;
            }
            return FB_OPEN;
        }
        if (len == 4 && !memcmp(key, "\033[5~", 4)) { /* PgUp */
            size_t step = fb->rect_list.h > 1 ? (size_t)fb->rect_list.h - 1 : 6;
            fb->selected = fb->selected > step ? fb->selected - step : 0;
            ensure_visible(fb);
            return FB_OPEN;
        }
        if (len == 4 && !memcmp(key, "\033[6~", 4)) { /* PgDn */
            size_t step = fb->rect_list.h > 1 ? (size_t)fb->rect_list.h - 1 : 6;
            if (fb->count) fb->selected = fb->selected + step < fb->count ? fb->selected + step : fb->count - 1;
            ensure_visible(fb);
            return FB_OPEN;
        }
        if (enter || arrow == 'C') {
            folder_browser_enter_selected(fb);
            return FB_OPEN;
        }
        if (arrow == 'D' || (len == 1 && (key[0] == 127 || key[0] == 8))) {
            folder_browser_go_parent(fb);
            return FB_OPEN;
        }
        return FB_OPEN;
    }
    if (arrow == 'A') {
        fb->focus = fb->focus == FB_FOCUS_HIDDEN ? FB_FOCUS_LIST : FB_FOCUS_HIDDEN;
        return FB_OPEN;
    }
    if (arrow == 'B') {
        if (fb->focus == FB_FOCUS_HIDDEN) fb->focus = FB_FOCUS_SELECT;
        return FB_OPEN;
    }
    if (fb->focus >= FB_FOCUS_NEW && arrow == 'C') {
        if (fb->focus < FB_FOCUS_CANCEL) fb->focus = (enum folder_browser_focus)(fb->focus + 1);
        return FB_OPEN;
    }
    if (fb->focus >= FB_FOCUS_NEW && arrow == 'D') {
        if (fb->focus > FB_FOCUS_NEW) fb->focus = (enum folder_browser_focus)(fb->focus - 1);
        return FB_OPEN;
    }
    if (enter || (len == 1 && key[0] == ' ')) {
        if (fb->focus == FB_FOCUS_HIDDEN) folder_browser_toggle_hidden(fb);
        else if (fb->focus == FB_FOCUS_NEW) open_new_dialog(fb);
        else if (fb->focus == FB_FOCUS_SELECT) {
            if (strcmp(fb->location, fb->dir) != 0 && !folder_browser_navigate(fb, fb->location)) return FB_OPEN;
            return FB_SELECTED;
        } else if (fb->focus == FB_FOCUS_CANCEL) return FB_CANCELLED;
    }
    return FB_OPEN;
}

static bool hit(const struct folder_rect *r, int col, int row) {
    return r->w > 0 && r->h > 0 && row >= r->y && row < r->y + r->h && col >= r->x && col < r->x + r->w;
}

enum folder_browser_action folder_browser_mouse(struct folder_browser *fb, int b, int col, int row, bool release) {
    if (!fb || !fb->open || release) return FB_OPEN;
    if (fb->new_open) {
        if ((b & ~28) != 0) return FB_OPEN;
        if (hit(&fb->rect_new_input, col, row)) fb->new_focus = FB_NEW_INPUT;
        else if (hit(&fb->rect_new_create, col, row)) {
            fb->new_focus = FB_NEW_CREATE;
            (void)folder_browser_create_dir(fb);
        } else if (hit(&fb->rect_new_cancel, col, row)) {
            fb->new_open = false;
            fb->new_error[0] = '\0';
        }
        return FB_OPEN;
    }
    if ((b & 64) != 0) { /* scroll wheel */
        if (hit(&fb->rect_list, col, row) && fb->count) {
            if (b & 1) {
                if (fb->selected + 1 < fb->count) fb->selected++;
            } else if (fb->selected > 0) {
                fb->selected--;
            }
            ensure_visible(fb);
        }
        return FB_OPEN;
    }
    if ((b & ~28) != 0) return FB_OPEN;
    if (hit(&fb->rect_loc, col, row)) {
        fb->focus = FB_FOCUS_LOCATION;
    } else if (hit(&fb->rect_list, col, row)) {
        size_t idx = fb->scroll + (size_t)(row - fb->rect_list.y);
        fb->focus = FB_FOCUS_LIST;
        if (idx < fb->count) {
            if (fb->selected == idx) folder_browser_enter_selected(fb);
            else fb->selected = idx;
        }
    } else if (hit(&fb->rect_hidden, col, row)) {
        fb->focus = FB_FOCUS_HIDDEN;
        folder_browser_toggle_hidden(fb);
    } else if (hit(&fb->rect_new, col, row)) {
        fb->focus = FB_FOCUS_NEW;
        open_new_dialog(fb);
    } else if (hit(&fb->rect_select, col, row)) {
        fb->focus = FB_FOCUS_SELECT;
        if (strcmp(fb->location, fb->dir) != 0 && !folder_browser_navigate(fb, fb->location)) return FB_OPEN;
        return FB_SELECTED;
    } else if (hit(&fb->rect_cancel, col, row)) {
        fb->focus = FB_FOCUS_CANCEL;
        return FB_CANCELLED;
    }
    return FB_OPEN;
}
