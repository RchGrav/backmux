/* console/mux_links.c - the processes of linked machines in the terminal
 * (docs/linked-workspaces.md, section 8). The link (runtime/linked_machines.c)
 * keeps each linked machine's process records in <store>/links/NAME.list;
 * the Record Manager lists them, and Enter attaches a running terminal here. Its pane's
 * console is backmux remote _console NAME ID: the machine's command, with
 * backmux remote serve --console ID there, which connects to the process's
 * broker. The broker serves one client, so attaching here takes the
 * process from the pane that showed it there, and that machine's
 * terminal can take it back the same way. */
#include "mux_links.h"
#include "backmux/app.h"


static int links_dir(const struct mux *m, char *out, size_t n) {
    return backmux_checked_snprintf(out, n, "%s/links", m->store->base);
}

static const char *home_of(void) {
    return backmux_console_home();
}

/* Each process of each linked machine (link_lists.c), as a row of the
 * Record Manager. */
struct as_rows {
    bool (*fn)(const struct mux_link_row *, void *);
    void *ctx;
};

static bool as_row(const struct link_row *l, void *v) {
    struct as_rows *a = v;
    struct mux_link_row row = {0};
    memcpy(row.id, l->id, sizeof(row.id));
    memcpy(row.name, l->name, sizeof(row.name));
    memcpy(row.machine, l->machine, sizeof(row.machine));
    memcpy(row.agent, l->agent, sizeof(row.agent));
    memcpy(row.command, l->command, sizeof(row.command));
    row.acp = l->kind == LINK_ACP;
    row.kind = row.acp || l->kind == LINK_TERMINAL ? PK_TTY : l->kind == LINK_RUNNING ? PK_SCROLL : PK_ENDED;
    row.recording_bytes = l->recording_bytes;
    row.saved = l->saved;
    return a->fn(&row, a->ctx);
}

static void each_row(const struct mux *m, bool (*fn)(const struct mux_link_row *, void *), void *ctx) {
    struct as_rows a = {fn, ctx};
    link_lists_each(m->store, home_of(), as_row, &a);
}

struct gathered {
    struct mux_link_row *rows;
    size_t count, cap;
};

static bool gather(const struct mux_link_row *row, void *ctx) {
    struct gathered *g = ctx;
    if (g->count == g->cap) {
        size_t cap = g->cap ? g->cap * 2 : 16;
        struct mux_link_row *grown = realloc(g->rows, cap * sizeof(*grown));
        if (!grown) return true;
        g->rows = grown, g->cap = cap;
    }
    g->rows[g->count++] = *row;
    return false;
}

size_t mux_links_rows(const struct mux *m, struct mux_link_row **out) {
    struct gathered g = {0};
    each_row(m, gather, &g);
    *out = g.rows;
    return g.count;
}

struct wanted {
    const char *id;
    struct mux_link_row found;
    bool got;
};

static bool match(const struct mux_link_row *row, void *ctx) {
    struct wanted *w = ctx;
    if (strcmp(row->id, w->id) != 0 || row->kind != PK_TTY) return false;
    w->found = *row, w->got = true;
    return true;
}

bool mux_links_find(const struct mux *m, const char *id, char *machine, size_t mn, char *name, size_t nn) {
    struct wanted w = {.id = id};
    each_row(m, match, &w);
    if (!w.got) return false;
    snprintf(machine, mn, "%s", w.found.machine);
    snprintf(name, nn, "%s", w.found.name[0] ? w.found.name : id);
    return true;
}

int mux_links_spawn(char *const args[], int in, int out, int err) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return -1;
    pid_t pid = fork();
    if (pid == 0) {
        (void)setsid(); /* the terminal's signals do not reach it */
        if (fork() != 0) _exit(0);
        int null = open("/dev/null", O_RDWR);
        if (null < 0) _exit(126);
        dup2(in >= 0 ? in : null, STDIN_FILENO), dup2(out >= 0 ? out : null, STDOUT_FILENO);
        dup2(err >= 0 ? err : null, STDERR_FILENO);
        int argc = 0;
        while (args[argc]) argc++;
        char **argv = calloc((size_t)argc + 2, sizeof(char *));
        if (!argv) _exit(126);
        argv[0] = "backmux";
        for (int i = 0; i < argc; i++) argv[i + 1] = args[i];
        execv(self, argv);
        _exit(127);
    }
    if (pid < 0) return -1;
    while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) continue;
    return 0;
}

