#include "mux.h"
#include "mux_approval.h"
#include "mux_share.h"
#include "backmux/approvals.h"

/* console/mux_approval.c - bar-anchored sign-in approval popup.
 *
 * Event-driven: <store>/approvals/ is scanned ONLY on terminal startup and on
 * bus reconnect. Live arrivals and dismissals travel over the bus via
 * `approval_open <req_id>` and `approval_done <req_id> <decision> <by>`.
 * Note on FIFO-store gap: a store using FIFO consoles has no bus, so live
 * `approval_open` broadcasts are not delivered while running; only the startup
 * scan sees requests already on disk.
 *
 * Keyboard focus NEVER leaves the active pane: plain Enter/Esc continue to go
 * to the active pane's program. Users answer by clicking [Authorize]/[Deny]/[x]
 * or pressing Ctrl-Space a (authorizes the newest pending request). */

#define MUX_APPROVAL_MAX 16
#define MUX_APPROVAL_BANNER_MS 4000

struct mux_approvals {
    struct backmux_approval_req items[MUX_APPROVAL_MAX];
    int count;
    char banner[160];
    int64_t banner_until;
    /* Last rendered geometry for click hit-testing. */
    int box_y0, box_y1, box_x0, box_x1;
    int btn_row;
    int auth_x0, auth_x1;
    int deny_x0, deny_x1;
    int close_x0, close_x1;
};

static int64_t wall_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static struct mux_approvals *ensure_state(struct mux *m) {
    if (!m->approvals) m->approvals = calloc(1, sizeof(*m->approvals));
    return m->approvals;
}

static int find_req(const struct mux_approvals *a, const char *id) {
    if (!a || !id) return -1;
    for (int i = 0; i < a->count; i++)
        if (!strcmp(a->items[i].id, id)) return i;
    return -1;
}

static void remove_at(struct mux_approvals *a, int idx) {
    if (!a || idx < 0 || idx >= a->count) return;
    if (idx + 1 < a->count) memmove(&a->items[idx], &a->items[idx + 1], (size_t)(a->count - idx - 1) * sizeof(a->items[0]));
    a->count--;
}

static void set_banner(struct mux *m, const char *fmt, ...) {
    struct mux_approvals *a = ensure_state(m);
    if (!a) return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(a->banner, sizeof(a->banner), fmt, ap);
    va_end(ap);
    a->banner_until = m->now + MUX_APPROVAL_BANNER_MS;
    mux_notice(m, "%s", a->banner);
    m->dirty = true;
}

static bool decision_exists(const struct backmux_store *store, const char *id) {
    char path[BACKMUX_PATH_MAX];
    return backmux_approval_dec_path(store, id, path, sizeof(path)) == 0 && backmux_path_exists(path);
}

static bool add_req_if_matching(struct mux *m, const struct backmux_approval_req *req, int64_t now_wall) {
    if (req->created_ms <= 0 || now_wall - req->created_ms > BACKMUX_APPROVAL_TTL_MS) {
        backmux_approval_cleanup(m->store, req->id);
        return false;
    }
    if (decision_exists(m->store, req->id)) return false;
    /* Show popup ONLY if `to` matches this terminal's chat name. */
    if (!m->me[0] || strcmp(req->to, m->me) != 0) return false;
    struct mux_approvals *a = ensure_state(m);
    if (!a) return false;
    if (find_req(a, req->id) >= 0) return true;
    if (a->count >= MUX_APPROVAL_MAX) remove_at(a, 0);
    a->items[a->count++] = *req;
    m->dirty = true;
    return true;
}

void mux_approval_free(struct mux *m) {
    if (!m) return;
    free(m->approvals);
    m->approvals = NULL;
}

void mux_approval_scan(struct mux *m) {
    if (!m || !m->store) return;
    char dir_path[BACKMUX_PATH_MAX];
    if (backmux_approval_dir(m->store, dir_path, sizeof(dir_path)) != 0) return;
    DIR *d = opendir(dir_path);
    if (!d) return;
    int64_t now_wall = wall_ms();
    struct dirent *e;
    while ((e = readdir(d))) {
        size_t len = strlen(e->d_name);
        if (len <= 5 || strcmp(e->d_name + len - 5, ".json") != 0) continue;
        if (len - 5 >= BACKMUX_APPROVAL_ID_MAX) continue;
        char id[BACKMUX_APPROVAL_ID_MAX];
        snprintf(id, sizeof(id), "%.*s", (int)(len - 5), e->d_name);
        if (!backmux_approval_valid_id(id)) continue;
        struct backmux_approval_req req;
        if (backmux_approval_read_req(m->store, id, &req) != 0) continue;
        (void)add_req_if_matching(m, &req, now_wall);
    }
    closedir(d);
}

