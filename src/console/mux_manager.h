#pragma once
/* console/mux_manager.h - the Record Manager's state. The list and what Enter
 * and r do are in mux_manager.c; cells, tags, and toggles in
 * mux_manager_grid.c; keys and the mouse in mux_manager_keys.c; drawing in
 * mux_manager_draw.c; the edit form in mux_manager_form.c; layout rows in
 * mux_manager_layouts.c; machines in mux_manager_remotes.c; the tabs in
 * mux_manager_tabs.c. */
#include "mux.h"
#include "mux_export.h"
#include "mux_export_dialog.h"
#include "mux_field.h"
#include "recording_player.h"
#include "backmux/recording.h"

/* RANGE: the clip to export, chosen on the player's bar (a recording
 * only); then the file type, then the filename. */
enum export_step { EXPORT_CLOSED, EXPORT_CHAPTERS, EXPORT_RANGE, EXPORT_FORMAT, EXPORT_FILENAME, EXPORT_SAVING, EXPORT_DONE };
enum export_kind { EXPORT_HTML, EXPORT_VIDEO, EXPORT_ARCHIVE, EXPORT_LOG };

struct export_choice { const char *command, *label, *filename; };
extern const struct export_choice export_choices[];

/* The grid's columns, left to right. A cell shows [X] (kept), [ ] (not
 * kept), or a dash when its row has no such item. */
enum manager_column { COL_NAME, COL_RECIPE, COL_LOGS, COL_RECORDINGS, COL_RUNNING, COL_COUNT };
#define MANAGER_COMMAND_MAX 96 /* a row's Command text, cut to fit when drawn */

/* The tabs, left to right (mux_manager_tabs.c). A row shows in each tab it
 * belongs to: a saved process is in Saved and also in Running or Ended.
 * The manager in its own terminal has no Layouts or Remotes tab. */
enum manager_tab { TAB_RUNNING, TAB_ENDED, TAB_SAVED, TAB_LAYOUTS, TAB_REMOTES, TAB_COUNT };

/* The process record page's fields (mux_form_process.c); Environment and
 * Machine are shown, never changed there. */
enum manager_form_field {
    FORM_NAME, FORM_SHELL, FORM_PROGRAM, FORM_ARGS, FORM_WORKING, FORM_SOURCE, FORM_MULTI, FORM_ENV, FORM_MACHINE, FORM_FIELDS
};
#define PAGE_FIELDS FORM_FIELDS /* the most fields a page has */
enum manager_page { PAGE_PROCESS, PAGE_REMOTE, PAGE_LAYOUT };

struct export_chapter {
    char id[ID_STR_LEN + ALIAS_MAX_LEN + 2], run[32], from[32], to[32], name[128], path[BACKMUX_PATH_MAX];
};

struct mux_manager_row_meta {
    struct pick detail;
    uint64_t run_count;
    bool detail_cached, runs_cached, runs_known;
    bool held_known, held, held_waiting;
    char held_machine[ALIAS_MAX_LEN + 1];
    char held_addr[64];
    int remote_color;
    char remote_state[16];
    char remote_said[160];
    bool remote_has_entry;
    char layout_from[160];
};