/* A generation for one attach: 16 random hex digits. The other machine
 * admits a resume of the stream only for the generation that holds the
 * process (runtime/linked_held.c). */
static int new_generation(char out[17]) {
    unsigned char raw[8];
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    bool ok = fd >= 0 && read(fd, raw, sizeof(raw)) == (ssize_t)sizeof(raw);
    if (fd >= 0) close(fd);
    if (!ok) return -1;
    for (int i = 0; i < 8; i++) snprintf(out + 2 * i, 3, "%02x", raw[i]);
    return 0;
}

static bool apply_link_row(struct pane *p, const struct mux_link_row *row) {
    char cmd[MUX_LINK_COMMAND_MAX];
    size_t first = strcspn(row->command, " ");
    if (first >= sizeof(cmd)) first = sizeof(cmd) - 1;
    memcpy(cmd, row->command, first);
    cmd[first] = '\0';
    const char *base = strrchr(cmd, '/');
    const char *prog_src = base ? base + 1 : cmd;
    char prog[sizeof(p->program)];
    snprintf(prog, sizeof(prog), "%.*s", (int)sizeof(prog) - 1, prog_src);
    char agent[AGENT_NAME_MAX] = "";
    if (row->agent[0]) snprintf(agent, sizeof(agent), "%s", row->agent);
    else if (prog[0]) (void)backmux_agent_name(prog, agent, sizeof(agent));
    bool changed = p->interface != row->acp || strcmp(p->program, prog) != 0 || strcmp(p->agent, agent) != 0;
    p->interface = row->acp;
    snprintf(p->program, sizeof(p->program), "%s", prog);
    snprintf(p->agent, sizeof(p->agent), "%s", agent);
    return changed;
}

struct pane *mux_links_open(struct mux *m, const char *machine, const char *id, const char *name) {
    struct backmux_remote r;
    char dir[BACKMUX_PATH_MAX], back[BACKMUX_PATH_MAX];
    const char *home = home_of();
    /* a machine that links this one opens the stream back (runtime/linked_streams.c) */
    bool reached = home && backmux_remote_find(home, machine, &r) == 0;
    if (!reached && links_dir(m, dir, sizeof(dir)) == 0 &&
        backmux_checked_snprintf(back, sizeof(back), "%s/%s.sock", dir, machine) == 0)
        reached = backmux_path_exists(back);
    if (!reached) {
        mux_notice(m, "cannot attach %s: %s is not linked now", name, machine);
        return NULL;
    }
    /* two pipes, not a socket pair: this works where sockets are denied */
    int from[2] = {-1, -1}, to[2] = {-1, -1};
    if (backmux_cloexec_pipe(from) != 0 || backmux_cloexec_pipe(to) != 0) {
        mux_notice(m, "cannot attach %s: %s", name, strerror(errno));
        for (int i = 0; i < 2; i++) {
            if (from[i] >= 0) close(from[i]);
            if (to[i] >= 0) close(to[i]);
        }
        return NULL;
    }
    char gen[17];
    if (new_generation(gen) != 0) {
        close(from[0]), close(to[1]), close(to[0]), close(from[1]);
        mux_notice(m, "cannot attach %s: cannot read /dev/urandom", name);
        return NULL;
    }
    char *args[] = {"remote", "_console", (char *)machine, (char *)id, gen, NULL};
    int spawned = mux_links_spawn(args, to[0], from[1], -1);
    close(to[0]), close(from[1]);
    if (spawned != 0) {
        close(from[0]), close(to[1]);
        mux_notice(m, "cannot attach %s: cannot run backmux", name);
        return NULL;
    }
    const char *why = NULL;
    bool busy;
    int rows, cols;
    mux_open_size(m, id, &rows, &cols);
    struct pane *p = mux_pane_over(id, name, "", from[0], to[1], rows, cols, 0, &why, &busy);
    if (!p) {
        mux_notice(m, "cannot attach %s on %s: %s", name, machine, why ? why : "no console");
        return NULL;
    }
    snprintf(p->machine, sizeof(p->machine), "%s", machine);
    struct wanted w = {.id = id}; /* the name bar shows its program and agent, from the row its machine listed */
    each_row(m, match, &w);
    if (w.got) (void)apply_link_row(p, &w.found);
    return p;
}

