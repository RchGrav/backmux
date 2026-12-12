#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"

#include <sys/file.h>

/* runtime/linked_machines.c - linked machines (docs/linked-workspaces.md,
 * section 8): the link, and what backmux serves to a machine linked to it.
 *
 * The link is a process of its own (backmux remote _link NAME), not part of
 * a terminal, because it belongs to the machine (section 9, rule 5). It
 * runs the machine's command with backmux remote serve --link HOST there,
 * which sends that machine's process records whenever they change:
 *   list
 *   p ID KIND SAVED NAME AGENT COMMAND
 *   y LAYOUT LINE      a line of a saved layout (linked_layouts.c)
 *   end
 * Each side sends its own list, with "machine ID" (the store's own ID,
 * linked_self_id) after "list", and keeps the other's in
 * <store>/links/NAME.list ("pid PID" of the process that keeps it, then the
 * list's lines), which the Record Manager reads (console/mux_links.c); NAME
 * is the remote machine's name here, or the host name the linking machine
 * gave. The served side also listens on <store>/links/NAME.sock, where its
 * terminals ask for a stream back from the linking machine
 * (linked_streams.c): their "open TOKEN ID" goes up the link. <store>/links/NAME.status says how the link
 * stands. A terminal attaches one of those processes through backmux
 * remote _console NAME ID, which runs backmux remote serve --console ID
 * there: its standard input and output are then that process's console.
 * The console protocol runs over it unchanged. */

#define LINK_TICK_MS 1000
#define LINK_RETRY_MS 5000
#define LIST_MAX (256 * 1024)

#define FIND_BACKMUX REMOTE_FIND_BACKMUX

static volatile sig_atomic_t stopping;
static volatile sig_atomic_t stop_wake = -1; /* written by on_stop: wakes the wait between connections */
static void on_stop(int sig) {
    (void)sig;
    stopping = 1;
    if (stop_wake >= 0) { int e = errno; (void)!write(stop_wake, "x", 1); errno = e; }
}

static int64_t now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

int linked_path(const struct backmux_store *store, const char *name, const char *suffix, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/links", store->base) != 0 || backmux_mkdir_p_mode(dir, 0700) != 0)
        return -1;
    return backmux_checked_snprintf(out, n, "%s/%s%s", dir, name, suffix);
}

static void drop_file(const struct backmux_store *store, const char *name, const char *suffix) {
    char path[BACKMUX_PATH_MAX];
    if (linked_path(store, name, suffix, path, sizeof(path)) == 0) (void)unlink(path);
}

void linked_host(char *out, size_t n) {
    char host[256] = "";
    if (gethostname(host, sizeof(host) - 1) != 0) host[0] = '\0';
    host[strcspn(host, ".")] = '\0'; /* rich-desktop.local: rich-desktop */
    for (char *c = host; *c; c++)
        if (!isalnum((unsigned char)*c) && *c != '-' && *c != '_') *c = '-';
    const char *start = host;
    while (*start == '-') start++;
    snprintf(out, n, "%.*s", ALIAS_MAX_LEN, start);
    /* empty, or 12 hex digits as a container's is: read as a process ID */
    if (!backmux_valid_alias(out)) snprintf(out, n, "host");
}

/* ---- this machine's process records, as the list sends them -------------- */

struct listing {
    char *text;
    size_t len;
};

/* "p ID KIND SAVED NAME AGENT COMMAND": KIND is tty (a running terminal,
 * which can be attached), run (running, with no terminal), or ended; SAVED
 * is 1 for a saved process; AGENT is the agent harness that runs in it
 * (console/agents.c), or "-". */
static int add_record(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct listing *l = ctx;
    if (!r) return 0;
    bool running = !r->has_exit_code && !r->has_ended_at && (!r->has_state || !strcmp(r->state, "running")) &&
                   backmux_console_record_alive(r);
    const char *kind = !running ? "ended" : backmux_record_is_acp_broker(r) ? "acp" : r->recipe.mode_tty && r->has_console ? "tty" : "run";
    char command[256];
    snprintf(command, sizeof(command), "%.*s", (int)sizeof(command) - 1, r->cmdline);
    for (char *c = command; *c; c++)
        if (*c == '\n' || *c == '\r' || *c == '\t') *c = ' ';
    char agent[AGENT_NAME_MAX];
    if (!running || !backmux_agent_of_record(r, agent, sizeof(agent)) || !backmux_valid_alias(agent)) snprintf(agent, sizeof(agent), "-");
    int w = snprintf(l->text + l->len, LIST_MAX - l->len, "p %s %s %d %s %s %s\n", id, kind, r->saved ? 1 : 0,
                     r->has_name && r->name[0] ? r->name : "-", agent, command);
    if (w > 0 && (size_t)w < LIST_MAX - l->len) l->len += (size_t)w;
    return 0;
}

