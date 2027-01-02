/* console/mux_pane.c - one pane's wire to its broker (open, send, resize,
 * close), what its process is and how busy, and running backmux itself for
 * verbs the compositor borrows (rename, save, starting a process). */
#include "mux.h"
#include "mux_scroll_internal.h"
#include "mux_self.h"
#include "backmux/app.h"

bool mux_pane_locked(const struct pane *p) {
    for (int i = 0; p && p->id[0] && i < MUX_MAX_PANES; i++)
        if (!strcmp(g_locked[i], p->id)) return true;
    return false;
}

void mux_set_locked(const struct pane *p, bool on) {
    if (!p || !p->id[0]) return;
    for (int i = 0; i < MUX_MAX_PANES; i++)
        if (!strcmp(g_locked[i], p->id)) g_locked[i][0] = '\0';
    for (int i = 0; on && i < MUX_MAX_PANES; i++)
        if (!g_locked[i][0]) {
            snprintf(g_locked[i], sizeof(g_locked[i]), "%s", p->id);
            return;
        }
}

int64_t mux_mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

void mux_notice(struct mux *m, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(m->notice, sizeof(m->notice), fmt, ap);
    va_end(ap);
    m->notice_until = m->now + 5000;
    m->dirty = true;
}

#define MUX_PANE_OUTPUT_MAX (2u * BACKMUX_CONSOLE_MAX_REQUEST)

bool mux_pane_writing(const struct pane *p) {
    return p->out_start < p->out_end;
}

void mux_pane_flush(struct pane *p) {
    while (mux_pane_writing(p)) {
        ssize_t n = write(p->wfd, p->out + p->out_start, p->out_end - p->out_start);
        if (n > 0) p->out_start += (size_t)n;
        else if (n < 0 && errno == EINTR) continue;
        else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return;
        else {
            p->ended = true;
            return;
        }
    }
    p->out_start = p->out_end = 0;
}

static int reserve_output(struct pane *p, size_t size) {
    if (p->ended || p->wfd < 0) return -1;
    size_t pending = p->out_end - p->out_start;
    if (size > MUX_PANE_OUTPUT_MAX - pending) return -1;
    if (size > p->out_cap - p->out_end) {
        if (pending) memmove(p->out, p->out + p->out_start, pending);
        p->out_start = 0;
        p->out_end = pending;
        if (size > p->out_cap - pending) {
            size_t cap = p->out_cap ? p->out_cap : 8192;
            while (cap < pending + size) cap *= 2;
            unsigned char *out = realloc(p->out, cap);
            if (!out) return -1;
            p->out = out;
            p->out_cap = cap;
        }
    }
    return 0;
}

static void queue_frame(struct pane *p, unsigned char type, const void *payload, uint16_t len) {
    unsigned char *at = p->out + p->out_end;
    at[0] = type;
    console_store_be16(at + 1, len);
    if (len) memcpy(at + CONSOLE_FRAME_HEADER_LEN, payload, len);
    p->out_end += CONSOLE_FRAME_HEADER_LEN + len;
}

int mux_pane_frame(struct pane *p, unsigned char type, const void *payload, uint16_t len) {
    if (reserve_output(p, CONSOLE_FRAME_HEADER_LEN + len) != 0) return -1;
    queue_frame(p, type, payload, len);
    mux_pane_flush(p);
    return p->ended ? -1 : 0;
}

int mux_pane_send(struct pane *p, const void *bytes, size_t n) {
    const size_t chunk = 4096;
    if (n > MUX_PANE_OUTPUT_MAX || reserve_output(p, n + CONSOLE_FRAME_HEADER_LEN * ((n + chunk - 1) / chunk)) != 0)
        return -1;
    const unsigned char *b = bytes;
    while (n > 0) {
        uint16_t k = (uint16_t)(n > chunk ? chunk : n);
        queue_frame(p, CONSOLE_FRAME_DATA, b, k);
        b += k;
        n -= k;
    }
    mux_pane_flush(p);
    return p->ended ? -1 : 0;
}

void mux_pane_fit(struct pane *p, int rows, int cols) {
    mux_pane_fit_in(NULL, p, rows, cols);
}

void mux_pane_free(struct pane *p) {
    if (!p) return;
    if (p->wfd >= 0 && p->wfd != p->rfd) close(p->wfd);
    if (p->rfd >= 0) close(p->rfd);
    mux_scroll_cache_free(p->scroll_cache);
    p->scroll_cache = NULL;
    bm_live_rows_free(p->live_rows);
    bm_live_rows_free(p->staged_live_rows);
    mux_pane_display_free(p);
    backmux_screen_free(p->scr);
    free(p->out);
    free(p);
}

