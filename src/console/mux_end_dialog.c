#include "mux.h"

/* Snapshot executable names when the user asks. Never display arguments,
 * which can include credentials. Bound the walk even for a large job. */
struct job_names {
    pid_t queue[64];
    int count;
};

static int enqueue(pid_t pid, void *data) {
    struct job_names *jobs = data;
    if (jobs->count < 64) jobs->queue[jobs->count++] = pid;
    return 0;
}

void mux_end_describe(struct mux *m, struct pane *p) {
    struct job_names jobs = {0};
    char names[12][64];
    int n = 0;
    if (!p->machine[0] && p->pid > 0) enqueue(p->pid, &jobs);
    for (int i = 0; i < jobs.count && n < 12; i++) {
        pid_t pid = jobs.queue[i], parent;
        (void)backmux_proc_for_each_child(pid, enqueue, &jobs);
        char name[64] = "";
        if (backmux_proc_parent_and_name(pid, &parent, name, sizeof(name)) || !name[0]) continue;
        if (!i && jobs.count > 1) {
            char **args = NULL;
            int argc = 0;
            if (!backmux_proc_argv(pid, &args, &argc)) {
                bool shell = backmux_argv_is_hosting_shell(argc, args);
                backmux_free_argv_alloc(args, argc);
                if (shell) continue;
            }
        }
        for (unsigned char *c = (unsigned char *)name; *c; c++)
            if (*c < 32 || *c == 127) *c = ' ';
        int j = 0;
        while (j < n && strcmp(names[j], name)) j++;
        if (j == n) snprintf(names[n++], sizeof(name), "%s", name);
    }
    m->end_programs[0] = 0;
    size_t used = 0;
    for (int i = 0; i < n; i++) {
        if (used + strlen(names[i]) + 6 >= sizeof(m->end_programs)) break;
        used += (size_t)snprintf(m->end_programs + used, sizeof(m->end_programs) - used,
                                "%s%s", i ? ", " : "", names[i]);
    }
    if (!used) snprintf(m->end_programs, sizeof(m->end_programs), "%s", p->agent[0] ? p->agent : p->program);
}

static const char cancel[] = "  Cancel  ", terminate[] = "  Terminate  ";

void mux_end_draw(struct mux *m, struct comp_want *want) {
    struct pane *p = m->prompt_pane;
    if (!p || mux_base_slot(m, p) < 0 || !p->visible) {
        mux_end_answer(m, false);
        return;
    }
    want->cursor_visible = false;
    want->bracketed_paste = true;
    int rows = p->rows, cols = p->cols, left = p->col, top = p->row;
    if (cols < 40 || rows < 7) {
        rows = m->arows;
        cols = m->tcols;
        left = top = 0;
    }
    int w = cols < 48 ? cols : 48, h = rows < 10 ? rows : 10;
    int x = left + (cols - w) / 2, y = top + (rows - h) / 2;
    const struct comp_style title = {BACKMUX_ATTR_BOLD, 231, 236};
    const struct comp_style gray = {0, 231, 239}, blue = {BACKMUX_ATTR_BOLD, 231, 26};
    m->end_row = -1;
    if (w < 40 || h < 7) {
        mux_put(m, y, x, w, "Terminate? Enter / Esc", &title);
        return;
    }
    for (int j = 0; j < h; j++) comp_fill(m->comp, y + j, x, w, &ST_BOX);
    int pad = (w - 36) / 2;
    int row = y + (h >= 9);
    mux_put(m, row++, x + pad, 36, "Do you want to terminate running", &title);
    mux_put(m, row++, x + pad, 36, "processes in this pane?", &title);
    if (h >= 8) row++;
    mux_put(m, row++, x + pad, 36, "Closing this pane will terminate", &ST_BOX);
    char body[320];
    snprintf(body, sizeof(body), "the running processes%s%s.", m->end_programs[0] ? ", including " : "", m->end_programs);
    m->end_row = y + h - 1 - (h >= 9);
    const char *text = body;
    while (*text && row < m->end_row) {
        bool last = row + 1 == m->end_row;
        int width = last && mux_text_cols(text) > 36 ? 35 : 36;
        size_t n = 0, space = 0;
        for (int i = 0; text[n] && i < width; i++) {
            uint32_t cp;
            if (text[n] == ' ') space = n;
            n += comp_utf8_next(text + n, strlen(text + n), &cp);
        }
        if (text[n] && space && !last) n = space;
        int used = comp_text(m->comp, row, x + pad, width, text, n, &ST_BOX);
        if (last && text[n]) comp_put(m->comp, row, x + pad + used, 0x2026, &ST_BOX);
        text += n;
        while (*text == ' ') text++;
        row++;
    }
    m->terminate_x = x + w - pad - (int)strlen(terminate);
    m->cancel_x = m->terminate_x - 2 - (int)strlen(cancel);
    mux_put(m, m->end_row, m->cancel_x, strlen(cancel), cancel, &gray);
    mux_put(m, m->end_row, m->terminate_x, strlen(terminate), terminate, &blue);
}

void mux_end_click(struct mux *m, int row, int col) {
    if (row != m->end_row) return;
    bool yes = col >= m->terminate_x && col < m->terminate_x + (int)strlen(terminate);
    if (!yes && !(col >= m->cancel_x && col < m->cancel_x + (int)strlen(cancel))) return;
    m->dismiss_press = true;
    mux_end_answer(m, yes);
}
