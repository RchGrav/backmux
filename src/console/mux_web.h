#pragma once
#ifndef BACKMUX_CONSOLE_MUX_WEB_H
#define BACKMUX_CONSOLE_MUX_WEB_H
/* console/mux_web.h - thin C adapter for the floating Web & ACME Server window. */
#include <stdbool.h>
#include <stddef.h>

struct mux;
struct comp_want;

bool mux_web_open(const struct mux *m);
void mux_web_hide(struct mux *m);
void mux_web_toggle(struct mux *m);
void mux_web_open_focus(struct mux *m);
void mux_web_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_web_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_web_draw(struct mux *m, struct comp_want *want);

#endif /* BACKMUX_CONSOLE_MUX_WEB_H */
