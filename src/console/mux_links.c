/* console/mux_links.c - the processes of linked machines in the workspace
 * (docs/linked-workspaces.md, section 8). The link (runtime/linked_machines.c)
 * keeps each linked machine's process records in <store>/links/NAME.list;
 * the Record Manager lists them, and Enter attaches a running terminal here. Its pane's
 * console is backmux remote _console NAME ID: the machine's command, with
 * backmux remote serve --console ID there, which connects to the process's
 * broker. The broker serves one client, so attaching here takes the
 * process from the pane that showed it there, and that machine's
 * workspace can take it back the same way. */
#include "mux_links.h"

#include <dirent.h>

static int links_dir(const struct mux *m, char *out, size_t n) {
    return backmux_checked_snprintf(out, n, "%s/links", m->store->base);
}

static const char *home_of(void) {
    return backmux_console_home() ? backmux_console_home() : getenv("HOME");
}

/* Each "p ID KIND SAVED NAME COMMAND" line of one machine's list, after its
 * "pid PID" line. fn returns true to stop. */
static bool each_listed(const char *path, const char *machine, bool (*fn)(const struct mux_link_row *, void *), void *ctx) {
    char *text = NULL;
    if (backmux_read_owned_file_no_symlink(path, &text) != 0) return false;
    int keeper = 0; /* the link that keeps the list: gone, and the list is old */
    if (sscanf(text, "pid %d", &keeper) != 1 || keeper <= 1 || (kill(keeper, 0) != 0 && errno == ESRCH)) {
        free(text);
        return false;
    }
    bool stop = false;
    for (char *line = strtok(text, "\n"); line && !stop; line = strtok(NULL, "\n")) {
        if (strncmp(line, "p ", 2) != 0) continue; /* "pid", "machine" */
        struct mux_link_row row = {0};
        char kind[8];
        int used = 0, saved = 0;
        if (sscanf(line, "p %12s %7s %d %64s %n", row.id, kind, &saved, row.name, &used) < 4 || !backmux_valid_id(row.id))
            continue;
        row.kind = !strcmp(kind, "tty") ? PK_TTY : !strcmp(kind, "run") ? PK_SCROLL : PK_ENDED;
        row.saved = saved == 1;
        if (!strcmp(row.name, "-")) row.name[0] = '\0';
        snprintf(row.machine, sizeof(row.machine), "%s", machine);
        snprintf(row.command, sizeof(row.command), "%s", used > 0 ? line + used : "");
        stop = fn(&row, ctx);
    }
    free(text);
    return stop;
}

/* A list's store ID ("machine ID", its second line); "" when it has none. */
static void list_machine_id(const char *path, char *out, size_t n) {
    char *text = NULL, *at;
    out[0] = '\0';
    if (backmux_read_owned_file_no_symlink(path, &text) != 0) return;
    if ((at = strstr(text, "\nmachine "))) snprintf(out, n, "%.*s", (int)strcspn(at + 9, "\n"), at + 9);
    free(text);
}

#define MAX_LISTS 64

/* Every machine's list, once each. A list with this store's own ID is
 * skipped, and of two lists with one ID (two machines that link each
 * other), the one under a remote machine's name here is read. */
static void each_row(const struct mux *m, bool (*fn)(const struct mux_link_row *, void *), void *ctx) {
    char dir[BACKMUX_PATH_MAX], self[32] = "", path[BACKMUX_PATH_MAX], *text = NULL;
    if (links_dir(m, dir, sizeof(dir)) != 0) return;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/self", dir) == 0 && backmux_read_owned_file_no_symlink(path, &text) == 0) {
        snprintf(self, sizeof(self), "%.*s", (int)strcspn(text, "\n"), text);
        free(text);
    }
    struct {
        char machine[ALIAS_MAX_LEN + 1], id[32];
        bool remote;
    } lists[MAX_LISTS];
    int count = 0;
    struct backmux_remote r;
    const char *home = home_of();
    DIR *d = opendir(dir);
    struct dirent *e;
    while (d && count < MAX_LISTS && (e = readdir(d))) {
        size_t n = strlen(e->d_name);
        if (n <= 5 || strcmp(e->d_name + n - 5, ".list") != 0) continue;
        snprintf(lists[count].machine, sizeof(lists[count].machine), "%.*s", (int)(n - 5), e->d_name);
        if (!backmux_valid_alias(lists[count].machine) ||
            backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0)
            continue;
        list_machine_id(path, lists[count].id, sizeof(lists[count].id));
        lists[count].remote = home && backmux_remote_find(home, lists[count].machine, &r) == 0;
        if (!self[0] || strcmp(lists[count].id, self) != 0) count++;
    }
    if (d) closedir(d);
    bool stop = false;
    for (int i = 0; i < count && !stop; i++) {
        bool twice = false;
        for (int j = 0; j < count && !twice; j++)
            twice = j != i && lists[i].id[0] && !strcmp(lists[i].id, lists[j].id) &&
                    (lists[j].remote > lists[i].remote || (lists[j].remote == lists[i].remote && j < i));
        if (twice || backmux_checked_snprintf(path, sizeof(path), "%s/%s.list", dir, lists[i].machine) != 0) continue;
        stop = each_listed(path, lists[i].machine, fn, ctx);
    }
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

