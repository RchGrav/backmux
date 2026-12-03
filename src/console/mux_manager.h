#pragma once
/* console/mux_manager.h - the Record Manager's state, shared by its keys and
 * actions (mux_manager.c) and its drawing (mux_manager_draw.c). */
#include "mux.h"
#include "mux_export.h"
#include "recording_player.h"
#include "backmux/recording.h"

enum export_step { EXPORT_CLOSED, EXPORT_FORMAT, EXPORT_FILENAME, EXPORT_SAVING, EXPORT_DONE };
enum export_kind { EXPORT_HTML, EXPORT_VIDEO, EXPORT_ARCHIVE, EXPORT_LOG };

struct export_choice { const char *command, *label, *filename; };
extern const struct export_choice export_choices[];

struct mux_manager {
    struct backmux_session_item *items;
    int *kinds; /* per item: enum pick_cat, -1 for a log or recording with no process
                 * record, or MUX_MANAGER_LAYOUT for a saved layout (name only) */
    size_t count, selected;
    int64_t kinds_at; /* when the kinds were last read */
    struct recording_player *player;
    bool dragging, playback_only, runs_known;
    bool editing;
    bool naming; /* typing a name for a new layout (into input) */
    enum export_step export_step;
    enum export_kind export_kind;
    char input[BACKMUX_PATH_MAX];
    uint64_t export_run, run_count;
    size_t length;
    char status[160];
    struct pick detail; /* the selected entry's process record; detail.id is "" when it has none */
    /* the list as last drawn: a click selects a row */
    int list_x, list_w, list_top, list_rows;
    size_t list_first;
};

/* Whether Enter on the selected entry attaches, opens, relaunches, or loads
 * it (true) or plays its latest recorded run (false: an entry with no
 * process record, and every entry of the manager in its own terminal). */
bool mux_manager_enter_opens(const struct mux *m);

/* Saved layouts in the list (mux_manager_layouts.c). */
void mux_manager_add_layouts(struct mux *m, struct backmux_session_item **items, int **kinds, size_t *count);
bool mux_manager_layout_key(struct mux *m, const unsigned char *key, size_t len);
void mux_manager_draw_layout(struct mux *m, int y, int x, int width);
bool mux_manager_on_layout(const struct mux *m);
/* Reads the list again, keeping the selection. */
void mux_manager_reread(struct mux *m);
