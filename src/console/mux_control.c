/* Whole-terminal capture and pointer actions use the same frame and mouse
 * dispatch as the local terminal. No pane receives partially parsed input. */
#include "mux.h"
#include "mux_approval.h"
#include "backmux/app.h"
#include "motion.h"

static bool valid_id(const char *id) {
    return strlen(id) == 12 && strspn(id, "0123456789abcdef") == 12;
}

/* The broker delivered the input. Translate only its visual feedback. */
void mux_pane_activity(struct mux *m, const char *notice) {
    char id[13], action[16];
    int used, x, y;
    if (sscanf(notice, "%12[0-9a-f]%n", id, &used) != 1 || !valid_id(id)) return;
    struct pane *p = mux_pane_for_record(m, id);
    if (!p || !p->visible || p->ended || p->machine[0] || strcmp(p->id, id)) return;
    notice += used;
    if (!*notice) {
        bm_feedback_view(m->feedback, p->id, mux_mono_ms());
        m->dirty = true;
        return;
    }
    if (mux_approval_active(m) || m->adj_drag || m->copying.pane || p->cols <= 0 || p->rows <= 0) return;
    while (sscanf(notice, " %15[a-z-] %9d %9d%n", action, &x, &y, &used) == 3) {
        x = x < 0 ? 0 : x >= p->cols ? p->cols - 1 : x;
        y = y < 0 ? 0 : y >= p->rows ? p->rows - 1 : y;
        bm_feedback_queue(m->feedback, action, p->col + x, p->row + y,
                          p->col + p->cols / 2, p->row + p->rows / 2, false);
        notice += used;
    }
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
            snap.meta.has_mouse = bm_feedback_restore(m->feedback, snap.cells, snap.rows, snap.cols,
                                                      &snap.meta.mouse_col, &snap.meta.mouse_row);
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
    m->dirty = true;
}

static bool inside(const struct mux *m, int x, int y) {
    return x >= 0 && y >= 0 && x < m->tcols && y < m->trows;
}

void mux_motion_cancel(struct mux *m) {
    struct bm_pointer_step step = bm_feedback_cancel(m->feedback);
    if (step.redraw) m->dirty = true;
    if (step.release) pointer(m, 0, step.x, step.y, true);
    if (step.done) mux_answer(m, -1, "Pointer action interrupted. Check the current terminal view.");
}

void mux_motion_tick(struct mux *m) {
    if ((bm_feedback_busy(m->feedback) || bm_feedback_held(m->feedback)) && (mux_approval_active(m) || m->esc_len)) {
        mux_motion_cancel(m);
        return;
    }
    struct bm_pointer_step step = bm_feedback_tick(m->feedback, m->now, g_slide ? g_motion_percent : 0);
    if (step.redraw) m->dirty = true;
    if (step.button >= 0) pointer(m, step.button, step.x, step.y, false);
    if (step.release) pointer(m, 0, step.x, step.y, true);
    if (step.done) {
        mux_render(m);
        mux_answer(m, 0, "");
    }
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
        mux_motion_cancel(m);
        mux_notice(m, *target ? "Terminal access for %s. Prefix V stops access." : "Terminal access off.", target);
        m->dirty = true;
        return 0;
    }
    if (!strncmp(action, ".view.", 6)) {
        if (capture(m, action) == 0) {
            for (int i = 0; i < m->nparts; i++) {
                struct pane *p = m->part[i].pane;
                if (p && p->visible) bm_feedback_view(m->feedback, p->id, m->now);
            }
            m->dirty = true;
            return 0;
        }
        snprintf(why, n, "No complete frame available. Wait for the terminal to draw.");
        return -1;
    }
    bool held = bm_feedback_held(m->feedback);
    if (mux_approval_active(m) || m->esc_len || (held && local != m->local_grab) ||
        (!held && (m->adj_drag || m->copying.pane || mux_scroll_dragging(m)))) {
        snprintf(why, n, "Finish the current selection, input or approval in the terminal first.");
        return -1;
    }
    char kind[16], extra;
    int x, y, end_x, end_y;
    int cx = m->tcols / 2, cy = m->trows / 2;
    if (!held && sscanf(action, "drag,%6d,%6d,%6d,%6d%c", &x, &y, &end_x, &end_y, &extra) == 4 &&
        inside(m, x, y) && inside(m, end_x, end_y)) {
        bm_feedback_queue(m->feedback, "press", x, y, cx, cy, true);
        bm_feedback_queue(m->feedback, "release", end_x, end_y, cx, cy, true);
        return 1;
    }
    if (sscanf(action, "%15[^,],%6d,%6d%c", kind, &x, &y, &extra) == 3 && inside(m, x, y)) {
        bool continuation = !strcmp(kind, "drag") || !strcmp(kind, "release");
        if (held == continuation && bm_feedback_queue(m->feedback, kind, x, y, cx, cy, true)) {
            if (!strcmp(kind, "press")) m->local_grab = local;
            return 1;
        }
    }
    snprintf(why, n, held ? "Button held. Use drag or release within columns 0-%d and rows 0-%d."
                          : "Use move, click, scroll-up, scroll-down, press or a full drag within columns 0-%d and rows 0-%d.",
             m->tcols - 1, m->trows - 1);
    return -1;
}
