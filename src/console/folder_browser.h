#pragma once
/* console/folder_browser.h - reusable TUI folder selector ("Select Folder")
 * and directory creator ("New Folder"). Callers embed or hold a
 * struct folder_browser, call folder_browser_open() with an initial path,
 * forward keys/mouse/draw while open, and read folder_browser_path() when
 * folder_browser_key() or folder_browser_mouse() returns FB_SELECTED. */
#include "backmux/config.h"
#include "backmux/types.h"
#include <stdbool.h>
#include <stddef.h>

struct mux;
struct comp_want;

enum folder_browser_action { FB_OPEN = 0, FB_SELECTED, FB_CANCELLED };

enum folder_browser_focus {
    FB_FOCUS_LOCATION = 0,
    FB_FOCUS_LIST,
    FB_FOCUS_HIDDEN,
    FB_FOCUS_NEW,
    FB_FOCUS_SELECT,
    FB_FOCUS_CANCEL,
    FB_FOCUS_COUNT
};

enum folder_new_focus { FB_NEW_INPUT = 0, FB_NEW_CREATE, FB_NEW_CANCEL, FB_NEW_COUNT };

struct folder_rect {
    int y, x, w, h;
};

struct folder_browser {
    bool open;
    char dir[BACKMUX_PATH_MAX];      /* current valid directory */
    char location[BACKMUX_PATH_MAX]; /* editable Location field text */
    size_t loc_cursor;
    char **entries; /* ".." (when dir != "/") followed by sorted child dirs */
    size_t count, selected, scroll;
    bool show_hidden;
    enum folder_browser_focus focus;
    char status[160];

    /* Reusable New Folder sub-dialog state. */
    bool new_open;
    char new_name[BACKMUX_PATH_MAX];
    size_t new_cursor;
    enum folder_new_focus new_focus;
    char new_error[160];

    /* Hit rectangles recorded by folder_browser_draw() for mouse handling. */
    struct folder_rect rect_loc;
    struct folder_rect rect_list;
    struct folder_rect rect_hidden;
    struct folder_rect rect_new;
    struct folder_rect rect_select;
    struct folder_rect rect_cancel;
    struct folder_rect rect_new_input;
    struct folder_rect rect_new_create;
    struct folder_rect rect_new_cancel;
};

/* Expands leading ~ / ~/ and resolves a relative path against base_dir
 * (or process cwd when base_dir is NULL/empty). Returns false on overflow
 * or control characters. */
bool folder_browser_resolve_path(const char *path, const char *base_dir, char *out, size_t n);

/* Opens the folder browser at initial_dir (NULL or invalid falls back to cwd,
 * then HOME, then "/"). */
void folder_browser_open(struct folder_browser *fb, const char *initial_dir);

/* Frees directory entry list and marks the browser closed. */
void folder_browser_close(struct folder_browser *fb);

/* Navigates to path (resolving to an existing directory) and refreshes entries.
 * Returns true on success; on failure sets fb->status and keeps fb->dir. */
bool folder_browser_navigate(struct folder_browser *fb, const char *path);

/* Toggles visibility of dotfiles/hidden folders and refreshes entries. */
void folder_browser_toggle_hidden(struct folder_browser *fb);

/* Completes a directory path in fb->location using the longest common prefix
 * of matching subdirectories. Returns true if fb->location changed. */
bool folder_browser_complete(struct folder_browser *fb);

/* Creates a new subdirectory named fb->new_name inside fb->dir.
 * On success closes the New Folder dialog, refreshes, and enters the new dir.
 * On failure sets fb->new_error and retains fb->new_name for correction. */
bool folder_browser_create_dir(struct folder_browser *fb);

/* Navigates into the currently highlighted directory entry (or parent ".."). */
void folder_browser_enter_selected(struct folder_browser *fb);

/* Navigates to the parent of fb->dir. */
void folder_browser_go_parent(struct folder_browser *fb);

/* Handles one terminal key sequence. */
enum folder_browser_action folder_browser_key(struct folder_browser *fb, const unsigned char *key, size_t len);

/* Handles one mouse event (SGR button/col/row/release). */
enum folder_browser_action folder_browser_mouse(struct folder_browser *fb, int b, int col, int row, bool release);

/* Draws Select Folder (and New Folder when open) into the compositor. */
void folder_browser_draw(struct folder_browser *fb, struct mux *m, struct comp_want *want);

/* Returns the currently displayed/selected directory path. */
const char *folder_browser_path(const struct folder_browser *fb);
