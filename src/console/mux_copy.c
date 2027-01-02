/* Copy a range of terminal cells. A copy
 * goes to the system clipboard (OSC 52 and the local clipboard tools) and
 * is not kept: the terminal's own paste key pastes it. */
#include "mux_scroll_internal.h"
#include "backmux/app.h"
#include "backmux/platform.h"

#define MUX_COPY_LIMIT (1024u * 1024u)

static bool append(struct mux_copy_buffer *b, const char *text, size_t len) {
    if (len > MUX_COPY_LIMIT - b->len) return false;
    if (b->len + len > b->cap) {
        size_t cap = b->cap ? b->cap : 4096;
        while (cap < b->len + len) cap *= 2;
        char *data = realloc(b->data, cap);
        if (!data) return false;
        b->data = data;
        b->cap = cap;
    }
    if (len) memcpy(b->data + b->len, text, len);
    b->len += len;
    return true;
}

/* OSC 52 asks the outer terminal to copy the selected text into its clipboard. */
static void copy_to_terminal(int tty_fd, const char *data, size_t len) {
    if (tty_fd < 0 || !len) return;
    static const char alphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    static const char prefix[] = "\033]52;c;";
    size_t header = sizeof(prefix) - 1;
    char *message = malloc(header + 4 * ((len + 2) / 3) + 1);
    if (!message) return;
    memcpy(message, prefix, header);
    size_t out = header;
    for (size_t i = 0; i < len; i += 3) {
        unsigned a = (unsigned char)data[i];
        bool two = i + 1 < len, three = i + 2 < len;
        unsigned x = two ? (unsigned char)data[i + 1] : 0;
        unsigned y = three ? (unsigned char)data[i + 2] : 0;
        message[out++] = alphabet[a >> 2];
        message[out++] = alphabet[((a & 3) << 4) | (x >> 4)];
        message[out++] = two ? alphabet[((x & 15) << 2) | (y >> 6)] : '=';
        message[out++] = three ? alphabet[y & 63] : '=';
    }
    message[out++] = '\a';
    (void)backmux_console_write_wait(tty_fd, message, out);
    free(message);
}