void mux_pane_forget(struct mux *m, struct pane *p) {
    if (mux_play_on(m, p)) mux_play_leave(m);
    if (mux_scroll_on(m, p)) mux_scroll_leave(m);
    if (m->active == p) m->active = NULL;
    if (m->mover == p || m->displaced == p) m->mover = m->displaced = NULL;
    if (m->app == p) m->app = NULL;
    if (m->glide == p) m->glide = NULL;
    for (int i = 0; i < 3; i++)
        if (m->mouse_grab[i] == p) m->mouse_grab[i] = NULL;
    if (m->prompt_pane == p) {
        m->prompt = PROMPT_NONE;
        m->prompt_pane = NULL;
    }
    if (p && p->id[0] && !strcmp(bm_pane_menu_target_id(m->zoom_peek), p->id)) mux_pane_menu_close(m);
    if (m->chat) chat_set_screen(m->chat, NULL, NULL);
}

/* Attach to a process's console as a pane, retrying connection-refused
 * errors briefly. */
/* The pane over a console connection (fd to read, w to write): the attach
 * handshake, then nonblocking. NULL with why; *busy when the broker said
 * another client holds it. The connection is closed on failure. */
struct pane *mux_pane_over(const char *id, const char *name, const char *sock, int fd, int w, int rows, int cols,
                           int refusal_ms, const char **why, bool *busy) {
    *why = NULL;
    *busy = false;
    struct pane *p = calloc(1, sizeof(*p));
    if (!p || !(p->scr = backmux_screen_new(rows > 0 ? rows : 1, cols > 0 ? cols : 1))) {
        free(p);
        if (w != fd) close(w);
        close(fd);
        *why = "out of memory";
        return NULL;
    }
    p->rfd = fd;
    p->wfd = w;
    p->prompt_empty = true;
    p->display_mode = BM_DMODE_VIEWPORT;
    p->cursor_follow_pan = true;
    snprintf(p->id, sizeof(p->id), "%s", id);
    snprintf(p->name, sizeof(p->name), "%s", name);
    snprintf(p->sock, sizeof(p->sock), "%s", sock);
    struct console_hello hello = {.pane = true, .rows = (uint16_t)rows, .cols = (uint16_t)cols};
    if (backmux_console_hello(w, hello) != 0) {
        mux_pane_free(p);
        *why = "console handshake failed";
        return NULL;
    }
    /* A refusal comes as one line of text before the broker hangs up. */
    struct pollfd pf = {.fd = fd, .events = POLLIN};
    if (refusal_ms > 0 && poll(&pf, 1, refusal_ms) > 0) {
        ssize_t n = read(fd, p->held, sizeof(p->held));
        if (n > 0) p->held_len = (size_t)n;
        static const char lead[] = "backmux: console already attached";
        if (n > 0 && (size_t)n >= sizeof(lead) - 1 && !memcmp(p->held, lead, sizeof(lead) - 1)) {
            mux_pane_free(p);
            *why = "console already attached";
            *busy = true;
            return NULL;
        }
        if (n == 0) {
            mux_pane_free(p);
            *why = "console connection closed";
            return NULL;
        }
        if (n > 0) (void)mux_pane_ingest(NULL, p, p->held, (size_t)n);
        p->held_len = 0;
        p->heard = n > 0;
    }
    int flags = fcntl(fd, F_GETFL);
    int write_flags = w == fd ? flags : fcntl(w, F_GETFL);
    if (flags < 0 || write_flags < 0 || fcntl(fd, F_SETFL, flags | O_NONBLOCK) != 0 ||
        (w != fd && fcntl(w, F_SETFL, write_flags | O_NONBLOCK) != 0)) {
        *why = strerror(errno);
        mux_pane_free(p);
        return NULL;
    }
    return p;
}