bool mux_links_attach_at(struct mux *m, const char *machine, const char *id, const char *name, bool pull,
                         struct pane *replace, int target_slot) {
    for (int s = 0; s < MUX_SLOTS; s++)
        if (m->base[s] && !strcmp(m->base[s]->id, id)) {
            if (target_slot >= 0 && !replace) return mux_pull_place(m, m->base[s], target_slot) == 0;
            return (replace ? mux_replace_pane(m, replace, m->base[s]) : mux_take_place(m, NULL, m->base[s])) == 0;
        }
    if (!replace && mux_pane_total(m) >= MUX_MAX_PANES) {
        mux_notice(m, MUX_PANES_FULL);
        return false;
    }
    if (!replace && target_slot < 0 && pull && mux_pull_slot(m) < 0) return false;
    if (mux_link_waiting(m, id)) { /* its stream is connecting already */
        mux_notice(m, "%s is connecting already.", name);
        return true;
    }
    struct pane *np = mux_links_open(m, machine, id, name);
    if (!np) return false;
    if (!mux_link_wait_at(m, np, pull, replace, target_slot)) {
        mux_pane_free(np);
        mux_notice(m, "cannot attach %s: too many attaches are connecting", name);
        return false;
    }
    return true;
}

bool mux_links_attach(struct mux *m, const char *machine, const char *id, const char *name, bool pull, struct pane *replace) {
    return mux_links_attach_at(m, machine, id, name, pull, replace, -1);
}

bool mux_links_run_apart(const struct mux *m, char *const args[], const char *machine) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    if (links_dir(m, dir, sizeof(dir)) != 0 || backmux_mkdir_p_mode(dir, 0700) != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%s/%s.said", dir, machine) != 0)
        return false;
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return false;
    bool started = mux_links_spawn(args, -1, fd, fd) == 0;
    close(fd);
    return started;
}

void mux_links_said(const struct mux *m, const char *machine, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], *text = NULL;
    out[0] = '\0';
    if (links_dir(m, dir, sizeof(dir)) != 0 || backmux_checked_snprintf(path, sizeof(path), "%s/%s.said", dir, machine) != 0 ||
        backmux_read_owned_file_no_symlink(path, &text) != 0)
        return;
    size_t len = strlen(text);
    while (len && (text[len - 1] == '\n' || text[len - 1] == ' ')) text[--len] = '\0';
    const char *last = strrchr(text, '\n');
    last = last ? last + 1 : text;
    if (!strncmp(last, "backmux: ", 9)) last += 9;
    snprintf(out, n, "%s", last);
    free(text);
}

struct comp_style mux_links_style(const char *machine) {
    static struct backmux_remote known[BACKMUX_REMOTE_MAX];
    static struct {
        char name[ALIAS_MAX_LEN + 1];
        int color;
    } others[16]; /* machines that link this one: the color set for them, or -1 */
    static int count, nothers;
    static int64_t read_at;
    int64_t now = mux_mono_ms();
    const char *home = home_of();
    if (!read_at || now - read_at > 2000) { /* read again at most every 2 s: it is asked at each draw */
        count = home ? backmux_remotes_read(home, known, BACKMUX_REMOTE_MAX) : 0;
        if (count < 0) count = 0;
        nothers = 0;
        read_at = now;
    }
    for (int i = 0; i < count; i++) {
        if (!strcmp(known[i].name, machine)) {
            return (struct comp_style){BACKMUX_ATTR_BOLD, bm_link_color_fg((uint8_t)known[i].color), -1};
        }
    }
    int k = 0;
    while (k < nothers && strcmp(others[k].name, machine) != 0) k++;
    if (k == nothers && nothers < (int)(sizeof(others) / sizeof(others[0]))) {
        snprintf(others[k].name, sizeof(others[k].name), "%s", machine);
        others[k].color = home ? backmux_remote_color_get(home, machine) : -1;
        nothers++;
    }
    uint8_t color = k < nothers && others[k].color >= 0 ? (uint8_t)others[k].color : 0;
    return (struct comp_style){BACKMUX_ATTR_BOLD, bm_link_color_fg(color), -1};
}

