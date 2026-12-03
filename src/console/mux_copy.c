/* Copy logical glyph ranges so reflow does not insert line breaks. */
#include "mux.h"

#define MUX_COPY_LIMIT (1024u * 1024u)

bool mux_copy_before(struct mux_copy_point a, struct mux_copy_point b) {
    return a.line < b.line || (a.line == b.line && a.glyph < b.glyph);
}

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
    char paths[4][BACKMUX_PATH_MAX];
    char *argv[4][4] = {{0}};
    int ncmds = 0;
    if (backmux_find_binary_path("pbcopy", paths[ncmds], sizeof(paths[0])) == 0) {
        argv[ncmds][0] = "pbcopy";
        ncmds++;
    }
    if (wayland && *wayland && backmux_find_binary_path("wl-copy", paths[ncmds], sizeof(paths[0])) == 0) {
        argv[ncmds][0] = "wl-copy";
        ncmds++;
    }
    if (xdisplay && *xdisplay && backmux_find_binary_path("xclip", paths[ncmds], sizeof(paths[0])) == 0) {
        argv[ncmds][0] = "xclip";
        argv[ncmds][1] = "-selection";
        argv[ncmds][2] = "clipboard";
        ncmds++;
    }
    if (xdisplay && *xdisplay && ncmds < 4 && backmux_find_binary_path("xsel", paths[ncmds], sizeof(paths[0])) == 0) {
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
        if (!ok) mux_notice(m, "Cannot copy selection. The copy buffer holds up to 1 MiB.");
        return false;
    }
    free(m->clipboard.data);
    m->clipboard = next;
    backmux_console_copy_external(STDOUT_FILENO, next.data, next.len);
    mux_notice(m, "Copied %zu bytes", next.len);
    return true;
}

void mux_pane_take_clipboard(struct mux *m, struct pane *p) {
    char *data = NULL;
    size_t len = 0;
    if (!backmux_screen_take_clipboard(p->scr, &data, &len)) return;
    struct mux_copy_buffer next = {.data = data, .len = len, .cap = len};
    (void)finish_copy(m, next, true);
}

static bool copy_range(struct mux_copy_buffer *b, th_reader *reader,
                       struct mux_copy_point first, struct mux_copy_point last) {
    for (uint64_t id = first.line;; id++) {
        th_line_info line;
        if (th_get_line_version(reader, id, TH_NO_TIME, &line) != TH_OK) return false;
        uint64_t at = id == first.line ? first.glyph : 0;
        uint64_t end = id == last.line && last.glyph < line.glyph_count ? last.glyph + 1 : line.glyph_count;
        while (at < end) {
            th_glyph glyphs[128];
            size_t count = (size_t)((end - at) < 128 ? end - at : 128);
            if (th_read_line_glyphs(reader, id, line.version, at, count, glyphs, &count) != TH_OK || !count)
                return false;
            for (size_t i = 0; i < count; i++)
                if (!append(b, glyphs[i].utf8, glyphs[i].utf8_len)) return false;
            at += count;
        }
        if (id == last.line) {
            while (at < line.glyph_count) {
                th_glyph glyph;
                size_t count = 0;
                if (th_read_line_glyphs(reader, id, line.version, at++, 1, &glyph, &count) != TH_OK || !count)
                    return false;
                if (glyph.display_width) break;
                if (!append(b, glyph.utf8, glyph.utf8_len)) return false;
            }
            return true;
        }
        if (!append(b, "\n", 1)) return false;
    }
}

bool mux_copy_selection(struct mux *m, th_reader *reader, struct mux_copy_point a, struct mux_copy_point b) {
    if (mux_copy_before(b, a)) {
        struct mux_copy_point tmp = a;
        a = b;
        b = tmp;
    }
    struct mux_copy_buffer next = {0};
    bool ok = a.line && copy_range(&next, reader, a, b);
    return finish_copy(m, next, ok);
}

static int clamp_index(int index, int size) {
    if (index < 0) return 0;
    return index < size ? index : size - 1;
}

static void screen_range(const struct mux *m, const struct backmux_snapshot *snap, size_t *first, size_t *last) {
    size_t a = (size_t)clamp_index(m->copying.row, snap->rows) * snap->cols + clamp_index(m->copying.col, snap->cols);
    size_t b = (size_t)clamp_index(m->copying.end_row, snap->rows) * snap->cols + clamp_index(m->copying.end_col, snap->cols);
    *first = a < b ? a : b;
    *last = a < b ? b : a;
    if (*first % snap->cols && snap->cells[*first].width == 0) (*first)--;
    if (*last % snap->cols + 1 < snap->cols && snap->cells[*last].width == 2) (*last)++;
}