struct pane *mux_pane_open(const char *id, const char *name, const char *sock, int rows, int cols, const char **why) {
    *why = NULL;
    struct backmux_event_watch watch;
    backmux_event_watch_init(&watch);
    bool watched = backmux_event_watch_add_endpoint(&watch, sock);
    int64_t deadline = mux_mono_ms() + 400;
    for (;;) {
        int w = -1;
        int fd = backmux_open_channel(sock, 'A', &w);
        if (fd < 0) {
            if (errno != EBUSY) {
                *why = errno == ENOENT || errno == ECONNREFUSED ? "console unavailable" : strerror(errno);
                backmux_event_watch_close(&watch);
                return NULL;
            }
        } else {
            bool busy = false;
            struct pane *p = mux_pane_over(id, name, sock, fd, w, rows, cols, 40, why, &busy);
            if (p || !busy) {
                backmux_event_watch_close(&watch);
                return p;
            }
        }
        int64_t left = deadline - mux_mono_ms();
        if (!watched || left <= 0) break;
        unsigned ev;
        do {
            left = deadline - mux_mono_ms();
            ev = left <= 0 ? BACKMUX_EVENT_TIMEOUT : backmux_event_watch_wait(&watch, (int)left);
        } while (ev == BACKMUX_EVENT_SIGNAL);
        if (!(ev & BACKMUX_EVENT_PATH)) break;
    }
    backmux_event_watch_close(&watch);
    if (!*why) *why = "console busy";
    return NULL;
}

/* A shell can replace itself with exec while keeping its foreground PID. */
static bool foreground_program(pid_t pid, char *out, size_t n) {
    pid_t fg = 0;
    char **argv = NULL;
    int argc = 0;
    if (backmux_proc_foreground_group(pid, &fg) != 0 || fg <= 0) return false;
    if (backmux_proc_argv(fg, &argv, &argc) != 0) return false;
    bool named = argc > 0 && argv[0] && argv[0][0];
    if (named) {
        const char *b = strrchr(argv[0], '/');
        b = b ? b + 1 : argv[0];
        snprintf(out, n, "%s", b[0] == '-' ? b + 1 : b); /* a login shell's argv[0] is -bash */
    }
    backmux_free_argv_alloc(argv, argc);
    return named;
}

static void resolve_interface_resume_arg(const struct mux *m, int argc, char *const *argv, char *out, size_t n) {
    out[0] = '\0';
    for (int i = 2; i < argc && argv && argv[i]; i++) {
        const char *tok = NULL;
        if ((!strcmp(argv[i], "-r") || !strcmp(argv[i], "--resume")) && i + 1 < argc && argv[i + 1] &&
            argv[i + 1][0] && argv[i + 1][0] != '-') {
            tok = argv[++i];
        } else if (!strncmp(argv[i], "--resume=", 9) && argv[i][9]) {
            tok = argv[i] + 9;
        }
        if (!tok) continue;
        if (backmux_valid_id(tok)) {
            snprintf(out, n, "%.*s", ID_STR_LEN - 1, tok);
        } else {
            char resolved[ID_STR_LEN] = "";
            if (backmux_resolve_record_id(m->store->record_dir, tok, resolved, sizeof(resolved)) == 0)
                snprintf(out, n, "%.*s", ID_STR_LEN - 1, resolved);
        }
        break;
    }
}

struct pane *mux_pane_for_record(const struct mux *m, const char *id) {
    if (!m || !id || !id[0]) return NULL;
    for (int s = 0; s < MUX_SLOTS; s++)
        if (m->base[s] && !strcmp(m->base[s]->id, id)) return m->base[s];
    for (int s = 0; s < MUX_SLOTS; s++)
        if (m->base[s] && m->base[s]->broker[0] && !strcmp(m->base[s]->broker, id)) return m->base[s];
    return NULL;
}

/* The Window Panel shows the attached harness for an interface. Other
 * terminals show the foreground program or the launch name. */