/* Also feed local clipboard tools for terminals that ignore OSC 52. */
static void copy_to_system_clipboard(const char *data, size_t len) {
    if (!len) return;
#ifdef BACKMUX_TESTING
    if (!getenv("BACKMUX_TEST_CLIPBOARD")) return;
#endif
    const char *wayland = getenv("WAYLAND_DISPLAY");
    const char *xdisplay = getenv("DISPLAY");
    const char *wsl = getenv("WSL_DISTRO_NAME");
    if (!wsl || !*wsl) wsl = getenv("WSL_INTEROP");
    char paths[6][BACKMUX_PATH_MAX];
    char *argv[6][6] = {{0}};
    int ncmds = 0;
    if (wsl && *wsl && !getenv("BACKMUX_TEST_CLIPBOARD")) {
        /* clip.exe interprets UTF-8 as the console code page. Windows
         * PowerShell can read the pipe explicitly as UTF-8. The selection
         * stays on stdin, including any quotes or shell syntax. */
        const char *ps = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";
        size_t ascii = 0;
        while (ascii < len && (unsigned char)data[ascii] < 128) ascii++;
        if (ascii < len && access(ps, X_OK) == 0) {
            snprintf(paths[ncmds], sizeof(paths[0]), "%s", ps);
            argv[ncmds][0] = "powershell.exe";
            argv[ncmds][1] = "-NoProfile";
            argv[ncmds][2] = "-NonInteractive";
            argv[ncmds][3] = "-Command";
            argv[ncmds][4] = "$ErrorActionPreference='Stop'; [Console]::InputEncoding=[Text.UTF8Encoding]::new($false); "
                             "Set-Clipboard -Value ([Console]::In.ReadToEnd())";
            ncmds++;
        }
        if (backmux_find_binary_path("clip.exe", paths[ncmds], sizeof(paths[0])) == 0) {
            argv[ncmds][0] = "clip.exe";
            ncmds++;
        } else if (access("/mnt/c/Windows/System32/clip.exe", X_OK) == 0) {
            snprintf(paths[ncmds], sizeof(paths[0]), "%s", "/mnt/c/Windows/System32/clip.exe");
            argv[ncmds][0] = "clip.exe";
            ncmds++;
        }
    }
    if (backmux_find_binary_path("pbcopy", paths[ncmds], sizeof(paths[0])) == 0) {
        argv[ncmds][0] = "pbcopy";
        ncmds++;
    }
    if (wayland && *wayland && ncmds < 6 && backmux_find_binary_path("wl-copy", paths[ncmds], sizeof(paths[0])) == 0) {
        argv[ncmds][0] = "wl-copy";
        ncmds++;
    }
    if (xdisplay && *xdisplay && ncmds < 6 && backmux_find_binary_path("xclip", paths[ncmds], sizeof(paths[0])) == 0) {
        argv[ncmds][0] = "xclip";
        argv[ncmds][1] = "-selection";
        argv[ncmds][2] = "clipboard";
        ncmds++;
    }
    if (xdisplay && *xdisplay && ncmds < 6 && backmux_find_binary_path("xsel", paths[ncmds], sizeof(paths[0])) == 0) {
        argv[ncmds][0] = "xsel";
        argv[ncmds][1] = "--clipboard";
        argv[ncmds][2] = "--input";
        ncmds++;
    }
    if (!ncmds) return;
    pid_t mid = fork();
    if (mid < 0) return;
    if (mid > 0) {
        while (waitpid(mid, NULL, 0) < 0 && errno == EINTR) {}
        return;
    }
    if (fork() != 0) _exit(0);
    (void)setsid();
    signal(SIGPIPE, SIG_IGN);
    signal(SIGINT, SIG_IGN);
    signal(SIGTERM, SIG_DFL);
    signal(SIGALRM, SIG_DFL);
    int devnull = open("/dev/null", O_RDWR);
    if (devnull >= 0) {
        (void)dup2(devnull, STDIN_FILENO);
        (void)dup2(devnull, STDOUT_FILENO);
        (void)dup2(devnull, STDERR_FILENO);
    }
    for (int fd = 3; fd < 1024; fd++) close(fd);
    alarm(5);
    for (int i = 0; i < ncmds; i++) {
        int p[2];
        if (pipe(p) != 0) _exit(1);
        pid_t pid = fork();
        if (pid == 0) {
            close(p[1]);
            if (dup2(p[0], STDIN_FILENO) < 0) _exit(126);
            close(p[0]);
            execv(paths[i], argv[i]);
            _exit(127);
        }
        close(p[0]);
        if (pid > 0) {
            (void)backmux_write_all(p[1], data, len);
            close(p[1]);
            int st = 0;
            while (waitpid(pid, &st, 0) < 0 && errno == EINTR) {}
            if (WIFEXITED(st) && WEXITSTATUS(st) == 0) _exit(0);
        } else {
            close(p[1]);
        }
    }
    _exit(0);
}

void backmux_console_copy_external(int tty_fd, const char *data, size_t len) {
    copy_to_terminal(tty_fd, data, len);
    copy_to_system_clipboard(data, len);
}

static bool finish_copy(struct mux *m, struct mux_copy_buffer next, bool ok) {
    if (!ok || !next.len) {
        free(next.data);
        if (!ok) mux_notice(m, "Cannot copy the selection: a copy holds up to 1 MiB.");
        return false;
    }
    backmux_console_copy_external(STDOUT_FILENO, next.data, next.len);
    mux_notice(m, "Copied %zu bytes", next.len);
    free(next.data);
    return true;
}