int linked_self_id(const struct backmux_store *store, char out[LINKED_TOKEN_LEN + 1]) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (linked_path(store, "self", "", path, sizeof(path)) != 0) return -1;
    if (backmux_read_owned_file_no_symlink(path, &text) == 0) {
        size_t n = strcspn(text, "\n");
        bool ok = n == LINKED_TOKEN_LEN && strspn(text, "0123456789abcdef") >= n;
        if (ok) snprintf(out, LINKED_TOKEN_LEN + 1, "%.*s", LINKED_TOKEN_LEN, text);
        free(text);
        if (ok) return 0;
    }
    char line[LINKED_TOKEN_LEN + 2];
    if (linked_random_hex(out, LINKED_TOKEN_LEN) != 0) return -1;
    snprintf(line, sizeof(line), "%s\n", out);
    remote_write_whole(path, line, LINKED_TOKEN_LEN + 1);
    return 0;
}

/* "list\nmachine ID\n...end\n" into text (LIST_MAX bytes); its length. */
static size_t running_list(const struct backmux_store *store, const char *home, char *text) {
    struct listing l = {text, 0};
    char self[LINKED_TOKEN_LEN + 1] = "-";
    (void)linked_self_id(store, self);
    l.len = (size_t)snprintf(text, LIST_MAX, "list\nmachine %s\n", self);
    (void)backmux_for_each_record(store->record_dir, add_record, &l);
    if (l.len + 5 < LIST_MAX) l.len += linked_layouts_list(home, text + l.len, LIST_MAX - l.len - 5);
    if (l.len + 5 < LIST_MAX) l.len += (size_t)snprintf(text + l.len, LIST_MAX - l.len, "end\n");
    return l.len;
}

static int write_wait(int fd, const char *s, size_t n) {
    while (n) {
        ssize_t w = write(fd, s, n);
        if (w > 0) {
            s += w, n -= (size_t)w;
        } else if (w < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            struct pollfd p = {.fd = fd, .events = POLLOUT};
            if (poll(&p, 1, 5000) <= 0) return -1;
        } else if (!(w < 0 && errno == EINTR)) {
            return -1;
        }
    }
    return 0;
}

/* One end of the link's connection. */
struct side {
    const struct backmux_store *store;
    const char *home; /* whose layouts the list sends */
    const char *keep_as;   /* the other machine's lists are kept as <keep_as>.list */
    const char *opens_for; /* the link: the machine's name, for its "open" lines; NULL: none taken */
    int in, out, err;
    int listener; /* serve --link: <keep_as>.sock, where a terminal here asks for a stream; -1: none */
    bool (*go_on)(void *);
    void *ctx;
    bool *ever; /* the link: whether a list came */
};

/* The other side's lines: a whole list (between "list" and "end") is kept
 * in <store>/links/KEEP_AS.list. False when the connection ended. */
struct reader {
    char buf[LIST_MAX], list[LIST_MAX];
    size_t len, list_len;
    bool in_list, person; /* person: a "person" line came; the name here may have changed */
    char peer_id[LINKED_TOKEN_LEN + 1]; /* the other machine's store ID, from its list */
};

/* A stream asked for by the other side: "open TOKEN ID GEN 0|1" (1: a
 * resume), "files TOKEN ID", or "run TOKEN". */
struct ask {
    char token[LINKED_TOKEN_LEN + 1], id[ID_STR_LEN], gen[LINKED_TOKEN_LEN + 1];
    bool resume, files;
};

/* backmux remote _reverse NAME TOKEN ID GEN [--resume] (GEN --files for
 * "files"), or for "run" _run NAME TOKEN, apart from this process. */