void mux_pane_identify(struct mux *m, struct pane *p) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (!p->id[0] || backmux_load_record_by_id(m->store->record_dir, p->id, &r, path, sizeof(path)) != 0) return;
    p->pid = r.pid;
    p->interface = false;
    p->broker[0] = '\0';
    char prev_agent[sizeof(p->agent)];
    memcpy(prev_agent, p->agent, sizeof(prev_agent));
    p->agent[0] = '\0';
    (void)backmux_agent_of_record(&r, p->agent, sizeof(p->agent));
    p->record_is_agent = p->agent[0] != '\0';
    if (r.recipe.argc > 0 && r.recipe.argv && r.recipe.argv[0]) {
        const char *b = strrchr(r.recipe.argv[0], '/');
        snprintf(p->program, sizeof(p->program), "%s", b ? b + 1 : r.recipe.argv[0]);
        p->interface = !r.has_exit_code && r.recipe.argc > 1 &&
            (!strcmp(p->program, "backmux") || !strcmp(p->program, "backmux-test") ||
             !strcmp(r.recipe.argv[0], "/proc/self/exe")) &&
            !strcmp(r.recipe.argv[1], "interface");
    }
    if (p->interface) {
        char bpath[BACKMUX_PATH_MAX], raw[ID_STR_LEN + 16];
        if (backmux_checked_snprintf(bpath, sizeof(bpath), "%s/%s.broker", m->store->console_dir, p->id) == 0) {
            size_t got = mux_read_small(bpath, raw, sizeof(raw));
            while (got > 0 && (raw[got - 1] == '\n' || raw[got - 1] == '\r' || raw[got - 1] == ' ')) raw[--got] = '\0';
            if (backmux_valid_id(raw)) snprintf(p->broker, sizeof(p->broker), "%.*s", ID_STR_LEN - 1, raw);
        }
        if (!p->broker[0]) resolve_interface_resume_arg(m, r.recipe.argc, r.recipe.argv, p->broker, sizeof(p->broker));
    }
    if (!p->interface && !p->agent[0] && r.pid > 0 && !r.has_exit_code)
        (void)backmux_agent_in_foreground(-1, r.pid, p->agent, sizeof(p->agent));
    if (!p->interface && !p->agent[0] && r.pid > 0 && !r.has_exit_code)
        (void)foreground_program(r.pid, p->program, sizeof(p->program));
    {
        char qpath[BACKMUX_PATH_MAX], qraw[16];
        int queued = 0;
        if (backmux_checked_snprintf(qpath, sizeof(qpath), "%s/%s.queued", m->store->console_dir, p->id) == 0 &&
            mux_read_small(qpath, qraw, sizeof(qraw)))
            queued = atoi(qraw);
        if (queued < 0) queued = 0;
        if (queued != p->queued_msgs) {
            p->queued_msgs = queued;
            m->dirty = true;
        }
    }
    char name[sizeof(p->name)] = "";
    if (r.has_name && r.name[0]) snprintf(name, sizeof(name), "%s", r.name);
    char previous[sizeof(p->view_name)];
    memcpy(previous, p->view_name, sizeof(previous));
    p->view_name[0] = 0;
    char harness[AGENT_NAME_MAX] = "";
    (void)harness;
    if (strcmp(prev_agent, p->agent) != 0) m->dirty = true;
    if (strcmp(p->broker_harness, harness)) {
        snprintf(p->broker_harness, sizeof(p->broker_harness), "%s", harness);
        m->dirty = true;
    }
    if (strcmp(previous, p->view_name)) m->advertise = m->dirty = true;
    if (*name && strcmp(p->name, name)) {
        snprintf(p->name, sizeof(p->name), "%s", name);
        if (m->chat && p == m->active) chat_set_screen(m->chat, p->scr, p->name);
        m->advertise = m->dirty = true;
    }
    mux_pane_sync_display_mode(m, p, &r);
    backmux_free_run_record(&r);
    if (!p->machine[0] && !p->interface && !p->ended && !p->scroll_cache && !mux_scroll_on(m, p))
        mux_scroll_cache_prewarm(m, p);
}

/* A pane's load: its terminal's foreground job when it has one (claude run
 * from a shell is what is busy, not the shell), else its program. */
void mux_pane_load(struct pane *p, int64_t now) {
    pid_t at = p->pid, fg = 0;
    if (at <= 0) return;
    if (backmux_proc_foreground_group(at, &fg) == 0 && fg > 0) at = fg;
    uint64_t ticks = 0, rss = 0;
    if (backmux_proc_read_cpu_rss(at, &ticks, &rss) != 0) {
        p->cpu_pct = -1;
        p->rss = 0;
        return;
    }
    long hz = sysconf(_SC_CLK_TCK);
    if (p->cpu_at && now > p->cpu_at && ticks >= p->cpu_prev && hz > 0)
        p->cpu_pct = (int)((ticks - p->cpu_prev) * 100000 / (uint64_t)hz / (uint64_t)(now - p->cpu_at));
    else p->cpu_pct = -1;
    p->cpu_prev = ticks;
    p->cpu_at = now;
    p->rss = rss;
}

/* ---- running backmux itself --------------------------------------------
 * Rename and save are backmux's own verbs, with their checks and records;
 * this layer never reaches into the store's writers, so it runs them. */
/* out (when given) gets the first line it printed: a launch's process id. */
int mux_run_self(char *const args[], char *err, size_t en, char *out, size_t on) {
    return mux_run_self_in(NULL, args, err, en, out, on);
}