void mux_pane_take_clipboard(struct mux *m, struct pane *p) {
    char *data = NULL;
    size_t len = 0;
    if (!backmux_screen_take_clipboard(p->scr, &data, &len)) return;
    struct mux_copy_buffer next = {.data = data, .len = len, .cap = len};
    (void)finish_copy(m, next, true);
}

static int clamp_index(int index, int size) {
    if (index < 0) return 0;
    return index < size ? index : size - 1;
}

static void range_bounds(const struct backmux_snapshot *snap, int r0, int c0, int r1, int c1, size_t *first, size_t *last) {
    size_t a = (size_t)clamp_index(r0, snap->rows) * snap->cols + clamp_index(c0, snap->cols);
    size_t b = (size_t)clamp_index(r1, snap->rows) * snap->cols + clamp_index(c1, snap->cols);
    *first = a < b ? a : b;
    *last = a < b ? b : a;
    if (*first % snap->cols && snap->cells[*first].width == 0) (*first)--;
    if (*last % snap->cols + 1 < snap->cols && snap->cells[*last].width == 2) (*last)++;
}

/* Highlight the same cells that will be copied. Paint over weather and
 * artwork without modifying either the frozen page or the simulation. */
static void draw_range(struct mux *m, const struct pane *p, const struct backmux_snapshot *snap,
                       int r0, int c0, int r1, int c1) {
    if (!p || !p->visible || !snap->cells || !snap->rows || !snap->cols || (r0 == r1 && c0 == c1)) return;
    struct bm_viewport_map vp = bm_viewport_compute(snap->cols, snap->rows, (uint16_t)p->cols, (uint16_t)p->rows,
                                                    p->pan_right, p->pan_up);
    if (!vp.visible_rows || !vp.visible_cols) return;
    size_t first, last;
    range_bounds(snap, r0, c0, r1, c1, &first, &last);
    int vis_r0 = (int)vp.src_y, vis_r1 = vis_r0 + (int)vp.visible_rows;
    int vis_c0 = (int)vp.src_x, vis_c1 = vis_c0 + (int)vp.visible_cols;
    for (int row = (int)(first / snap->cols); row <= (int)(last / snap->cols) && row < vis_r1; row++) {
        if (row < vis_r0) continue;
        size_t base = (size_t)row * snap->cols;
        int left = first > base ? (int)(first - base) : 0;
        int end = last - base < snap->cols ? (int)(last - base + 1) : snap->cols;
        if (left < vis_c0) left = vis_c0;
        if (end > vis_c1) end = vis_c1;
        if (end <= left) continue;
        int dst_row = p->row + (int)vp.dst_y + (row - vis_r0);
        int dst_col = p->col + (int)vp.dst_x + (left - vis_c0);
        struct backmux_snapshot line = {.rows = 1, .cols = (uint16_t)(end - left), .cells = snap->cells + base + left};
        comp_blit(m->comp, &line, dst_row, dst_col, 1, end - left);
        comp_restyle(m->comp, dst_row, dst_col, end - left, &ST_SEL, true);
    }
}

void mux_copy_draw(struct mux *m) {
    if (m->dry) return;
    if (m->copying.pane)
        draw_range(m, m->copying.pane, &m->copying.snap, m->copying.row, m->copying.col,
                   m->copying.end_row, m->copying.end_col);
    struct mux_scroll *s = m->scroll;
    if (!s || !s->sp_sel || !s->drawn || !s->ready) return;
    uint64_t top = s->spatial_max - s->spatial_up;
    int r = 0, c = 0;
    if (s->sp_anchor >= top + s->rows) {
        r = s->rows - 1;
        c = s->cols - 1;
    } else if (s->sp_anchor >= top) {
        r = (int)(s->sp_anchor - top);
        c = s->sp_col;
    }
    draw_range(m, s->pane, &s->frame, r, c, s->select_row, s->select_col);
}

