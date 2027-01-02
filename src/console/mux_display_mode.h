#pragma once
/* Receiving-side Display Mode (Mode 1/2/3) C adapter backed by pure Blood (`backmux.receiver`). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct mux;
struct pane;
struct backmux_snapshot;
struct backmux_run_record;
struct comp_want;

enum bm_display_mode {
    BM_DMODE_AUTO = 0,
    BM_DMODE_VIEWPORT = 1,
    BM_DMODE_LOWER_LEFT = 2,
    BM_DMODE_BEHAVIORAL = 3,
};

void mux_pane_display_free(struct pane *p);
void mux_pane_send_fixed_size(struct pane *p, uint16_t rows, uint16_t cols);
void mux_pane_sync_display_mode(struct mux *m, struct pane *p, const struct backmux_run_record *rec);
bool mux_display_mode_blit(struct mux *m, struct pane *p, const struct backmux_snapshot *snap);
bool mux_display_mode_cursor(const struct pane *p, struct comp_want *want);
bool mux_display_mode_map_mouse(const struct pane *p, int prow, int pcol, uint16_t *src_row, uint16_t *src_col);
bool mux_display_mode_copy_snapshot(struct pane *p, struct backmux_snapshot *out,
                                    uint8_t **wraps_out, uint16_t **gutter_out, uint16_t **content_end_out);
int mux_display_mode_control(struct mux *m, struct pane *p, const char *cmd, char *why, size_t cap);
void mux_display_mode_follow_cursor(struct pane *p);