static void start_reverse(const char *name, const struct ask *a) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return;
    pid_t pid = fork();
    if (pid == 0) {
        (void)setsid();
        if (fork() != 0) _exit(0);
        int null = open("/dev/null", O_RDWR | O_CLOEXEC);
        if (null >= 0) dup2(null, 0), dup2(null, 1), dup2(null, 2);
        if (a->files)
            execl(self, "backmux", "remote", "_reverse", name, a->token, a->id, "--files", (char *)NULL);
        else if (a->id[0])
            execl(self, "backmux", "remote", "_reverse", name, a->token, a->id, a->gen, a->resume ? "--resume" : (char *)NULL,
                  (char *)NULL);
        else
            execl(self, "backmux", "remote", "_run", name, a->token, (char *)NULL);
        _exit(127);
    }
    if (pid > 0)
        while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) continue;
}

/* The words of an "open", "files" or "run" line, checked; id is "" for run. */
static bool open_line(const char *line, struct ask *a) {
    char t[LINKED_TOKEN_LEN + 2] = "", i[ID_STR_LEN + 2] = "", g[LINKED_TOKEN_LEN + 2] = "";
    int resume = 0;
    bool run = sscanf(line, "run %17s", t) == 1, files = !run && sscanf(line, "files %17s %13s", t, i) == 2;
    if (files && !backmux_valid_id(i)) return false;
    if (!run && !files && (sscanf(line, "open %17s %13s %17s %d", t, i, g, &resume) != 4 || !backmux_valid_id(i) ||
                           !linked_valid_token(g)))
        return false;
    if (!linked_valid_token(t)) return false;
    snprintf(a->token, sizeof(a->token), "%s", t);
    snprintf(a->id, sizeof(a->id), "%s", run ? "" : i);
    snprintf(a->gen, sizeof(a->gen), "%s", run || files ? "" : g);
    a->resume = resume == 1;
    a->files = files;
    return true;
}

static int put_ask(char *out, size_t n, const struct ask *a) {
    return a->files   ? snprintf(out, n, "files %s %s\n", a->token, a->id)
           : a->id[0] ? snprintf(out, n, "open %s %s %s %d\n", a->token, a->id, a->gen, a->resume ? 1 : 0)
                      : snprintf(out, n, "run %s\n", a->token);
}

static bool read_lines(struct reader *rd, const struct side *s, bool *got) {
    ssize_t r = read(s->in, rd->buf + rd->len, sizeof(rd->buf) - 1 - rd->len);
    if (r == 0 || (r < 0 && errno != EAGAIN && errno != EINTR)) return false;
    if (r < 0) return true;
    rd->len += (size_t)r;
    char *nl;
    struct ask a;
    while ((nl = memchr(rd->buf, '\n', rd->len))) {
        *nl = '\0';
        size_t used = (size_t)(nl - rd->buf) + 1;
        if (!strcmp(rd->buf, "list")) { /* kept with this process's ID: a list whose keeper is gone is not read */
            rd->in_list = true, rd->list_len = (size_t)snprintf(rd->list, sizeof(rd->list), "pid %d\n", (int)getpid());
        } else if (!strcmp(rd->buf, "end") && rd->in_list) {
            char path[BACKMUX_PATH_MAX];
            if (linked_path(s->store, s->keep_as, ".list", path, sizeof(path)) == 0)
                remote_write_whole(path, rd->list, rd->list_len);
            rd->in_list = false;
            *got = true;
        } else if (rd->in_list && (!strncmp(rd->buf, "p ", 2) || !strncmp(rd->buf, "y ", 2) || !strncmp(rd->buf, "machine ", 8)) &&
                   rd->list_len + used < sizeof(rd->list)) {
            if (!strncmp(rd->buf, "machine ", 8) && linked_valid_token(rd->buf + 8))
                snprintf(rd->peer_id, sizeof(rd->peer_id), "%s", rd->buf + 8);
            memcpy(rd->list + rd->list_len, rd->buf, used - 1);
            rd->list[rd->list_len + used - 1] = '\n';
            rd->list_len += used;
        } else if (!rd->in_list && !strncmp(rd->buf, "you ", 4) && backmux_valid_alias(rd->buf + 4)) {
            char path[BACKMUX_PATH_MAX], line[ALIAS_MAX_LEN + 2];
            int k = snprintf(line, sizeof(line), "%s\n", rd->buf + 4); /* this machine's name there */
            if (linked_path(s->store, s->keep_as, ".as", path, sizeof(path)) == 0) remote_write_whole(path, line, (size_t)k);
        } else if (!rd->in_list && (!strncmp(rd->buf, "c ", 2) || !strncmp(rd->buf, "h ", 2))) {
            linked_chat_keep(s->store, s->keep_as, rd->peer_id, rd->buf); /* a line of its chat history */
        } else if (!rd->in_list && linked_person_line(s->store, s->home, s->keep_as, s->opens_for != NULL, rd->buf)) {
            rd->person = rd->person || !strncmp(rd->buf, "person ", 7); /* one person: the name, chat, its draft */
        } else if (!rd->in_list && !strcmp(rd->buf, "unlinked")) {
            drop_file(s->store, s->keep_as, ".from"); /* messages to it are no longer held */
        } else if (!rd->in_list && s->opens_for && open_line(rd->buf, &a)) {
            start_reverse(s->opens_for, &a); /* a terminal there attaches a process here, or runs a command */
        }
        memmove(rd->buf, rd->buf + used, rd->len - used);
        rd->len -= used;
    }
    if (rd->len == sizeof(rd->buf) - 1) rd->len = 0; /* a line too long: dropped */
    return true;
}


