#pragma once
/* console/mux_viewport.h - C adapter seam for FluiTTY 1.0 RC2 §5 lower-left
 * viewport pinning, transient scrollbar, Hermite zoom motion/policies, and
 * §6 authoritative pane_v2 broker sizing. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "backmux/app_viewport.h"

struct mux;
struct pane;
struct bm_pick;
struct backmux_snapshot;
struct comp_want;

bool mux_pane_ingest(struct mux *m, struct pane *p, const char *buf, size_t len);
void mux_pane_elect_fit(struct mux *m, struct pane *p);
void mux_pane_fit_in(struct mux *m, struct pane *p, int rows, int cols);
void mux_viewport_blit(struct mux *m, struct pane *p, const struct backmux_snapshot *snap);
void mux_viewport_cursor(const struct pane *f, const struct backmux_snapshot *snap, struct comp_want *want);
bool mux_viewport_mouse(struct mux *m, struct pane *p, int b, int row, int col, bool release, bool changed_focus, const struct bm_pick *pick);
void mux_zoom_motion_start(struct mux *m, struct pane *p, struct bm_zoom_rect from, struct bm_zoom_rect to);
bool mux_zoom_frame(struct mux *m, struct comp_want *want);
void mux_draw_zoom_part(struct mux *m, struct pane *p, struct bm_zoom_rect zr, struct comp_want *want);
int mux_viewport_control(struct mux *m, const char *cmd, char *why, size_t cap);
int64_t mux_viewport_due(const struct mux *m);