struct mux_manager {
    struct backmux_session_item *items; /* the rows the filter shows */
    int *kinds; /* per row: enum pick_cat, -1 for a log or recording with no process
                 * record, or MUX_MANAGER_LAYOUT for a saved layout (name only) */
    char (*command)[MANAGER_COMMAND_MAX]; /* per row: what its process runs now (mux_record_look); "" for none */
    size_t *row_map; /* per display row: index into all_items/all_meta */
    size_t count, selected;
    struct backmux_session_item *all_items; /* master cached snapshot rows across all tabs */
    int *all_kinds;
    char (*all_command)[MANAGER_COMMAND_MAX];
    struct mux_manager_row_meta *all_meta;
    size_t all_count;
    uint64_t snapshot_gen;
    bool owns_index; /* standalone panel opened a temporary RecordIndexActor */
    bool attach_here;
    int here_slot;
    int target_slot; /* >= 0: Window Panel right-click "Attach..." destination */
    char here_id[ID_STR_LEN], here_place[16];
    int column;                 /* enum manager_column under the cursor */
    int tab;                    /* enum manager_tab: the open tab; the rows are its rows */
    size_t tab_rows[TAB_COUNT]; /* rows in each tab that the filter shows */
    bool tab_moved;             /* the tab changed: the first row is selected if the selected one is not in it */
    bool follow;                /* opening: the tab is the one that holds the row to select */
    int tabs_y, tab_x[TAB_COUNT], tab_w[TAB_COUNT]; /* the tabs as last drawn (tab_w 0: not drawn), for a click */
    int64_t kinds_at;           /* when the kinds were last read */
    uint64_t purge_frees;       /* bytes of logs and recordings the next purge removes */
    char (*tags)[ID_STR_LEN];   /* tagged rows, by ID, so that a reread keeps them */
    size_t ntags;
    char anchor[ID_STR_LEN];    /* the row last tagged: Shift-Up and Shift-Down tag from it */
    char filter[ALIAS_MAX_LEN + 1];
    size_t filter_cursor;       /* where typing goes in the filter (mux_field.h) */
    bool filtering;             /* the filter is being typed */
    struct recording_player *player;
    /* p on a linked machine's row: the stream to that machine connecting,
     * until linking_until (link_files.h) */
    struct link_files *linking;
    int64_t linking_until;
    char linking_machine[ALIAS_MAX_LEN + 1];
    bool linking_for_export;
    bool dragging, playback_only, runs_known;
    bool editing; /* an editor page is open (mux_page.h) */
    enum manager_page page;
    int form_field, form_count;
    size_t form_cursor; /* where typing goes in the page's field */
    char form_value[PAGE_FIELDS][BACKMUX_PATH_MAX], form_before[PAGE_FIELDS][BACKMUX_PATH_MAX];
    char form_why[PAGE_FIELDS][160]; /* a refusal at save, under its field */
    struct folder_browser form_browser; /* reusable Folder Browser for Working folder */
    struct folder_rect form_browse_rect;
    char page_of[BACKMUX_PATH_MAX];  /* the record: a process ID, a machine's or a layout's name; "" a new machine */
    char page_state[32];             /* shown at the page's top right, as the grid shows it */
    bool page_fixed;                 /* remote: a machine that links this one; layout: a linked machine's */
    bool naming; /* typing a name for a new layout (into input) */
    bool removing;         /* waiting for a second Delete */
    bool renaming;         /* typing (into input) a new name for rename_from */
    char rename_from[ALIAS_MAX_LEN + 1];
    struct export_chapter chapters[32];
    int chapter_count, chapter;
    bool editing_title, use_chapters;
    enum export_step export_step;
    enum export_kind export_kind;
    char input[BACKMUX_PATH_MAX];
    uint64_t export_run, run_count;
    bool export_player;               /* the player was opened for the export: it closes with it */
    bool export_help;                 /* the Clip Selection window: shown as the clip step opens, and on ? */
    bool export_part;                 /* a part of the run, export_from to export_to (from its start) */
    uint64_t export_from, export_to;
    struct export_dialog export_dlg;  /* Save Export fields, HTML options, and reusable Folder Browser */
    size_t cursor; /* where typing goes in input */
    char status[160];
    struct pick detail; /* the selected row's process record; detail.id is "" when it has none */
    /* the window as last drawn (box_w 0: not drawn): a press outside it closes it */
    int box_x, box_y, box_w, box_h;
    /* the grid as last drawn: a click picks a row and a cell */
    int list_x, list_w, list_top, list_rows;
    size_t list_first;
    int size_x; /* display only, clicking selects without opening */
    int col_x[COL_COUNT], col_w[COL_COUNT]; /* col_w 0: the column does not fit */
    int layout_default_x; /* first column of the startup default on the Layouts tab */
};

/* The list (mux_manager.c). refresh reads it again and keeps `selected` (an
 * ID) selected, or else the row selected now. apply_filter projects the
 * in-memory cached snapshot without disk I/O. */
void mux_manager_refresh(struct mux *m, const char *selected);
void mux_manager_apply_filter(struct mux *m, const char *selected);
void mux_manager_sync_snapshot(struct mux *m);
const struct mux_manager_row_meta *mux_manager_row_info(const struct mux_manager *g, size_t row);
bool mux_manager_matches_filter(const struct mux_manager *manager, const char *name);
void mux_manager_reread(struct mux *m);
void mux_manager_selected(struct mux *m); /* the selection moved: read its details */
/* Runs backmux with args in cwd (NULL: the terminal's own). The first line
 * of its output goes to out when out is not NULL. On failure the status
 * says why. */