static bool copy_snap_range(struct mux_copy_buffer *b, const struct backmux_snapshot *snap,
                            const uint8_t *wraps_arr, const uint16_t *gutter_arr, const uint16_t *cend_arr,
                            const struct pane *p, int r0, int c0, int r1, int c1,
                            bool next_line) {
    size_t first, last;
    range_bounds(snap, r0, c0, r1, c1, &first, &last);
    size_t first_row = first / snap->cols;
    for (size_t at = first; at <= last;) {
        size_t row = at / snap->cols, next = (row + 1) * snap->cols;
        size_t end = next <= last ? next : last + 1;
        bool wraps = false;
        if (next <= last || next_line) {
            if (wraps_arr && row + 1 < snap->rows) wraps = wraps_arr[row + 1] != 0;
            else if (p && p->scr) wraps = backmux_screen_row_continues(p->scr, (int)row + 1);
            else if (row + 1 < snap->rows) wraps = (snap->cells[next].flags & BACKMUX_CELL_WRAPPED) != 0;
        }
        /* Strip virtual hanging-gutter spaces on Mode 3 wrapped continuation rows. */
        if (row > first_row && wraps_arr && gutter_arr && wraps_arr[row] && gutter_arr[row] > 0) {
            size_t g_skip = row * snap->cols + (size_t)gutter_arr[row];
            if (g_skip > at && g_skip <= end) at = g_skip;
        }
        if (wraps && cend_arr && cend_arr[row] > 0 && cend_arr[row] <= snap->cols) {
            size_t cend = row * snap->cols + (size_t)cend_arr[row];
            if (cend < end) end = cend;
        }
        if ((next <= last || next_line) && !wraps)
            while (end > at && (!snap->cells[end - 1].ch || snap->cells[end - 1].ch == ' ') && snap->cells[end - 1].width)
                end--;
        for (; at < end; at++) {
            const struct backmux_cell *cell = &snap->cells[at];
            if (!cell->width) continue;
            char utf8[BACKMUX_CELL_UTF8];
            size_t n = backmux_cell_utf8(cell, utf8);
            if (n == 0 && !append(b, " ", 1)) return false;
            if (!append(b, utf8, n)) return false;
        }
        if ((next <= last || next_line) && !wraps && !append(b, "\n", 1)) return false;
        at = next;
    }
    return true;
}

void mux_copy_cancel(struct mux *m) {
    if (!m) return;
    backmux_snapshot_free(&m->copying.snap);
    bm_live_rows_free(m->copying.rows);
    free(m->copying.wraps);
    free(m->copying.gutter);
    free(m->copying.content_end);
    memset(&m->copying, 0, sizeof(m->copying));
}

/* Freeze the pane on the captured snapshot while dragging so streaming output
 * cannot scroll text out from under the selection. */
bool mux_copy_blit(struct mux *m, const struct pane *p) {
    if (m->copying.pane != p || !m->copying.snap.cells) return false;
    if (p->display_mode == BM_DMODE_BEHAVIORAL && m->copying.snap.rows == p->rows && m->copying.snap.cols == p->cols) {
        comp_blit(m->comp, &m->copying.snap, p->row, p->col, p->rows, p->cols);
        return true;
    }
    mux_viewport_blit(m, (struct pane *)p, &m->copying.snap);
    return true;
}

static int resolve_grapheme_col(const struct backmux_snapshot *snap, int row, int col) {
    if (!snap || !snap->cells || row < 0 || row >= snap->rows || col <= 0 || col >= snap->cols) return col;
    const struct backmux_cell *r = &snap->cells[(size_t)row * snap->cols];
    return r[col].width == 0 && r[col - 1].width == 2 ? col - 1 : col;
}

