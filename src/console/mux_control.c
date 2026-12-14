/* Whole-terminal capture and pointer actions use the same frame and mouse
 * dispatch as the local terminal. No pane receives partially parsed input. */
#include "mux.h"
#include "mux_approval.h"
#include "mux_fx.h"
#include "motion.h"

static bool valid_id(const char *id) {
    return strlen(id) == 12 && strspn(id, "0123456789abcdef") == 12;
}

static int capture(struct mux *m, const char *name) {
    char path[BACKMUX_PATH_MAX];
    if (strncmp(name, ".view.", 6) || strspn(name + 6, "0123456789abcdef.tmp") != strlen(name + 6) ||
        backmux_checked_snprintf(path, sizeof(path), "%s/chat/%s", m->store->base, name) != 0) return -1;
    int fd = open(path, O_WRONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0) return -1;
    struct stat st;
    int rc = -1;
    /* The client already has its reader open. Remove the name before
     * writing cells so an interrupted request leaves no readable image. */
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_uid == geteuid() &&
        st.st_nlink == 1 && !st.st_size && !(st.st_mode & 077) && unlink(path) == 0) {
        struct backmux_snapshot snap;
        if (comp_shown(m->comp, &snap) == 0) {
            unsigned char *buf = NULL;
            size_t len = 0;
            if (backmux_snapshot_serialize(&snap, &buf, &len) == 0)
                rc = backmux_write_all(fd, buf, len);
            free(buf);
            backmux_snapshot_free(&snap);
        }
    }
    close(fd);
    return rc;
}

static void pointer(struct mux *m, int button, int col, int row, bool release) {
    unsigned char bytes[64];
    int len = snprintf((char *)bytes, sizeof(bytes), "\033[<%d;%d;%d%c", button,
                       col + 1, row + 1, release ? 'm' : 'M');
    (void)mux_handle_input(m, bytes, (size_t)len);
    m->pointer_x = col;
    m->pointer_y = row;
    m->pointer_on = m->dirty = true;
}

static bool inside(const struct mux *m, int x, int y) {
    return x >= 0 && y >= 0 && x < m->tcols && y < m->trows;
}

static void begin_motion(struct mux *m, int x, int y) {
    struct pointer_motion *p = &m->motion;
    p->from_x = m->pointer_x;
    p->from_y = m->pointer_y;
    p->x = x;
    p->y = y;
    int distance = abs(x - p->from_x) + 2 * abs(y - p->from_y);
    if (!g_slide || distance == 0) {
        p->duration = 0;
    } else {
        int base = p->pressed ? 280 + (distance > 110 ? 440 : distance * 4)
                              : 240 + (distance > 110 ? 330 : distance * 3);
        int pct = g_motion_percent < 10 ? 10 : g_motion_percent > 100 ? 100 : g_motion_percent;
        int scaled = base * 100 / pct;
        p->duration = scaled > 2200 ? 2200 : scaled;
    }
    p->start = p->next = m->now;
    p->active = true;
}

void mux_motion_cancel(struct mux *m) {
    if (!m->motion.active) return;
    m->motion.active = false;
    if (m->motion.pressed) pointer(m, 0, m->pointer_x, m->pointer_y, true);
    mux_answer(m, -1, "Pointer action interrupted. Check the current terminal view.");
}

void mux_motion_tick(struct mux *m) {
    struct pointer_motion *p = &m->motion;
    if (!p->active || m->now < p->next) return;
    if (mux_approval_active(m) || m->esc_len) {
        mux_motion_cancel(m);
        return;
    }
    if (m->now - p->start < p->duration) {
        double t = (double)(m->now - p->start) / p->duration;
        /* Ease out smoothly so the eye follows the glide and sees it settle. */
        double u = 1.0 - t;
        double f = 1.0 - u * u * u;
        double bend = p->pressed ? 0.0 : 0.16 * f * (1.0 - f);
        int x = (int)(p->from_x + (p->x - p->from_x) * (f + bend) + 0.5);
        int y = (int)(p->from_y + (p->y - p->from_y) * (f - bend) + 0.5);
        if (x < 0) x = 0;
        else if (x >= m->tcols) x = m->tcols - 1;
        if (y < 0) y = 0;
        else if (y >= m->trows) y = m->trows - 1;
        if (p->pressed && (x != m->pointer_x || y != m->pointer_y))
            pointer(m, 32, x, y, false);
        m->pointer_x = x;
        m->pointer_y = y;
        m->pointer_on = m->dirty = true;
        p->next = m->now + MUX_FRAME_MS;
        return;
    }
    if (p->drag && !p->pressed) {
        pointer(m, 0, p->x, p->y, false);
        p->pressed = true;
        begin_motion(m, p->end_x, p->end_y);
        if (g_slide && p->duration > 0) p->next = m->now + 48; /* brief grab settle before dragging */
        return;
    }
    p->active = false;
    pointer(m, p->pressed ? 32 : p->button, p->x, p->y, false);
    if (!p->button) pointer(m, 0, p->x, p->y, true);
    mux_render(m);
    mux_answer(m, 0, "");
}

int mux_control(struct mux *m, const char *id, const char *action, char *why, size_t n) {
    bool local = !strcmp(id, "-");
    if (!local && (!valid_id(id) || strcmp(id, m->view_session))) {
        snprintf(why, n, "Terminal access is off. Ask the user to enter /view on in the interface.");
        return -1;
    }
    if (local && !strncmp(action, "share,", 6)) {
        const char *target = action + 6;
        if (!strcmp(target, "off")) target = "";
        else if (!valid_id(target)) {
            snprintf(why, n, "Use a 12-character broker ID or off.");
            return -1;
        }
        snprintf(m->view_session, sizeof(m->view_session), "%s", target);
        m->pointer_on = false;
        mux_notice(m, *target ? "Terminal access for %s. Prefix V stops access." : "Terminal access off.", target);
        m->dirty = true;
        return 0;
    }
    if (!strncmp(action, ".view.", 6)) {
        if (capture(m, action) == 0) return 0;
        snprintf(why, n, "No complete frame available. Wait for the terminal to draw.");
        return -1;
    }
    if (mux_approval_active(m) || m->esc_len || m->adj_drag || m->copying.pane) {
        snprintf(why, n, "Finish the current selection, input or approval in the terminal first.");
        return -1;
    }
    char kind[16], extra;
    int x, y;
    struct pointer_motion *p = &m->motion;
    *p = (struct pointer_motion){0};
    if (sscanf(action, "drag,%6d,%6d,%6d,%6d%c", &x, &y, &p->end_x, &p->end_y, &extra) == 4 &&
        inside(m, x, y) && inside(m, p->end_x, p->end_y)) {
        p->drag = true;
    } else if (sscanf(action, "%15[^,],%6d,%6d%c", kind, &x, &y, &extra) == 3 && inside(m, x, y)) {
        if (!strcmp(kind, "click")) p->button = 0;
        else if (!strcmp(kind, "move")) p->button = 35;
        else if (!strcmp(kind, "scroll-up")) p->button = 64;
        else if (!strcmp(kind, "scroll-down")) p->button = 65;
        else goto invalid;
    } else {
invalid:
        snprintf(why, n, "Use move, click, scroll-up, scroll-down or drag within columns 0-%d and rows 0-%d.",
                 m->tcols - 1, m->trows - 1);
        return -1;
    }
    if (!m->pointer_on) {
        m->pointer_x = m->tcols / 2;
        m->pointer_y = m->trows / 2;
    }
    begin_motion(m, x, y);
    return 1;
}
