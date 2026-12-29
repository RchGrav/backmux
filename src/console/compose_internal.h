#pragma once
#include "overlay.h"
#include "backmux/app_fluitty.h"

struct term_state {
    bool app_cursor_keys, app_keypad, bracketed_paste, focus_report;
    uint8_t mouse;
    bool cursor_visible;
    int cursor_row, cursor_col;
    int cursor_style;
    char title[256];
};

struct compositor {
    int rows, cols;
    struct backmux_cell *frame; /* the frame being composed */
    struct backmux_cell *shown; /* what the terminal shows */
    bool *chrome; /* UI ownership, independent of the visible glyph */
    uint8_t *roles;
    /* Two complete 6x6 zones can be visible during travel. */
    struct bm_surface_view views[72];
    size_t view_count;
    bool transient;
    bool overlay;
    struct comp_want *overlay_cursor;
    bool shown_valid;
    bool term_known; /* term below is what the terminal is set to */
    bool sync_output; /* host terminal confirmed DEC mode 2026 via DECRPM */
    struct term_state term;
};

void comp_sanitize_title(const char *in, char *out, size_t n);