pid_t mux_spawn_self(const char *cwd, int input, char *const args[], FILE *errors, FILE *output, bool detached) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return -1;
    pid_t pid = fork();
    if (pid == 0) {
        if (dup2(fileno(errors), STDERR_FILENO) < 0) _exit(126);
        if (detached && setsid() < 0) _exit(126);
        int devnull = open("/dev/null", O_RDWR | O_CLOEXEC);
        if (devnull < 0 || dup2(devnull, STDIN_FILENO) < 0 || dup2(devnull, STDOUT_FILENO) < 0) _exit(126);
        if (input >= 0 && dup2(input, STDIN_FILENO) < 0) _exit(126);
        if (output && dup2(fileno(output), STDOUT_FILENO) < 0) _exit(126);
        if (cwd && chdir(cwd) != 0) { /* gone since: start where we are */
        }
        int argc = 0;
        while (args[argc]) argc++;
        char **argv = calloc((size_t)argc + 2, sizeof(char *));
        if (!argv) _exit(126);
        argv[0] = "backmux";
        for (int i = 0; i < argc; i++) argv[i + 1] = args[i];
        execv(self, argv);
        /* Say what could not be run and why. Why: stderr is the file the
         * parent takes its notice from, and with nothing in it the person
         * saw only "backmux failed". */
        fprintf(stderr, "backmux: error: cannot run %s: %s\n", self, strerror(errno));
        _exit(127);
    }
    return pid;
}

/* tmpfile(), closed on exec. Why: otherwise a process that the run starts,
 * such as a new pane's shell, keeps the file open by number after the
 * run ends. A shell that wrote to that number put text into a later run's
 * output, and the terminal read "p" as a new pane's ID. */
FILE *mux_tmpfile(void) {
    FILE *f = tmpfile();
    if (f && fcntl(fileno(f), F_SETFD, FD_CLOEXEC) != 0) {
        fclose(f);
        return NULL;
    }
    return f;
}

void mux_read_self_line(FILE *stream, char *line, size_t size) {
    rewind(stream);
    size_t got = fread(line, 1, size - 1, stream);
    line[got] = '\0';
    line[strcspn(line, "\n")] = '\0';
}

static int run_self_status(const char *cwd, char *const args[], char *err, size_t en, char *out, size_t on) {
    if (err && en) err[0] = '\0';
    if (out && on) out[0] = '\0';
    /* Temporary streams allow the child to write without blocking on a pipe. */
    FILE *fe = mux_tmpfile(), *fo = out ? mux_tmpfile() : NULL;
    pid_t pid = fe && (!out || fo) ? mux_spawn_self(cwd, -1, args, fe, fo, false) : -1;
    if (pid < 0) {
        if (fe) fclose(fe);
        if (fo) fclose(fo);
        return -1;
    }
    int st;
    pid_t waited;
    do { waited = waitpid(pid, &st, 0); } while (waited < 0 && errno == EINTR);
    if (err && en) {
        mux_read_self_line(fe, err, en);
        const char *strip = "backmux: error: ";
        if (!strncmp(err, strip, strlen(strip))) memmove(err, err + strlen(strip), strlen(err + strlen(strip)) + 1);
    }
    fclose(fe);
    if (fo) {
        if (on) mux_read_self_line(fo, out, on);
        fclose(fo);
    }
    return waited == pid && WIFEXITED(st) ? WEXITSTATUS(st) : -1;
}

/* As mux_run_self, started in cwd (NULL: here). */
int mux_run_self_in(const char *cwd, char *const args[], char *err, size_t en, char *out, size_t on) {
    return run_self_status(cwd, args, err, en, out, on) == 0 ? 0 : -1;
}

/* Use the installed CLI across upgrades. A different build may not speak
 * the running compositor's private launch protocol. The CLI also accepts
 * byte paths and an explicit system store. Choose before publication. */
static int start_terminal(const struct bm_terminal *q, bool system, char *id, size_t cap, char *err, size_t en) {
    if (!system && backmux_self_exe_unchanged()) {
        int rc = bm_terminal_start(q, id, cap, err, en);
        if (rc != EILSEQ) return rc;
    }
    char prefix[36], *args[20];
    int n = 0;
    args[n++] = "-dt";
    if (system) args[n++] = "--system";
    if (q->auto_remove) args[n++] = "--rm";
    if (q->name) {
        args[n++] = "--name";
        args[n++] = (char *)q->name;
    }
    if (q->prefix) {
        snprintf(prefix, sizeof(prefix), "BACKMUX_PREFIX_KEY=%s", q->prefix);
        args[n++] = "-e";
        args[n++] = prefix;
    }
    args[n++] = "--";
    for (int i = 0; q->argv[i]; i++) {
        if ((size_t)n + 1 >= sizeof(args) / sizeof(*args)) {
            snprintf(err, en, "Too many terminal arguments.");
            return -1;
        }
        args[n++] = (char *)q->argv[i];
    }
    args[n] = NULL;
    int rc = run_self_status(q->cwd && *q->cwd ? q->cwd : NULL, args, err, en, id, cap);
    if (rc == BACKMUX_EXIT_NAME_TAKEN) return EEXIST;
    return rc == 0 && backmux_valid_id(id) ? 0 : -1;
}