void mux_approval_on_open(struct mux *m, const char *req_id) {
    if (!m || !m->store || !req_id) return;
    char id[BACKMUX_APPROVAL_ID_MAX];
    snprintf(id, sizeof(id), "%.*s", (int)strcspn(req_id, " \t\r\n"), req_id);
    if (!backmux_approval_valid_id(id)) return;
    struct backmux_approval_req req;
    if (backmux_approval_read_req(m->store, id, &req) != 0) return;
    (void)add_req_if_matching(m, &req, wall_ms());
}

void mux_approval_on_done(struct mux *m, const char *args) {
    if (!m || !args || !m->approvals) return;
    char id[BACKMUX_APPROVAL_ID_MAX] = "", dec[16] = "", by[ALIAS_MAX_LEN + 32] = "";
    if (sscanf(args, "%63s %15s %95s", id, dec, by) < 2) return;
    int idx = find_req(m->approvals, id);
    if (idx < 0) return;
    remove_at(m->approvals, idx);
    const char *verb = !strcmp(dec, "allow") ? "authorized" : "denied";
    if (by[0]) set_banner(m, "Sign-in %s by %s", verb, by);
    else set_banner(m, "Sign-in %s", verb);
}

static void answer_request(struct mux *m, int idx, const char *decision) {
    struct mux_approvals *a = m->approvals;
    if (!a || idx < 0 || idx >= a->count) return;
    char id[BACKMUX_APPROVAL_ID_MAX];
    snprintf(id, sizeof(id), "%s", a->items[idx].id);
    char dec_path[BACKMUX_PATH_MAX];
    if (backmux_approval_dec_path(m->store, id, dec_path, sizeof(dec_path)) != 0) return;

    char by[ALIAS_MAX_LEN + 32];
    snprintf(by, sizeof(by), "%s:z%d", m->me[0] ? m->me : "terminal", mux_view_zone(m) + 1);

    /* SECURITY: ONLY a terminal's interactive popup writes .decision. Do NOT
     * add any CLI command that writes .decision, so an agent that started a
     * sign-in cannot approve it itself. Atomic O_CREAT | O_EXCL guarantees
     * that when multiple terminals are open, the first answer wins. */
    int fd = open(dec_path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd >= 0) {
        FILE *f = fdopen(fd, "w");
        if (f) {
            fputs("{\"decision\":\"", f);
            backmux_json_escape(f, decision);
            fputs("\",\"by\":\"", f);
            backmux_json_escape(f, by);
            fputs("\"}\n", f);
            (void)fflush(f);
            (void)fsync(fileno(f));
            (void)fclose(f);
        } else {
            close(fd);
        }
        remove_at(a, idx);
        char line[256];
        snprintf(line, sizeof(line), "approval_done %s %s %s", id, decision, by);
        mux_share_broadcast(m, line);
        set_banner(m, "Sign-in %s by %s", !strcmp(decision, "allow") ? "authorized" : "denied", by);
    } else if (errno == EEXIST) {
        struct backmux_approval_decision prev;
        remove_at(a, idx);
        if (backmux_approval_read_decision(m->store, id, &prev) == 0) {
            const char *verb = !strcmp(prev.decision, "allow") ? "authorized" : "denied";
            set_banner(m, "Sign-in already %s by %s", verb, prev.by[0] ? prev.by : "another terminal");
        } else {
            set_banner(m, "Sign-in already answered");
        }
    } else {
        remove_at(a, idx);
        set_banner(m, "Sign-in request expired");
    }
}

void mux_approval_authorize_newest(struct mux *m) {
    if (!m || !m->approvals || m->approvals->count <= 0) {
        if (m) mux_notice(m, "no pending sign-in request");
        return;
    }
    answer_request(m, m->approvals->count - 1, "allow");
}

bool mux_approval_active(const struct mux *m) {
    if (!m || !m->approvals) return false;
    return m->approvals->count > 0 || (m->approvals->banner[0] && m->now < m->approvals->banner_until);
}