bool mux_manager_run(struct mux *m, const char *cwd, char *const args[], char *out, size_t on);
/* Whether Enter on the selected row attaches, opens, launches, or loads it
 * (true) or plays its latest recorded run (false: a row with no process
 * record, and every row of the manager in its own terminal). */
bool mux_manager_enter_opens(const struct mux *m);
void mux_manager_enter(struct mux *m);
void mux_manager_launch(struct mux *m);
void mux_manager_play(struct mux *m);
/* A non-null hint replaces the current view and disables its editing controls. */
const char *mux_manager_resize_hint(const struct mux *m);

/* Cells and tags (mux_manager_grid.c). */
bool mux_manager_cell(const struct mux_manager *g, size_t row, int column, bool *kept);
bool mux_manager_column_shown(const struct mux_manager *g, int column);
bool mux_manager_tagged(const struct mux_manager *g, const char *id);
void mux_manager_tag(struct mux_manager *g, const char *id, bool on);
size_t mux_manager_tag_count(const struct mux_manager *g); /* tagged rows the filter shows */
void mux_manager_toggle(struct mux *m);
/* Arrows, Shift-Up and Shift-Down, Space, and Ctrl-A. True when the key was one. */
void mux_manager_delete(struct mux *m);
bool mux_manager_grid_key(struct mux *m, const unsigned char *key, size_t len);
/* What the cell under the cursor holds, in one sentence. */
void mux_manager_cell_text(const struct mux *m, char *text, size_t size);

/* The edit form (mux_manager_form.c). */
void mux_manager_form_open(struct mux *m);
void mux_manager_form_key(struct mux *m, const unsigned char *key, size_t len);
void mux_manager_form_mouse(struct mux *m, int b, int col, int row, bool release);
void mux_manager_form_draw(struct mux *m, struct comp_want *want);

/* The tabs (mux_manager_tabs.c). */
int mux_manager_tabs(const struct mux *m); /* how many tabs there are: TAB_REMOTES is the last */
bool mux_manager_in_tab(int tab, int kind, const struct backmux_session_item *item);
int mux_manager_tab_of_kind(int kind); /* the tab that holds rows of a kind (enum pick_cat) */
void mux_manager_open_tab(struct mux *m, int tab);
/* Tab and Shift-Tab. True when the key was one. */
bool mux_manager_tab_key(struct mux *m, const unsigned char *key, size_t len);
/* A press on a tab opens it. True when the press was on a tab. */
bool mux_manager_tab_press(struct mux *m, int row, int col);
void mux_manager_draw_tabs(struct mux *m, int y, int x, int width);
const char *mux_manager_tab_empty(const struct mux *m); /* what the open tab says when it has no rows */

/* Saved layouts in the list (mux_manager_layouts.c). */
void mux_manager_add_layouts(struct mux *m, struct backmux_session_item **items, int **kinds, size_t *count);
bool mux_manager_layout_key(struct mux *m, const unsigned char *key, size_t len);
bool mux_manager_on_layout(const struct mux *m);
/* The selected layout: what it is, and what is on screen now. */
void mux_manager_layout_text(const struct mux *m, char *what, size_t wn, char *screen, size_t sn);

/* Machines in the Remotes tab (mux_manager_remotes.c): their rows after the
 * layouts, the Command and State columns, the details line, and the keys:
 * Enter, n, l, c, o, and d. */
void mux_manager_add_remotes(struct mux *m, struct backmux_session_item **items, int **kinds, size_t *count);
bool mux_manager_on_remote(const struct mux *m);
void mux_manager_remote_command(const char *name, char *out, size_t n);
/* Remote, Linked, or Sign-in (linked, and the machine refused to sign in). */
const char *mux_manager_remote_state(const struct mux *m, const char *name);
int mux_manager_remote_color(const struct mux *m, const char *name);
void mux_manager_remote_text(const struct mux *m, char *text, size_t size);
bool mux_manager_remote_key(struct mux *m, const unsigned char *key, size_t len);
void mux_manager_export_active(struct mux *m);
void mux_manager_linked_export_ready(struct mux *m, bool has_recording);
