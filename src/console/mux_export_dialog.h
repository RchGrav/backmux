#pragma once
/* console/mux_export_dialog.h - Save Export dialog state, input, and drawing
 * for HTML, MP4, archive, and log exports, including the reusable
 * Select Folder / New Folder browser. */
#include "folder_browser.h"
#include "backmux/recording.h"
#include "backmux/store.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct mux;
struct comp_want;
struct backmux_session_item;

enum export_field {
    EXF_FILENAME = 0,
    EXF_DEST,
    EXF_BROWSE,
    EXF_SPEED,
    EXF_FONT,
    EXF_CRT,
    EXF_AUTOPLAY,
    EXF_LOOP,
    EXF_CLASSIC,
    EXF_STUDIO,
    EXF_WIDE,
    EXF_FILTER,
    EXF_CTRL_PLAYBACK,
    EXF_CTRL_SCRUB,
    EXF_CTRL_SPEED,
    EXF_CTRL_JOG,
    EXF_CTRL_FONT,
    EXF_CTRL_TIME,
    EXF_CTRL_CRT,
    EXF_LCD,
    EXF_POINTER,
    EXF_STREAM,
    EXF_SAVE,
    EXF_CANCEL,
    EXF_COUNT
};

struct export_dialog {
    enum export_field focus;
    char dest[BACKMUX_PATH_MAX];
    size_t dest_cursor;
    char saved_path[BACKMUX_PATH_MAX];
    char speed_text[24];
    size_t speed_cursor;
    char font_text[16];
    size_t font_cursor;
    bool crt;
    bool autoplay;
    bool loop;
    bool classic, studio, wide, filter, lcd, pointer, stream;
    uint32_t controls;
    struct folder_browser browser;
    struct folder_rect rects[EXF_COUNT];
};

void mux_chapters_open(struct mux *m, unsigned char action);
bool mux_chapters_key(struct mux *m, const unsigned char *key, size_t len);

/* Loads saved destination and HTML export preferences into dlg. */
void mux_export_dialog_init(struct export_dialog *dlg, const char *home);

/* Prepares the Save Export dialog for the currently selected export_kind. */
void mux_export_dialog_enter_save(struct mux *m);

/* Handles keyboard input on EXPORT_FILENAME (including when browser is open). */
void mux_export_dialog_key(struct mux *m, const struct backmux_session_item *item,
                           const unsigned char *key, size_t len);

/* Handles mouse input on EXPORT_FILENAME (including when browser is open). */
void mux_export_dialog_mouse(struct mux *m, int b, int col, int row, bool release);

/* Drawing and navigation use the same visible fields after a resize. */
struct export_layout { int width, height; bool compact; };
struct export_layout mux_export_dialog_layout(struct mux *m);

/* Show the default extension while editing a name without one. */
const char *mux_export_suffix(const struct mux *m);

/* Draws the Save Export dialog (or the Folder Browser overlay when open). */
void mux_export_dialog_draw(struct mux *m, struct comp_want *want);