int64_t mux_approval_due(const struct mux *m) {
    if (!m || !m->approvals || !m->approvals->banner[0]) return -1;
    if (m->now >= m->approvals->banner_until) return -1;
    return m->approvals->banner_until - m->now;
}

void mux_approval_draw(struct mux *m) {
    struct mux_approvals *a = m ? m->approvals : NULL;
    if (!a) return;
    a->box_y0 = a->box_y1 = a->box_x0 = a->box_x1 = 0;
    a->btn_row = -1;
    a->auth_x0 = a->auth_x1 = a->deny_x0 = a->deny_x1 = a->close_x0 = a->close_x1 = 0;

    int bar_row = mux_bar_on(m) ? m->trows - 1 : m->trows;
    if (bar_row < 1 || m->tcols < 20) return;

    if (a->count == 0) {
        if (a->banner[0] && m->now < a->banner_until) {
            int r = bar_row - 1;
            comp_fill(m->comp, r, 0, m->tcols, &ST_NOTE);
            mux_put(m, r, 1, m->tcols - 2, a->banner, &ST_NOTE);
        }
        return;
    }

    const struct backmux_approval_req *req = &a->items[a->count - 1];
    char msg[256];
    snprintf(msg, sizeof(msg), "Sign-in: %s on %s (%s)", req->agent, req->machine, req->host);

    static const char b_auth[] = "[Authorize]";
    static const char b_deny[] = "[Deny]";
    static const char b_close[] = "[x]";
    int btn_w = (int)strlen(b_auth) + 1 + (int)strlen(b_deny) + 1 + (int)strlen(b_close);

    bool framed = bar_row >= 3 && m->tcols >= btn_w + 8;
    int y = framed ? bar_row - 3 : bar_row - 1;
    int h = framed ? 3 : 1;
    int x = 0, w = m->tcols;
    int row = framed ? y + 1 : y;

    a->box_y0 = y;
    a->box_y1 = y + h;
    a->box_x0 = x;
    a->box_x1 = x + w;
    a->btn_row = row;

    if (framed) {
        char title[32];
        if (a->count > 1) snprintf(title, sizeof(title), "Sign-in (+%d)", a->count - 1);
        else snprintf(title, sizeof(title), "Sign-in");
        mux_draw_frame(m, y, x, h, w, title, "Ctrl-Space a: authorize");
    } else {
        comp_fill(m->comp, row, x, w, &ST_BOX);
    }

    int pad = framed ? 2 : 1;
    int right_edge = x + w - pad;
    int bx = right_edge - btn_w;
    if (bx < x + pad) bx = x + pad;

    int text_max = bx - (x + pad) - 2;
    if (text_max > 0) mux_put(m, row, x + pad, text_max, msg, &ST_FRAME_TITLE);

    int cx = bx;
    a->auth_x0 = cx;
    cx += mux_put(m, row, cx, right_edge - cx, b_auth, &ST_BTN_ZOOM);
    a->auth_x1 = cx;
    cx++;
    a->deny_x0 = cx;
    cx += mux_put(m, row, cx, right_edge - cx, b_deny, &ST_BAD);
    a->deny_x1 = cx;
    cx++;
    a->close_x0 = cx;
    cx += mux_put(m, row, cx, right_edge - cx, b_close, &ST_BOX_DIM);
    a->close_x1 = cx;
}

bool mux_approval_mouse(struct mux *m, int b, int row, int col, bool release) {
    struct mux_approvals *a = m ? m->approvals : NULL;
    if (!a || a->count <= 0) return false;
    if (row < a->box_y0 || row >= a->box_y1 || col < a->box_x0 || col >= a->box_x1) return false;
    bool motion = (b & 32) != 0;
    bool wheel = (b & 64) != 0;
    int button = b & 3;
    bool press = !motion && !release && !wheel;
    if (press && button == 0 && row == a->btn_row) {
        if (col >= a->auth_x0 && col < a->auth_x1) {
            answer_request(m, a->count - 1, "allow");
        } else if (col >= a->deny_x0 && col < a->deny_x1) {
            answer_request(m, a->count - 1, "deny");
        } else if (col >= a->close_x0 && col < a->close_x1) {
            remove_at(a, a->count - 1);
            m->dirty = true;
        }
    }
    return true;
}