bool mux_copy_mouse(struct mux *m, struct pane *p, int b, int row, int col, bool release) {
    int button = b & 3;
    if ((b & 64) || (button != 0 && !(release && button == 3))) return false;
    if (!m->copying.pane) {
        if (!p || release || (b & 32)) return false;
        struct backmux_snapshot snap = {0};
        uint8_t *m3_wraps = NULL;
        uint16_t *m3_gutter = NULL, *m3_cend = NULL;
        bool is_m3 = p->display_mode == BM_DMODE_BEHAVIORAL &&
                     mux_display_mode_copy_snapshot(p, &snap, &m3_wraps, &m3_gutter, &m3_cend);
        if (!is_m3 && (backmux_screen_snapshot(p->scr, &snap) != 0 || snap.rows <= 0 || snap.cols <= 0)) {
            backmux_snapshot_free(&snap);
            return false;
        }
        uint16_t sc = 0, sr = 0;
        if (is_m3) {
            int pc = col - p->col, pr = row - p->row;
            if (pc < 0 || pr < 0 || pc >= snap.cols || pr >= snap.rows) {
                backmux_snapshot_free(&snap); free(m3_wraps); free(m3_gutter); free(m3_cend);
                return false;
            }
            sc = (uint16_t)pc; sr = (uint16_t)pr;
        } else {
            struct bm_viewport_map vp = bm_viewport_compute(snap.cols, snap.rows, (uint16_t)p->cols, (uint16_t)p->rows,
                                                            p->pan_right, p->pan_up);
            if (!bm_viewport_pane_to_mouse(vp, col - p->col, row - p->row, &sc, &sr)) {
                backmux_snapshot_free(&snap);
                return false;
            }
        }
        mux_copy_cancel(m);
        m->copying.pane = p;
        m->copying.snap = snap;
        /* A wheel event may transfer the drag into history after a release
         * of synchronized output. Keep both halves of the pressed frame. */
        if (p->live_rows) m->copying.rows = bm_live_rows_snapshot(p->live_rows);
        m->copying.row = m->copying.end_row = (int)sr;
        m->copying.col = m->copying.end_col = resolve_grapheme_col(&m->copying.snap, (int)sr, (int)sc);
        if (is_m3) {
            m->copying.wraps = m3_wraps;
            m->copying.gutter = m3_gutter;
            m->copying.content_end = m3_cend;
        } else {
            m->copying.wraps = calloc(m->copying.snap.rows, 1);
            if (m->copying.wraps)
                for (int r = 0; r < m->copying.snap.rows; r++)
                    m->copying.wraps[r] = backmux_screen_row_continues(p->scr, r) ? 1 : 0;
        }
        return true;
    }
    const struct pane *selected = m->active;
    if (selected != m->copying.pane || !selected->visible) {
        mux_copy_cancel(m);
        return false;
    }
    uint16_t s_cols = m->copying.snap.cols ? m->copying.snap.cols : (uint16_t)selected->cols;
    uint16_t s_rows = m->copying.snap.rows ? m->copying.snap.rows : (uint16_t)selected->rows;
    struct bm_viewport_map vp = bm_viewport_compute(s_cols, s_rows, (uint16_t)selected->cols, (uint16_t)selected->rows,
                                                    selected->pan_right, selected->pan_up);
    int er = (int)vp.src_y + clamp_index(row - selected->row - (int)vp.dst_y, (int)vp.visible_rows);
    int ec = (int)vp.src_x + clamp_index(col - selected->col - (int)vp.dst_x, (int)vp.visible_cols);
    m->copying.end_row = er;
    m->copying.end_col = resolve_grapheme_col(&m->copying.snap, er, ec);
    m->dirty = true;
    if (release) {
        if (m->copying.row != m->copying.end_row || m->copying.col != m->copying.end_col) {
            struct mux_copy_buffer next = {0};
            if (m->copying.snap.cells) {
                bool ok = copy_snap_range(&next, &m->copying.snap, m->copying.wraps, m->copying.gutter, m->copying.content_end, selected,
                                          m->copying.row, m->copying.col, m->copying.end_row, m->copying.end_col, false);
                (void)finish_copy(m, next, ok);
            } else {
                struct backmux_snapshot snap;
                if (backmux_screen_snapshot(selected->scr, &snap) == 0) {
                    bool ok = copy_snap_range(&next, &snap, NULL, NULL, NULL, selected,
                                              m->copying.row, m->copying.col, m->copying.end_row, m->copying.end_col, false);
                    backmux_snapshot_free(&snap);
                    (void)finish_copy(m, next, ok);
                }
            }
        }
        mux_copy_cancel(m);
    }
    return true;
}