/* backmux ARGS in a session of its own, not a child of this workspace: its
 * standard input and output are in and out (-1: /dev/null). */
static int spawn_apart(char *const args[], int in, int out) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return -1;
    pid_t pid = fork();
    if (pid == 0) {
        (void)setsid(); /* the terminal's signals do not reach it */
        if (fork() != 0) _exit(0);
        int null = open("/dev/null", O_RDWR);
        if (null < 0) _exit(126);
        dup2(in >= 0 ? in : null, STDIN_FILENO), dup2(out >= 0 ? out : null, STDOUT_FILENO), dup2(null, STDERR_FILENO);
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
    int spawned = spawn_apart(args, to[0], from[1]);
    close(to[0]), close(from[1]);
    if (spawned != 0) {
        close(from[0]), close(to[1]);
        mux_notice(m, "cannot attach %s: cannot run backmux", name);
        return NULL;
    }
    const char *why = NULL;
    bool busy;
    struct pane *p = mux_pane_over(id, name, "", from[0], to[1], m->arows, m->tcols, &why, &busy);
    if (!p) {
        mux_notice(m, "cannot attach %s on %s: %s", name, machine, why ? why : "no console");
        return NULL;
    }
    snprintf(p->machine, sizeof(p->machine), "%s", machine);
    struct wanted w = {.id = id}; /* the name bar shows its program, from the command its machine listed */
    each_row(m, match, &w);
    size_t first = strcspn(w.found.command, " ");
    w.found.command[first] = '\0';
    const char *base = strrchr(w.found.command, '/');
    snprintf(p->program, sizeof(p->program), "%.*s", (int)sizeof(p->program) - 1, base ? base + 1 : w.found.command);
    return p;
}

bool mux_links_attach(struct mux *m, const char *machine, const char *id, const char *name) {
    for (int s = 0; s < MUX_SLOTS; s++) /* a pane here already: it comes to the active pane's place */
        if (m->base[s] && !strcmp(m->base[s]->id, id)) return mux_take_place(m, NULL, m->base[s]) == 0;
    if (mux_pane_total(m) >= MUX_MAX_PANES && mux_take_adds(m)) {
        mux_notice(m, MUX_PANES_FULL);
        return false;
    }
    struct pane *np = mux_links_open(m, machine, id, name);
    if (!np) return false;
    if (mux_take_place(m, np, NULL) != 0) {
        mux_pane_free(np);
        return false;
    }
    return true;
}

/* Backgrounds that white text reads on, apart from the bar's and the name
 * bar's own colors. */
static const int palette[] = {25, 130, 91, 30, 124, 64, 133, 94};

struct comp_style mux_links_style(const char *machine) {
    static struct backmux_remote known[BACKMUX_REMOTE_MAX];
    static int count;
    static int64_t read_at;
    int64_t now = mux_mono_ms();
    if (!read_at || now - read_at > 2000) { /* read again at most every 2 s: it is asked at each draw */
        const char *home = home_of();
        count = home ? backmux_remotes_read(home, known, BACKMUX_REMOTE_MAX) : 0;
        if (count < 0) count = 0;
        read_at = now;
    }
    int color = 0;
    for (int i = 0; i < count; i++)
        if (!strcmp(known[i].name, machine)) color = known[i].color;
    return (struct comp_style){BACKMUX_ATTR_BOLD, 231, palette[color % (int)(sizeof(palette) / sizeof(palette[0]))]};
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
        (void)spawn_apart(args, -1, -1);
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
