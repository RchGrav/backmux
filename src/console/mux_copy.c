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
    size_t first, last;
    range_bounds(snap, r0, c0, r1, c1, &first, &last);
    for (int row = (int)(first / snap->cols); row <= (int)(last / snap->cols) && row < p->rows; row++) {
        size_t base = (size_t)row * snap->cols;
        int left = first > base ? (int)(first - base) : 0;
        int end = last - base < snap->cols ? (int)(last - base + 1) : snap->cols;
        if (end > p->cols) end = p->cols;
        if (end <= left) continue;
        struct backmux_snapshot line = {.rows = 1, .cols = end - left, .cells = snap->cells + base + left};
        comp_blit(m->comp, &line, p->row + row, p->col + left, 1, end - left);
        comp_restyle(m->comp, p->row + row, p->col + left, end - left, &ST_SEL);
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
                            const uint8_t *wraps_arr, const struct pane *p, int r0, int c0, int r1, int c1,
                            bool next_line) {
    size_t first, last;
    range_bounds(snap, r0, c0, r1, c1, &first, &last);
    for (size_t at = first; at <= last;) {
        size_t row = at / snap->cols, next = (row + 1) * snap->cols;
        size_t end = next <= last ? next : last + 1;
        bool wraps = false;
        if (next <= last || next_line) {
            if (wraps_arr && row + 1 < snap->rows) wraps = wraps_arr[row + 1] != 0;
            else if (p && p->scr) wraps = backmux_screen_row_continues(p->scr, (int)row + 1);
            else if (row + 1 < snap->rows) wraps = (snap->cells[next].flags & BACKMUX_CELL_WRAPPED) != 0;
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
    free(m->copying.wraps);
    memset(&m->copying, 0, sizeof(m->copying));
}

/* Freeze the pane on the captured snapshot while dragging so streaming output
 * cannot scroll text out from under the selection. */
bool mux_copy_blit(struct mux *m, const struct pane *p) {
    if (m->copying.pane != p || !m->copying.snap.cells) return false;
    comp_blit(m->comp, &m->copying.snap, p->row, p->col, p->rows, p->cols);
    return true;
}

bool mux_copy_mouse(struct mux *m, struct pane *p, int b, int row, int col, bool release) {
    int button = b & 3;
    if ((b & 64) || (button != 0 && !(release && button == 3))) return false;
    if (!m->copying.pane) {
        if (!p || release || (b & 32)) return false;
        mux_copy_cancel(m);
        m->copying.pane = p;
        m->copying.row = m->copying.end_row = clamp_index(row - p->row, p->rows);
        m->copying.col = m->copying.end_col = clamp_index(col - p->col, p->cols);
        if (backmux_screen_snapshot(p->scr, &m->copying.snap) == 0 && m->copying.snap.rows > 0) {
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
    m->copying.end_row = clamp_index(row - selected->row, selected->rows);
    m->copying.end_col = clamp_index(col - selected->col, selected->cols);
    m->dirty = true;
    if (release) {
        if (m->copying.row != m->copying.end_row || m->copying.col != m->copying.end_col) {
            struct mux_copy_buffer next = {0};
            if (m->copying.snap.cells) {
                bool ok = copy_snap_range(&next, &m->copying.snap, m->copying.wraps, selected,
                                          m->copying.row, m->copying.col, m->copying.end_row, m->copying.end_col, false);
                (void)finish_copy(m, next, ok);
            } else {
                struct backmux_snapshot snap;
                if (backmux_screen_snapshot(selected->scr, &snap) == 0) {
                    bool ok = copy_snap_range(&next, &snap, NULL, selected,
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

/* Read at most one viewport at a time. Keep one row of overlap for the
 * continuation flag when a wrapped line crosses a page boundary. */
void mux_copy_spatial(struct mux *m, struct mux_scroll *s) {
    uint64_t top = s->spatial_max - s->spatial_up;
    uint64_t a = s->sp_anchor, b = top + s->select_row;
    int left = s->sp_col, right = s->select_col;
    if (a > b) {
        uint64_t row = a;
        a = b;
        b = row;
        left = s->select_col;
        right = s->sp_col;
    }
    struct mux_copy_buffer next = {0};
    struct backmux_snapshot page = {0};
    bool ok = true;
    while (a != b || left != right || next.len) {
        uint64_t start = a > s->spatial_max ? s->spatial_max : a;
        if (a >= top && b < top + s->rows) start = top;
        if (!mux_scroll_frame(s, start, &page)) {
            ok = false;
            break;
        }
        bool more = b >= start + page.rows;
        int last = more ? (page.rows > 1 ? page.rows - 2 : 0) : (int)(b - start);
        ok = copy_snap_range(&next, &page, NULL, NULL, (int)(a - start), left, last,
                             more ? page.cols - 1 : right, more);
        if (!ok || !more) break;
        a = start + last + 1;
        left = 0;
    }
    backmux_snapshot_free(&page);
    backmux_snapshot_free(&s->frozen);
    s->dragging = s->sp_sel = s->drawn = false;
    (void)finish_copy(m, next, ok);
}

bool mux_image_allowed(struct mux *m) {
    struct pane *p = m->active;
    return p && p->visible && !p->ended && !p->machine[0] && !p->interface && !p->detach_ms &&
           !m->lead && m->prompt == PROMPT_NONE && m->fl == FL_NONE && !m->help &&
           !mux_pane_menu_is_open(m) && m->pn.keys >= PANEL_NONE && !m->copying.pane &&
           !mux_play_on(m, p) && !mux_scroll_on(m, p) && !(m->chat && chat_has_keyboard(m->chat));
}

/* The compositor owns broker sockets, not the PTY master. Query the terminal
 * foreground group via the pane root, including an agent behind a launcher. */
static bool image_target(struct mux *m, char key[256], char agent[AGENT_NAME_MAX]) {
    if (!mux_image_allowed(m) || m->mode != MODE_NONE || m->pn.keys != PANEL_NONE) return false;
    struct pane *p = m->active;
    pid_t fg;
    if (!p->id[0] || backmux_proc_foreground_group(p->pid, &fg) || fg <= 0) return false;
    pid_t pid = backmux_foreground_agent_pid(fg, agent, AGENT_NAME_MAX);
    if (!pid) {
        agent[0] = 0;
        pid = fg;
    }
    uint64_t started, dev, ino;
    char state;
    if (getpgid(pid) != fg || backmux_read_proc_stat_tokens(pid, &state, &started) ||
        state == 'Z' || backmux_read_proc_exe(pid, &dev, &ino)) return false;
    int n = snprintf(key, 256, "%s:%d:%d:%d:%llu:%llu:%llu:%s", p->id, (int)p->pid, (int)fg,
                     (int)pid, (unsigned long long)started, (unsigned long long)dev,
                     (unsigned long long)ino, agent);
    return n > 0 && n < 256;
}

void mux_image_start(struct mux *m, const char *expected) {
    char key[256], agent[AGENT_NAME_MAX];
    if (m->image) mux_notice(m, "Image paste already in progress");
    else if (!image_target(m, key, agent) || (expected && strcmp(expected, agent)))
        mux_notice(m, "Image paste needs a local foreground program");
    else if (!(m->image = bm_image_start(key))) mux_notice(m, "Cannot start image paste");
}

void mux_image_done(struct mux *m, bool cancel) {
    if (!m->image) return;
    char key[256], agent[AGENT_NAME_MAX], path[256];
    bool active = !cancel && image_target(m, key, agent);
    bool ok = bm_image_finish(m->image, active ? key : NULL, path, sizeof(path));
    m->image = NULL;
    if (!active) return;
    if (!ok) {
        mux_notice(m, "Image paste cancelled or clipboard image unavailable");
        return;
    }
    struct backmux_screen_modes modes;
    backmux_screen_modes(m->active->scr, &modes);
    char text[288];
    int len = snprintf(text, sizeof(text), "%s%s%s%s", modes.bracketed_paste ? "\033[200~" : "",
                       !strcmp(agent, "gemini") ? "@" : "", path, modes.bracketed_paste ? "\033[201~" : "");
    if (mux_pane_send(m->active, text, (size_t)len)) mux_notice(m, "Cannot paste image path");
    else m->active->prompt_empty = false;
}
