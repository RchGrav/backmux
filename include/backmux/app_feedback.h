#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* One feedback state per console. All other pointers are borrowed for one
 * call. A frame borrows rows * cols cells. The state saves copies of the
 * cells covered by the overlay for the next whole-terminal screenshot. */
struct bm_feedback;
struct backmux_cell;
struct bm_feedback_pane {
    const char *id;
    int x, y, width, height;
};
struct bm_pointer_step {
    int x, y, button; /* SGR button, or -1 for a display-only update. */
    bool release, done, redraw;
};

struct bm_feedback *bm_feedback_new(void);
struct bm_paint;
void bm_feedback_free(struct bm_feedback *);
void bm_feedback_view(struct bm_feedback *, const char *id, int64_t now);
bool bm_feedback_queue(struct bm_feedback *, const char *action, int x, int y,
                       int start_x, int start_y, bool control);
/* A held button can outlive a request. Only a pending motion is busy. */
bool bm_feedback_held(const struct bm_feedback *);
bool bm_feedback_busy(const struct bm_feedback *);
int64_t bm_feedback_due(const struct bm_feedback *, int64_t now);
struct bm_pointer_step bm_feedback_tick(struct bm_feedback *, int64_t now, int speed);
struct bm_pointer_step bm_feedback_cancel(struct bm_feedback *);
void bm_feedback_draw(struct bm_feedback *, struct backmux_cell *frame, int rows, int cols,
                      int pane_rows, const struct bm_feedback_pane *panes, size_t count, int64_t now, bool animate, struct bm_paint *paint);
bool bm_feedback_restore(const struct bm_feedback *, struct backmux_cell *frame, int rows,
                         int cols, uint16_t *x, uint16_t *y);