void mux_copy_highlight(const struct mux *m, const struct pane *p, struct backmux_snapshot *snap) {
    if (m->copying.pane != p || (m->copying.row == m->copying.end_row && m->copying.col == m->copying.end_col)) return;
    size_t first, last;
    screen_range(m, snap, &first, &last);
    for (size_t i = first; i <= last; i++) snap->cells[i].attrs ^= BACKMUX_ATTR_REVERSE;
}

static bool copy_screen(struct mux_copy_buffer *b, const struct mux *m, const struct pane *p,
                        const struct backmux_snapshot *snap) {
    size_t first, last;
    screen_range(m, snap, &first, &last);
    for (size_t at = first; at <= last;) {
        size_t row = at / snap->cols, next = (row + 1) * snap->cols;
        size_t end = next <= last ? next : last + 1;
        bool wraps = next <= last && backmux_screen_row_continues(p->scr, (int)row + 1);
        if (next <= last && !wraps)
            while (end > at && (!snap->cells[end - 1].ch[0] || snap->cells[end - 1].ch[0] == ' ') && snap->cells[end - 1].width)
                end--;
        for (; at < end; at++) {
            const struct backmux_cell *cell = &snap->cells[at];
            if (!cell->width) continue;
            if (!cell->ch[0] && !append(b, " ", 1)) return false;
            for (size_t i = 0; i < BACKMUX_CELL_CHARS && cell->ch[i]; i++) {
                char utf8[4];
                size_t n = backmux_utf8_encode(cell->ch[i], utf8, sizeof(utf8));
                if (!append(b, utf8, n)) return false;
            }
        }
        if (next <= last && !wraps && !append(b, "\n", 1)) return false;
        at = next;
    }
    return true;
}

bool mux_copy_mouse(struct mux *m, struct pane *p, int b, int row, int col, bool release) {
    int button = b & 3;
    if ((b & 64) || (button != 0 && !(release && button == 3))) return false;
    if (!m->copying.pane) {
        if (!p || release || (b & 32)) return false;
        m->copying.pane = p;
        m->copying.row = m->copying.end_row = row - p->row;
        m->copying.col = m->copying.end_col = col - p->col;
        return true;
    }
    const struct pane *selected = m->active;
    if (selected != m->copying.pane || !selected->visible) {
        m->copying.pane = NULL;
        return false;
    }
    m->copying.end_row = clamp_index(row - selected->row, selected->rows);
    m->copying.end_col = clamp_index(col - selected->col, selected->cols);
    m->dirty = true;
    if (release) {
        if (m->copying.row != m->copying.end_row || m->copying.col != m->copying.end_col) {
            struct backmux_snapshot snap;
            if (backmux_screen_snapshot(selected->scr, &snap) == 0) {
                struct mux_copy_buffer next = {0};
                bool ok = copy_screen(&next, m, selected, &snap);
                backmux_snapshot_free(&snap);
                (void)finish_copy(m, next, ok);
            }
        }
        m->copying.pane = NULL;
    }
    return true;
}

void mux_paste(struct mux *m) {
    struct pane *p = m->active;
    if (!p || p->ended) return;
    if (!m->clipboard.len) {
        mux_notice(m, "Copy buffer is empty");
        return;
    }
    struct backmux_screen_modes modes;
    backmux_screen_modes(p->scr, &modes);
    size_t len = m->clipboard.len;
    const char *text = m->clipboard.data;
    char *wrapped = NULL;
    if (modes.bracketed_paste) {
        wrapped = malloc(len + 12);
        if (!wrapped) {
            mux_notice(m, "Cannot prepare paste for %s.", p->name);
            return;
        }
        memcpy(wrapped, "\x1b[200~", 6);
        memcpy(wrapped + 6, text, len);
        memcpy(wrapped + 6 + len, "\x1b[201~", 6);
        text = wrapped;
        len += 12;
    }
    int rc = mux_pane_send(p, text, len);
    free(wrapped);
    if (rc == 0) {
        mux_play_leave(m);
        mux_scroll_leave(m);
    } else mux_notice(m, "Cannot queue paste for %s.", p->name);
}
