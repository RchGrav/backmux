#pragma once
#ifndef BACKMUX_CONSOLE_MUX_APPROVAL_H
#define BACKMUX_CONSOLE_MUX_APPROVAL_H

/* console/mux_approval.h - bar-anchored sign-in approval popup.
 *
 * Reads <store>/approvals/ ONLY at terminal startup and on bus reconnect
 * (never on a timer); live updates arrive over the bus (`approval_open` /
 * `approval_done`). Never steals keyboard focus from the active pane. */

#include <stdbool.h>
#include <stdint.h>

struct mux;

void mux_approval_free(struct mux *m);
void mux_approval_scan(struct mux *m);
/* Returns false if the pending queue is full (16 requests). */
bool mux_approval_on_open(struct mux *m, const char *req_id);
void mux_approval_on_done(struct mux *m, const char *args);
void mux_approval_authorize_newest(struct mux *m);
bool mux_approval_active(const struct mux *m);
int64_t mux_approval_due(struct mux *m);
void mux_approval_draw(struct mux *m);
bool mux_approval_mouse(struct mux *m, int b, int row, int col, bool release);

#endif