static void set_status(const struct backmux_store *store, const char *name, const char *text) {
    char path[BACKMUX_PATH_MAX], line[400];
    int n = snprintf(line, sizeof(line), "%s\n", text);
    if (n > 0 && linked_path(store, name, ".status", path, sizeof(path)) == 0)
        remote_write_whole(path, line, (size_t)n < sizeof(line) ? (size_t)n : sizeof(line) - 1);
}

/* A terminal or command here asks for a stream: its line goes up the link. */
static bool pass_request(const struct side *s) {
    int c = accept(s->listener, NULL, NULL);
    if (c < 0) return true;
    char line[96] = "";
    struct ask a;
    struct pollfd p = {.fd = c, .events = POLLIN};
    ssize_t n = poll(&p, 1, 500) > 0 ? read(c, line, sizeof(line) - 1) : 0;
    close(c);
    if (n <= 0) return true;
    line[n] = '\0';
    if (!strcmp(line, LINKED_RENAMED)) return false; /* backmux remote rename: the link connects again under the new name */
    if (!open_line(line, &a)) return true;
    char out[96];
    int k = put_ask(out, sizeof(out), &a);
    return write_wait(s->out, out, (size_t)k) == 0;
}

/* backmux remote _flush NAME, which sends the messages held for NAME
 * (linked_msgs.c): a child of this process, so a line it waits on here is
 * still read. */
static pid_t start_flush(const char *name) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return -1;
    pid_t pid = fork();
    if (pid == 0) {
        int null = open("/dev/null", O_RDWR | O_CLOEXEC);
        if (null >= 0) dup2(null, 0), dup2(null, 1), dup2(null, 2);
        execl(self, "backmux", "remote", "_flush", name, (char *)NULL);
        _exit(127);
    }
    return pid;
}

/* Sends this machine's list whenever it changes and keeps the other's,
 * until the connection ends or stopping. Once a list has come, the
 * messages held for the other machine are sent. */