void mux_links_follow(struct mux *m) {
    static int64_t next; /* one terminal in a process */
    if (!m->chat_dirty && m->now < next) return;
    next = m->now + 1000;
    char now[ALIAS_MAX_LEN + 1];
    bool any_linked = false;
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (!p || !p->machine[0]) continue;
        any_linked = true;
        if (backmux_link_renamed(m->store, p->machine, now, sizeof(now))) {
            snprintf(p->machine, sizeof(p->machine), "%s", now);
            m->dirty = true;
        }
    }
    if (!any_linked) return;
    struct mux_link_row *rows = NULL;
    size_t nrows = mux_links_rows(m, &rows);
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (!p || !p->machine[0]) continue;
        for (size_t r = 0; r < nrows; r++) {
            if (rows[r].kind != PK_TTY || strcmp(rows[r].id, p->id) != 0) continue;
            if (apply_link_row(p, &rows[r])) m->dirty = true;
            break;
        }
    }
    free(rows);
}

void mux_links_label(const char *name, const char *machine, char *out, size_t n) {
    if (machine && machine[0]) snprintf(out, n, "%s@%s", name, machine);
    else snprintf(out, n, "%s", name);
}

void mux_links_start(const struct mux *m) {
    (void)m;
    struct backmux_remote machines[BACKMUX_REMOTE_MAX];
    const char *home = home_of();
    int n = home ? backmux_remotes_read(home, machines, BACKMUX_REMOTE_MAX) : 0;
    for (int i = 0; i < n; i++) {
        if (!machines[i].linked) continue;
        char *args[] = {"remote", "_link", machines[i].name, NULL};
        (void)mux_links_spawn(args, -1, -1, -1);
    }
}

bool mux_links_held(const struct mux *m, const char *id, char *machine, size_t mn, char *addr, size_t an, bool *waiting) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], *text = NULL;
    if (links_dir(m, dir, sizeof(dir)) != 0 || backmux_checked_snprintf(path, sizeof(path), "%s/%s.held", dir, id) != 0 ||
        backmux_read_owned_file_no_symlink(path, &text) != 0)
        return false;
    char who[ALIAS_MAX_LEN + 1] = "", from[64] = "", gen[24] = "", state[16] = "";
    int pid = 0;
    bool ok = sscanf(text, "%64s %63s %d %23s %15s", who, from, &pid, gen, state) >= 3 && pid > 1 &&
              !(kill(pid, 0) != 0 && errno == ESRCH);
    free(text);
    if (!ok) return false;
    snprintf(machine, mn, "%s", who);
    snprintf(addr, an, "%s", from);
    if (waiting) *waiting = !strcmp(state, "waiting");
    return true;
}

void mux_links_note_place(const struct mux *m, const char *id, int slot, const char *name) {
    char machine[ALIAS_MAX_LEN + 1], addr[64], dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], line[ALIAS_MAX_LEN + 24];
    if (slot < 0 || !mux_links_held(m, id, machine, sizeof(machine), addr, sizeof(addr), NULL) || links_dir(m, dir, sizeof(dir)) != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%s/%s.place", dir, id) != 0)
        return;
    int n = snprintf(line, sizeof(line), "%d %s\n", slot, name);
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return;
    (void)backmux_write_all(fd, line, (size_t)n);
    close(fd);
}

bool mux_links_take_place(const struct mux *m, const char *id, int *slot, char *name, size_t nn) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], *text = NULL, word[ALIAS_MAX_LEN + 1] = "";
    if (links_dir(m, dir, sizeof(dir)) != 0 || backmux_checked_snprintf(path, sizeof(path), "%s/%s.place", dir, id) != 0 ||
        backmux_read_owned_file_no_symlink(path, &text) != 0)
        return false;
    bool ok = sscanf(text, "%d %64s", slot, word) == 2 && backmux_valid_alias(word);
    free(text);
    (void)unlink(path);
    if (ok) snprintf(name, nn, "%s", word);
    return ok;
}

#define STATE_CACHE 16

bool mux_links_reconnecting(const struct mux *m, const char *id) {
    static struct {
        char id[ID_STR_LEN];
        int64_t at;
        bool on;
    } cache[STATE_CACHE];
    static int next;
    int k = -1;
    for (int i = 0; i < STATE_CACHE && k < 0; i++)
        if (!strcmp(cache[i].id, id)) k = i;
    if (k >= 0 && m->now - cache[k].at < 1000) return cache[k].on;
    if (k < 0) k = next, next = (next + 1) % STATE_CACHE;
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    snprintf(cache[k].id, sizeof(cache[k].id), "%s", id);
    cache[k].at = m->now;
    cache[k].on = links_dir(m, dir, sizeof(dir)) == 0 &&
                  backmux_checked_snprintf(path, sizeof(path), "%s/%s.state", dir, id) == 0 && backmux_path_exists(path);
    return cache[k].on;
}