/* A release can span more pages than the archive cache retains. Keep the
 * next unread row and the text already gathered until the worker wakes us.
 * The selection owns the pinned ring, live grid and pressed frame. */
struct mux_scroll_copy {
    struct mux_copy_buffer text;
    uint64_t first, last, top, max;
    int left, right;
    bool pending_break;
};

void mux_copy_spatial_rebase(struct mux_scroll *s, uint64_t split, uint64_t added) {
    struct mux_scroll_copy *c = s->copy;
    if (c->first >= split) c->first += added;
    if (c->last >= split) c->last += added;
    if (c->top >= split) c->top += added;
    c->max += added;
}

void mux_copy_spatial_cancel(struct mux_scroll *s) {
    if (!s->copy) return;
    free(s->copy->text.data);
    free(s->copy);
    s->copy = NULL;
}

static struct mux_scroll_copy selection(const struct mux_scroll *s) {
    uint64_t top = s->spatial_max - s->spatial_up;
    uint64_t end = top + s->select_row;
    bool reverse = s->sp_anchor > end;
    return (struct mux_scroll_copy){
        .first = reverse ? end : s->sp_anchor, .last = reverse ? s->sp_anchor : end,
        .left = reverse ? s->select_col : s->sp_col, .right = reverse ? s->sp_col : s->select_col,
        .top = top, .max = s->spatial_max,
    };
}

void mux_copy_spatial(struct mux *m, struct mux_scroll *s) {
    struct mux_scroll_copy c = s->copy ? *s->copy : selection(s);
    /* A preceding archive window may have been prepended while loading.
     * The pressed document is pinned, so no rows can be added at its end. */
    uint64_t added = s->spatial_max - c.max;
    c.first += added;
    c.last += added;
    c.top += added;
    c.max = s->spatial_max;
    struct backmux_snapshot page = {0};
    bool ok = true;
    s->dragging = false;
    while (c.first != c.last || c.left != c.right || c.text.len) {
        uint64_t start = c.first > c.max ? c.max : c.first;
        if (c.first >= c.top && c.last < c.top + s->rows) start = c.top;
        if (!mux_scroll_frame(s, start, &page)) {
            if (s->page_pending) {
                if (!s->copy) s->copy = malloc(sizeof(*s->copy));
                if (s->copy) {
                    *s->copy = c;
                    backmux_snapshot_free(&page);
                    return;
                }
            }
            mux_notice(m, "Could not read the selected rows.");
            free(c.text.data);
            c.text = (struct mux_copy_buffer){0};
            break;
        }
        /* Normally the last row is lookahead for a soft wrap. In a
         * one-row pane only the following page can tell us how to join. */
        if (c.pending_break && !(page.cells[0].flags & BACKMUX_CELL_WRAPPED)) {
            while (c.text.len && c.text.data[c.text.len - 1] == ' ') c.text.len--;
            if (!(ok = append(&c.text, "\n", 1))) break;
        }
        bool more = c.last >= start + page.rows;
        c.pending_break = more && page.rows == 1;
        int last = more ? (page.rows > 1 ? page.rows - 2 : 0) : (int)(c.last - start);
        ok = copy_snap_range(&c.text, &page, NULL, NULL, NULL, NULL, (int)(c.first - start), c.left,
                             last, more ? page.cols - 1 : c.right, more && !c.pending_break);
        if (!ok || !more) break;
        c.first = start + last + 1;
        c.left = 0;
    }
    backmux_snapshot_free(&page);
    free(s->copy);
    s->copy = NULL;
    mux_scroll_end_drag(s);
    (void)finish_copy(m, c.text, ok);
}
