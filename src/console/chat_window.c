/* console/chat_window.c - where the chat window is drawn, and its moves.
 *
 * The person's place (ux..uh) is where they put the window. It is drawn
 * there when there is room, smaller and nudged inward when there is not.
 *
 * Stepping aside: a click in a pane the window covers moves the window off
 * that pane instead of closing it (mux_chat.c chooses where to), and a click
 * on the window, or the keyboard back in chat, brings it back to the person's
 * place. Both moves slide over motion_scaled_ms() on motion.h's curve, as
 * the view does, so the person sees where it went. A drag
 * or a resize while it is aside makes the place it is at the person's. */
#include "chat_impl.h"
#include "motion.h"

#include <math.h>

/* The window as it fits on the terminal right now, at the end of any move
 * under way: where it is meant to be, kept whole on the terminal so its title
 * bar and close control stay within reach. */
void chat_refit(struct chat *c) {
    int minw = CHAT_MIN_W < c->tcols ? CHAT_MIN_W : c->tcols, minh = CHAT_MIN_H < c->trows ? CHAT_MIN_H : c->trows;
    c->x = c->aside ? c->ax : c->ux;
    c->y = c->aside ? c->ay : c->uy;
    c->w = c->aside ? c->aw : c->uw;
    c->h = c->aside ? c->ah : c->uh;
    if (c->w > c->tcols) c->w = c->tcols;
    if (c->h > c->trows) c->h = c->trows;
    if (c->w < minw) c->w = minw;
    if (c->h < minh) c->h = minh;
    if (c->x > c->tcols - c->w) c->x = c->tcols - c->w;
    if (c->y > c->trows - c->h) c->y = c->trows - c->h;
    if (c->x < 0) c->x = 0;
    if (c->y < 0) c->y = 0;
}

/* Where the window starts: the top right corner, 50 by 16 where that fits. */
void chat_start_place(const struct chat *c, int *x, int *y, int *w, int *h) {
    *w = c->tcols - 2 < 50 ? c->tcols - 2 : 50;
    *h = c->trows - 2 < 16 ? c->trows - 2 : 16;
    *x = c->tcols - *w - 1;
    *y = 1;
}

void chat_place(struct chat *c) {
    if (!c->placed) {
        chat_start_place(c, &c->ux, &c->uy, &c->uw, &c->uh);
        c->placed = true;
    }
    chat_refit(c);
}

void chat_rect(const struct chat *c, int *x, int *y, int *w, int *h) {
    *x = c->x, *y = c->y, *w = c->w, *h = c->h;
}

void chat_home_rect(const struct chat *c, int *x, int *y, int *w, int *h) {
    *x = c->ux, *y = c->uy, *w = c->uw, *h = c->uh;
}

bool chat_is_aside(const struct chat *c) {
    return c->aside;
}

void chat_set_can_quick_focus(struct chat *c, bool yes) {
    if (c) c->can_quick_focus = yes;
}

/* A move starts from where the window is drawn now, mid-move included. */
static void begin_move(struct chat *c, int64_t now) {
    c->fx = c->x, c->fy = c->y, c->fw = c->w, c->fh = c->h;
    c->moving = true;
    c->move_start = now;
    c->dirty = true;
}

void chat_step_aside(struct chat *c, int x, int y, int w, int h, int64_t now) {
    if (!c->visible || (c->aside && c->ax == x && c->ay == y && c->aw == w && c->ah == h)) return;
    begin_move(c, now);
    c->aside = true;
    c->ax = x, c->ay = y, c->aw = w, c->ah = h;
}

void chat_come_back(struct chat *c, int64_t now) {
    if (!c->aside) return;
    begin_move(c, now);
    c->aside = false;
}

/* Back at the person's place at once: the window closed, the terminal
 * changed size, or the person took hold of it. Why only when the size
 * changed: the compositor lays its panes out again on a click that changes
 * focus, and the window went back as soon as it had stepped aside. */
void chat_stop_aside(struct chat *c) {
    c->aside = false;
    c->moving = false;
}

bool chat_moving(const struct chat *c) {
    return c->moving;
}

static int between(int from, int to, double e) {
    return from + (int)lround((to - from) * e);
}

/* The window's place for this frame: where it is going, and while a move is
 * under way, the point it has reached on the way there. */
void chat_move_step(struct chat *c, int64_t now) {
    chat_refit(c);
    if (!c->moving) return;
    double t = (double)(now - c->move_start) / motion_scaled_ms();
    if (t >= 1.0) {
        c->moving = false;
        c->dirty = true;
        return;
    }
    double e = motion_ease(t);
    c->x = between(c->fx, c->x, e);
    c->y = between(c->fy, c->y, e);
    c->w = between(c->fw, c->w, e);
    c->h = between(c->fh, c->h, e);
    c->dirty = true; /* the next frame of it */
}