static void exchange(const struct side *s) {
    struct reader *rd = calloc(1, sizeof(*rd));
    char *mine = malloc(LIST_MAX), *sent = calloc(1, LIST_MAX);
    char why[300] = "";
    size_t sent_len = 0;
    int64_t tick = 0;
    int err = s->err;
    bool heard = false;
    pid_t flusher = -1;
    struct linked_chat_feed feed = {0};
    struct linked_person person = {0};
    char you[ALIAS_MAX_LEN + 8]; /* the other machine's name here */
    int yn = snprintf(you, sizeof(you), "you %s\n", s->keep_as);
    (void)write_wait(s->out, you, (size_t)yn); /* a write that fails: the loop sees the end */
    while (rd && mine && sent && !stopping) {
        int64_t now = now_ms();
        if (now >= tick) {
            tick = now + LINK_TICK_MS;
            if (s->go_on && !s->go_on(s->ctx)) break;
            if (flusher > 0 && waitpid(flusher, NULL, WNOHANG) != 0) flusher = -1;
            if (heard && flusher < 0 && linked_queue_waiting(s->store, s->keep_as)) flusher = start_flush(s->keep_as);
            size_t n = running_list(s->store, s->home, mine);
            if ((n != sent_len || memcmp(mine, sent, n)) && write_wait(s->out, mine, n) != 0) break;
            memcpy(sent, mine, n), sent_len = n;
            size_t cn = linked_chat_collect(s->store, &feed, mine, LIST_MAX); /* after the list, which names this machine */
            if (cn && write_wait(s->out, mine, cn) != 0) break;
            size_t pn = linked_person_collect(s->store, s->home, s->keep_as, &person, mine, LIST_MAX);
            if (pn && write_wait(s->out, mine, pn) != 0) break;
        }
        struct pollfd p[3] = {{.fd = s->in, .events = POLLIN}, {.fd = err, .events = POLLIN}, {.fd = s->listener, .events = POLLIN}};
        int ready = poll(p, 3, (int)(tick - now > 0 ? tick - now : 0));
        if (ready < 0 && errno != EINTR) break;
        if (ready <= 0) continue;
        if (p[0].revents) {
            bool got = false;
            if (!read_lines(rd, s, &got)) break;
            if (rd->person) rd->person = false, tick = 0; /* a name taken from it is sent back now, before another rename */
            heard = heard || got;
            if (got && s->ever && !*s->ever) set_status(s->store, s->keep_as, "linked");
            if (got && s->ever) *s->ever = true;
        }
        if (p[2].revents && !pass_request(s)) break;
        if (err >= 0 && p[1].revents) {
            ssize_t r = read(err, why, sizeof(why) - 1);
            if (r > 0) {
                why[r] = '\0';
                why[strcspn(why, "\r\n")] = '\0';
                if (why[0] && s->ever) {
                    char text[400];
                    remote_failure_status(why, text, sizeof(text));
                    set_status(s->store, s->keep_as, text);
                }
            } else if (r == 0) {
                err = -1;
            }
        }
    }
    if (flusher > 0) (void)kill(flusher, SIGTERM), (void)waitpid(flusher, NULL, 0);
    free(rd), free(mine), free(sent);
}

/* ---- the link here: backmux remote _link NAME ----------------------------- */

struct link_ctx {
    const char *home, *name;
};

static bool still_linked(void *ctx) {
    struct link_ctx *c = ctx;
    struct backmux_remote m;
    return backmux_remote_find(c->home, c->name, &m) == 0 && m.linked;
}

int linked_run(const struct backmux_store *store, const char *home, const char *name) {
    char path[BACKMUX_PATH_MAX], host[ALIAS_MAX_LEN + 1], script[512];
    if (linked_path(store, name, ".lock", path, sizeof(path)) != 0) return 1;
    int lock = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (lock < 0 || flock(lock, LOCK_EX | LOCK_NB) != 0) return 0; /* one link to a machine at a time */
    char pid[32];
    int pn = snprintf(pid, sizeof(pid), "%d\n", (int)getpid());
    if (ftruncate(lock, 0) == 0) (void)!pwrite(lock, pid, (size_t)pn, 0);
    int wake[2] = {-1, -1};
    if (backmux_cloexec_pipe(wake) == 0) fcntl(wake[0], F_SETFL, O_NONBLOCK), fcntl(wake[1], F_SETFL, O_NONBLOCK), stop_wake = wake[1];
    struct sigaction sa = {.sa_handler = on_stop};
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGTERM, &sa, NULL);
    (void)sigaction(SIGINT, &sa, NULL);
    (void)signal(SIGPIPE, SIG_IGN);
    (void)signal(SIGHUP, SIG_IGN);
    linked_host(host, sizeof(host));
    snprintf(script, sizeof(script), FIND_BACKMUX "exec \"$b\" remote serve --link %s", host);
    struct link_ctx ctx = {home, name};
    set_status(store, name, "connecting");
    while (!stopping && still_linked(&ctx)) {
        struct backmux_remote m;
        char **words = NULL;
        int nw = 0;
        struct transport t;
        bool ever = false;
        if (backmux_remote_find(home, name, &m) == 0 && backmux_split_words(m.command, &words, &nw) == 0 && nw &&
            transport_start(&t, words, script, true) == 0) {
            struct side s = {store, home, name, name, t.out, t.in, t.err, -1, still_linked, &ctx, &ever};
            exchange(&s);
            char said[300], text[400];
            if (!ever && remote_last_error(t.err, said, sizeof(said))) /* ssh's reason, when it ended first */
                remote_failure_status(said, text, sizeof(text)), set_status(store, name, text);
            if (!still_linked(&ctx)) (void)write_wait(t.in, "unlinked\n", 9); /* the other side stops holding */
            transport_stop(&t);
        }
        if (words) backmux_free_argv_alloc(words, nw);
        drop_file(store, name, ".list");
        if (stopping || !still_linked(&ctx)) break;
        if (ever) set_status(store, name, "unreachable: the connection ended");
        /* No event says a machine is reachable again: wait LINK_RETRY_MS, or less on a stop or a settings change. */
        struct backmux_event_watch w;
        backmux_event_watch_init(&w);
        (void)backmux_event_watch_add_fd(&w, wake[0]);
        char *slash = backmux_settings_path(home, path, sizeof(path)) == 0 ? strrchr(path, '/') : NULL;
        if (slash) *slash = '\0', (void)backmux_event_watch_add_dir(&w, path);
        for (int64_t until = now_ms() + LINK_RETRY_MS, left; !stopping && still_linked(&ctx);) {
            if ((left = until - now_ms()) <= 0) break;
            (void)backmux_event_watch_wait(&w, (int)left);
            for (char c[64]; wake[0] >= 0 && read(wake[0], c, sizeof(c)) > 0;) continue; /* a child's byte is not a stop */
        }
        backmux_event_watch_close(&w);
    }
    drop_file(store, name, ".list");
    drop_file(store, name, ".status");
    if (wake[0] >= 0) stop_wake = -1, close(wake[0]), close(wake[1]); /* the handler stops writing first */
    close(lock);
    return 0;
}