bool mux_start_terminal(const struct bm_terminal *q, bool system, char *id, size_t cap, char *err, size_t en) {
    int rc = start_terminal(q, system, id, cap, err, en);
    if (rc == EEXIST && q->auto_remove && q->name) {
        struct bm_terminal anonymous = *q;
        anonymous.name = NULL;
        rc = start_terminal(&anonymous, system, id, cap, err, en);
    }
    return rc == 0;
}

bool mux_pane_drain(struct mux *m, struct pane *p) {
    char buf[65536];
    size_t total = 0;
    uint64_t gen0 = backmux_screen_pub_gen(p->scr);
    struct backmux_screen_modes m0 = {0}, m1 = {0};
    backmux_screen_modes(p->scr, &m0);
    bool size_dirty = false;
    while (total < 1024 * 1024) {
        ssize_t k = read(p->rfd, buf, sizeof(buf));
        if (k > 0) {
            total += (size_t)k;
            size_dirty |= mux_pane_ingest(m, p, buf, (size_t)k);
        } else if (k == 0 || (errno != EAGAIN && errno != EINTR)) {
            (void)mux_scroll_sync_due(m, p, INT64_MAX); /* EOF publishes any held rows and grid. */
            p->ended = true;
            break;
        } else {
            break;
        }
    }
    backmux_screen_modes(p->scr, &m1);
    if (m && !p->ended && !p->record_is_agent && m0.alt_screen != m1.alt_screen)
        mux_pane_refresh_foreground(m, p);
    mux_display_mode_follow_cursor(p);
    return p->visible && (size_dirty || backmux_screen_pub_gen(p->scr) != gen0);
}

static void fill_first_match(const struct backmux_run_record *r,
                             char *id_out, size_t id_cap,
                             char *name_out, size_t name_cap) {
    snprintf(id_out, id_cap, "%s", r->id);
    snprintf(name_out, name_cap, "%s", r->has_name ? r->name : "");
    if (!name_out[0]) snprintf(name_out, name_cap, "%.12s", r->id);
}

void mux_identify_first_sock(const char *record_dir, const char *first_sock,
                             char *id_out, size_t id_cap,
                             char *name_out, size_t name_cap) {
    if (!id_cap || !name_cap) return;
    id_out[0] = '\0';
    name_out[0] = '\0';
    if (!record_dir || !first_sock || !first_sock[0]) return;
    struct backmux_run_record r;
    const char *base = strrchr(first_sock, '/');
    base = base ? base + 1 : first_sock;
    size_t bl = strlen(base);
    if (bl > 5 && !strcmp(base + bl - 5, ".sock") && bl - 5 < id_cap) {
        char cand[ID_STR_LEN];
        snprintf(cand, sizeof(cand), "%.*s", (int)(bl - 5), base);
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(record_dir, cand, &r, path, sizeof(path)) == 0) {
            if (r.has_console && !strcmp(r.console_sock, first_sock))
                fill_first_match(&r, id_out, id_cap, name_out, name_cap);
            backmux_free_run_record(&r);
            if (id_out[0]) return;
        }
    }
    DIR *d = opendir(record_dir);
    struct dirent *e;
    while (d && (e = readdir(d))) {
        size_t l = strlen(e->d_name);
        if (l < 6 || strcmp(e->d_name + l - 5, ".json") || l - 5 >= id_cap) continue;
        char id[ID_STR_LEN];
        snprintf(id, sizeof(id), "%.*s", (int)(l - 5), e->d_name);
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(record_dir, id, &r, path, sizeof(path)) != 0) continue;
        if (r.has_console && !strcmp(r.console_sock, first_sock))
            fill_first_match(&r, id_out, id_cap, name_out, name_cap);
        backmux_free_run_record(&r);
        if (id_out[0]) break;
    }
    if (d) closedir(d);
}
