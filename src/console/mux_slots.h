#pragma once
#include "backmux/app_layout_slots.h"

/* The editor only ever changes the numbered view. The base map owns all
 * processes, including those not drawn in the current window. */
struct mux_slots {
    struct bm_slots *bank;
    struct bm_layout_slot zero[MUX_ZONES], view[MUX_ZONES];
    int number[MUX_ZONES], editing_zone;
    struct pane *projected[MUX_SLOTS];
    bool wide[MUX_WINDOWS];
};
void mux_panel_use_base(struct mux *m);
void mux_slots_open(struct mux *m);
void mux_slot_select(struct mux *m, int number);
void mux_slot_delete(struct mux *m, int number);
void mux_slot_refresh(struct mux *m);
void mux_slot_finish(struct mux *m);
void mux_slot_swap(struct mux *m, int from, int to, bool whole);
int mux_slot_number(const struct mux *m);
bool mux_slot_editing(const struct mux *m);
struct pane *const *mux_display_map(const struct mux *m);
const bool *mux_display_wide(const struct mux *m);
int mux_display_slot(const struct mux *m, const struct pane *p);
struct pane *const *mux_panel_map(const struct mux *m);
const bool *mux_panel_wide(const struct mux *m);
int mux_panel_slot(const struct mux *m, const struct pane *p);