/* ---- served to a linked machine ------------------------------------------- */

/* A signal (the connection's end: SIGHUP from sshd, SIGTERM) stops the
 * loop, so what it leaves is removed. */
static void stop_on_signals(void) {
    struct sigaction sa = {.sa_handler = on_stop};
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGTERM, &sa, NULL);
    (void)sigaction(SIGINT, &sa, NULL);
    (void)sigaction(SIGHUP, &sa, NULL);
    (void)signal(SIGPIPE, SIG_IGN);
}

int linked_serve(const struct backmux_store *store, const char *from) {
    if (!backmux_valid_alias(from)) return BACKMUX_EXIT_USAGE;
    stop_on_signals();
    /* Its lists are kept under the name chosen here for host FROM (backmux
     * remote rename: "linked-name.FROM NAME"), else FROM, with a number
     * added when a remote machine here has that name or another link to
     * this machine uses it (section 11, rule 3). */
    char keep[ALIAS_MAX_LEN + 1], sock[ALIAS_MAX_LEN + 8], key[ALIAS_MAX_LEN + 16], called[ALIAS_MAX_LEN + 2] = "";
    struct backmux_remote m;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf)), *base = from;
    snprintf(key, sizeof(key), LINKED_NAME_KEY "%s", from);
    if (home && backmux_settings_get(home, key, called, sizeof(called)) == 0 && backmux_valid_alias(called)) base = called;
    for (int k = 1; k <= 9; k++) {
        if (k == 1) snprintf(keep, sizeof(keep), "%s", base);
        else snprintf(keep, sizeof(keep), "%.*s-%d", ALIAS_MAX_LEN - 2, base, k);
        snprintf(sock, sizeof(sock), "%s.sock", keep);
        if (home && backmux_remote_find(home, keep, &m) == 0) continue;
        int other = linked_socket(store, sock, false);
        if (other < 0) break;
        close(other); /* another link to this machine serves this name */
    }
    int listener = linked_socket(store, sock, true); /* -1 where sockets are denied: no stream comes back */
    char from_path[BACKMUX_PATH_MAX];
    if (linked_path(store, keep, ".from", from_path, sizeof(from_path)) == 0) remote_write_whole(from_path, from, strlen(from));
    drop_file(store, keep, ".renamed"); /* the name is a linked machine's again */
    struct side s = {store, home, keep, NULL, STDIN_FILENO, STDOUT_FILENO, -1, listener, NULL, NULL, NULL};
    exchange(&s);
    if (listener >= 0) close(listener), drop_file(store, keep, ".sock");
    drop_file(store, keep, ".list");
    return 0;
}
