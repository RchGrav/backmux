#include "shim.h"
#include "backmux/screen.h"
#include "backmux/term.h"
#include "backmux/console_internal.h"
#include "backmux/output.h"

/* shim/holder.c - the holder: the process on a terminal, its recording,
 * and its spool log (shim.h). One relay connects at a time through the
 * link; a newer connection replaces an older one. A connection never ends
 * the process: only its own exit or a signal the relay passes on does. */

#define LOG_FRAME_BYTES (256u * 1024)
#define QUEUE_BYTES (1u << 20)
/* After the process ends, its terminal is read until it closes, or this
 * long: a program it started may hold the terminal open. */
#define DRAIN_MS 500

struct holder {
    struct spool log;
    struct th6_spool th6;
    struct backmux_screen *screen;
    struct backmux_recorder *rec;
    pid_t pid;
    int pty; /* bidirectional socket for a stream, terminal master otherwise */
    int diagnostics;
    bool stream;
    bool exited, finished;
    int status;
    int64_t exited_ms;
    int listen_fd, client;
    struct remote_link link;
    struct shim_tunnel tunnel;
    uint64_t session; /* of the relay whose replay the recording's calls are for */
    uint64_t run;     /* this holder's: a relay's place in the log names it */
    bool greeted, lost;
    int runs;            /* recording runs started after the first */
    char th6_path[32];   /* the screens' spool file of the current recording run */
    uint64_t input; /* input bytes taken, in all (SHIM_INPUT_ACK) */
    bool live;      /* the relay said hello on this connection */
    uint64_t sent; /* the next log byte for the relay */
    bool oauth_watch;
    uint16_t oauth_port;
    int64_t oauth_scan_ms;
    char *inq;     /* typed input the terminal has not taken yet */
    size_t inlen, incap;
};

static volatile sig_atomic_t g_child;
static int g_child_pipe[2] = {-1, -1};
static volatile sig_atomic_t g_child_pipe_wr = -1;

static void on_child(int sig) {
    (void)sig;
    g_child = 1;
    int fd = (int)g_child_pipe_wr;
    if (fd >= 0) {
        int saved = errno;
        char c = 'C';
        (void)!write(fd, &c, 1);
        errno = saved;
    }
}

static void cap_timeout(int64_t *timeout, int64_t ms) {
    if (ms < 0) ms = 0;
    if (*timeout < 0 || ms < *timeout) *timeout = ms;
}

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static int log_calls(void *ctx, const void *data, size_t len) {
    struct holder *h = ctx;
    return spool_append(&h->log, SHIM_REC_CALLS, NULL, 0, data, len);
}

static void feed_screen(void *ctx, const char *buf, size_t n) {
    backmux_screen_feed(((struct holder *)ctx)->screen, buf, n);
}

static void output(struct holder *h, const char *buf, size_t n) {
    (void)spool_append(&h->log, SHIM_REC_OUTPUT, NULL, 0, buf, n);
    if (h->stream) return;
    backmux_recorder_foreground(&h->rec, h->pty, h->pid, NULL);
    backmux_recorder_output(&h->rec, h->screen, feed_screen, h, BACKMUX_OUTPUT_TERMINAL, buf, n);
    /* The program's queries are answered by the broker on the relay's
     * machine, which shows the terminal; an answer from here too would
     * reach the program twice. */
    backmux_screen_discard_output(h->screen);
    th6_spool_collect(&h->th6, &h->log, false);
}

static void drop_client(struct holder *h) {
    shim_tunnel_close_all(&h->tunnel);
    if (h->client < 0) return;
    remote_link_free(&h->link);
    close(h->client);
    h->client = -1;
    h->live = false;
    h->oauth_watch = false;
    h->oauth_port = 0;
}

static void gone(struct holder *h, const char *why) {
    (void)remote_link_send(&h->link, SHIM_GONE, 0, why, strlen(why), NULL, 0);
    (void)remote_link_flush(&h->link);
    drop_client(h);
}

static void flush_input(struct holder *h) {
    while (h->inlen && h->pty >= 0) {
        ssize_t n = write(h->pty, h->inq, h->inlen);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) {
            if (n < 0 && errno != EAGAIN) h->inlen = 0; /* the terminal is gone */
            return;
        }
        memmove(h->inq, h->inq + n, h->inlen - (size_t)n);
        h->inlen -= (size_t)n;
    }
}

static void queue_input(struct holder *h, const unsigned char *p, size_t n) {
    if (h->exited) return;
    if (h->inlen + n > (16u << 20)) {
        if (h->stream) drop_client(h); /* leave bytes unacknowledged for replay */
        return;
    }
    if (h->inlen + n > h->incap) {
        size_t cap = h->incap ? h->incap : 4096;
        while (cap < h->inlen + n) cap *= 2;
        char *grown = realloc(h->inq, cap);
        if (!grown) {
            if (h->stream) drop_client(h);
            return;
        }
        h->inq = grown, h->incap = cap;
    }
    memcpy(h->inq + h->inlen, p, n);
    h->inlen += n;
    flush_input(h);
}

static void resize(struct holder *h, unsigned short cols, unsigned short rows) {
    if (h->stream || !cols || !rows) return;
    struct winsize ws = {.ws_row = rows, .ws_col = cols};
    if (h->pty >= 0) (void)ioctl(h->pty, TIOCSWINSZ, &ws);
    backmux_screen_resize(h->screen, rows, cols);
    backmux_recorder_read(&h->rec, h->screen); /* a resize is recorded when it happens */
    th6_spool_collect(&h->th6, &h->log, false);
}

/* A relay of another session has no replay of the calls made so far (the
 * ids the call log gave live in the old relay's memory): the recording
 * ends its run and starts another here. The screens and the output go on
 * whole; the archive's text has no lines from where the old relay stopped
 * to here. */
static void restart_recording(struct holder *h) {
    if (h->exited || !h->rec) return;
    uint64_t reached = backmux_recorder_close(&h->rec, h->screen, false, 0);
    th6_spool_collect(&h->th6, &h->log, true);
    (void)spool_append(&h->log, SHIM_REC_RUN, NULL, 0, NULL, 0);
    snprintf(h->th6_path, sizeof(h->th6_path), "rec.%d.th6", ++h->runs);
    h->th6 = (struct th6_spool){.path = h->th6_path};
    h->rec = backmux_recorder_open_spool(log_calls, h, h->th6.path, h->screen, reached);
    th6_spool_collect(&h->th6, &h->log, false);
}

/* The relay's hello: its place in the log, and the state it is answered
 * with (backmux/link.h). */
static void hello(struct holder *h, const unsigned char *p, uint32_t len) {
    if (len < SHIM_HELLO_HEAD + 1 || p[0] != SHIM_PROTOCOL) {
        gone(h, "the shim there speaks another protocol");
        return;
    }
    unsigned char st[17] = {0};
    if (!h->greeted) st[16] |= SHIM_STATE_STARTED | (h->lost ? SHIM_STATE_LOST : 0);
    if (h->exited) st[16] |= SHIM_STATE_ENDED;
    h->greeted = true;
    if (remote_get_u64(p + 1) != h->session) h->session = remote_get_u64(p + 1), restart_recording(h);
    if (remote_get_u64(p + 9) == h->run) spool_ack(&h->log, remote_get_u64(p + 17));
    remote_put_u64(st, h->run), remote_put_u64(st + 8, h->log.start);
    (void)remote_link_send(&h->link, SHIM_STATE, 0, st, sizeof(st), NULL, 0);
    h->sent = h->log.start;
    h->live = true;
}

static void frame(struct holder *h, const struct remote_frame *f) {
    const unsigned char *p = f->payload;
    switch (f->type) {
    case SHIM_HELLO: hello(h, p, f->len); break;
    case SHIM_INPUT:
        if (f->len >= 8) {
            uint64_t at = remote_get_u64(p), n = f->len - 8;
            /* Input sent again after a reconnection: what was taken is skipped. */
            uint64_t skip = at < h->input ? h->input - at : 0;
            if (skip < n) queue_input(h, p + 8 + skip, (size_t)(n - skip));
            if (h->client < 0) return;
            if (at + n > h->input) h->input = at + n;
            unsigned char ack[8];
            remote_put_u64(ack, h->input);
            (void)remote_link_send(&h->link, SHIM_INPUT_ACK, 0, ack, sizeof(ack), NULL, 0);
        }
        break;
    case SHIM_WINDOW:
        if (f->len >= 4) resize(h, remote_get_u16(p), remote_get_u16(p + 2));
        break;
    case SHIM_ACK:
        if (f->len >= 8) spool_ack(&h->log, remote_get_u64(p));
        break;
    case SHIM_SIGNAL:
        if (f->len >= 4 && !h->exited && h->pid > 0) (void)kill(-h->pid, (int)remote_get_u32(p));
        break;
    case SHIM_PING: (void)remote_link_send(&h->link, SHIM_PONG, 0, NULL, 0, NULL, 0); break;
    case SHIM_OAUTH_PORT:
        h->oauth_watch = true;
        h->oauth_scan_ms = 0;
        break;
    case SHIM_TCP_OPEN:
    case SHIM_TCP_DATA:
    case SHIM_TCP_CLOSE: shim_tunnel_frame(&h->tunnel, &h->link, f); break;
    default: break;
    }
}

/* Queues the log the relay has not been sent yet, as far as the
 * connection keeps up. */
static void pump(struct holder *h) {
    static unsigned char buf[LOG_FRAME_BYTES];
    while (h->client >= 0 && h->live && h->sent < h->log.end && remote_link_queued(&h->link) < QUEUE_BYTES) {
        ssize_t n = spool_read(&h->log, h->sent, buf, sizeof(buf));
        if (n <= 0) {
            gone(h, "the spool log there is damaged");
            return;
        }
        unsigned char at[8];
        remote_put_u64(at, h->sent);
        if (remote_link_send(&h->link, SHIM_LOG, 0, at, sizeof(at), buf, (size_t)n) != 0) return;
        h->sent += (uint64_t)n;
    }
}

static void read_output(struct holder *h, int *fd) {
    char buf[BACKMUX_OUTPUT_BLOCK_SIZE];
    for (int i = 0; i < 16 && *fd >= 0; i++) {
        ssize_t n = read(*fd, buf, sizeof(buf));
        if (n > 0) {
            if (fd == &h->diagnostics)
                (void)spool_append(&h->log, SHIM_REC_STDERR, NULL, 0, buf, (size_t)n);
            else output(h, buf, (size_t)n);
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else if (n < 0 && errno == EAGAIN) {
            return;
        } else { /* EIO: no one holds the terminal any more */
            close(*fd);
            *fd = -1;
        }
    }
}

/* The process ended and its terminal was read: the recording ends with
 * its status, and the log with the status itself. */
static void finish(struct holder *h) {
    if (!h->stream) {
        backmux_recorder_close(&h->rec, h->screen, true, h->status);
        th6_spool_collect(&h->th6, &h->log, true);
    }
    unsigned char st[4];
    remote_put_u32(st, (uint32_t)h->status);
    (void)spool_append(&h->log, SHIM_REC_EXIT, NULL, 0, st, sizeof(st));
    h->finished = true;
}

/* Every byte reached the relay: nothing of the process is left here. The
 * folder goes before the connection closes, so a relay that starts the
 * process again after this one ended finds no folder. */
static _Noreturn void leave(struct holder *h) {
    char cwd[BACKMUX_PATH_MAX];
    DIR *d = opendir(".");
    for (struct dirent *e; d && (e = readdir(d)) != NULL;)
        if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..")) (void)unlink(e->d_name);
    if (d) closedir(d);
    if (getcwd(cwd, sizeof(cwd)) && chdir("..") == 0) (void)rmdir(cwd);
    drop_client(h);
    _exit(0);
}

static int listen_here(void) {
    struct sockaddr_un a = {.sun_family = AF_UNIX};
    snprintf(a.sun_path, sizeof(a.sun_path), "sock");
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;
    (void)unlink("sock");
    if (bind(fd, (struct sockaddr *)&a, sizeof(a)) != 0 || listen(fd, 4) != 0) {
        close(fd);
        return -1;
    }
    /* macOS has no SOCK_CLOEXEC: the process must not inherit it. */
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    (void)fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
    return fd;
}

static int prepare_child(void *ctx) {
    const struct shim_start *s = ctx;
    for (int i = 0; i < s->envc; i++)
        if (putenv(s->env[i]) != 0) return -1;
    return 0;
}

/* ACP JSON-RPC and tracker requests must survive reconnect byte-for-byte.
 * A socket pair keeps terminal echo, line editing and signals out of the
 * stream. The holder spools stderr separately from protocol output. */
static int spawn_stream(struct holder *h, const struct shim_start *s, int ready) {
    int io[2], err[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, io) < 0 || pipe(err) < 0) return -1;
    h->pid = fork();
    if (h->pid < 0) return -1;
    if (!h->pid) {
        close(ready);
        close(io[0]);
        close(err[0]);
        if (setsid() < 0 || dup2(io[1], 0) < 0 || dup2(io[1], 1) < 0 || dup2(err[1], 2) < 0) _exit(126);
        close(io[1]);
        close(err[1]);
        signal(SIGPIPE, SIG_DFL);
        signal(SIGCHLD, SIG_DFL);
        if (prepare_child((void *)s) || chdir(getenv("HOME"))) _exit(126);
        execvp(s->argv[0], s->argv);
        perror("backmux stream");
        _exit(127);
    }
    close(io[1]);
    close(err[1]);
    h->pty = io[0];
    h->diagnostics = err[0];
    (void)fcntl(io[0], F_SETFL, O_NONBLOCK);
    (void)fcntl(err[0], F_SETFL, O_NONBLOCK);
    return 0;
}

/* The process on a new pane. "$SHELL" alone is the person's login
 * shell there, as ssh starts it. */
static int spawn(struct holder *h, const struct shim_start *s) {
    char login[BACKMUX_PATH_MAX + 2];
    char *login_argv[] = {login, NULL};
    struct backmux_term_spawn spec = {.prepare_child = prepare_child, .context = (void *)s, .argv = s->argv,
                                      .cwd = getenv("HOME"), .rows = s->rows, .cols = s->cols};
    if (s->argc == 1 && !strcmp(s->argv[0], "$SHELL")) {
        const char *shell = getenv("SHELL");
        struct passwd *pw = shell && *shell ? NULL : getpwuid(getuid());
        if (!shell || !*shell) shell = pw && pw->pw_shell && *pw->pw_shell ? pw->pw_shell : "/bin/sh";
        const char *base = strrchr(shell, '/');
        snprintf(login, sizeof(login), "-%s", base ? base + 1 : shell);
        spec.argv = login_argv;
        spec.exec_path = shell;
    }
    if (backmux_term_pty_spawn(&spec, &h->pty, &h->pid) != 0) return -1;
    (void)fcntl(h->pty, F_SETFL, fcntl(h->pty, F_GETFL) | O_NONBLOCK);
    return 0;
}

static void start(struct holder *h, const struct shim_start *s, int ready) {
    char why[512];
    signal(SIGPIPE, SIG_IGN);
    if (pipe(g_child_pipe) == 0) {
        for (int i = 0; i < 2; i++) {
            (void)fcntl(g_child_pipe[i], F_SETFD, FD_CLOEXEC);
            (void)fcntl(g_child_pipe[i], F_SETFL, fcntl(g_child_pipe[i], F_GETFL) | O_NONBLOCK);
        }
        g_child_pipe_wr = g_child_pipe[1];
    }
    struct sigaction sa = {.sa_handler = on_child, .sa_flags = SA_NOCLDSTOP};
    sigemptyset(&sa.sa_mask);
    sigaction(SIGCHLD, &sa, NULL);
    h->pty = h->diagnostics = h->listen_fd = h->client = -1;
    h->stream = !s->rows && !s->cols;
    shim_tunnel_init(&h->tunnel);
    spool_open(&h->log);
    snprintf(h->th6_path, sizeof(h->th6_path), "rec.th6");
    h->th6.path = h->th6_path;
    if (!h->stream) h->screen = backmux_screen_new(s->rows, s->cols);
    if ((!h->stream && !h->screen) || (h->listen_fd = listen_here()) < 0) {
        snprintf(why, sizeof(why), "the shim could not start: %s", strerror(errno));
    } else if ((h->stream ? spawn_stream(h, s, ready) : spawn(h, s)) != 0) {
        snprintf(why, sizeof(why), "cannot start %s there: %s", s->argv[0], strerror(errno));
    } else {
        if (!h->stream) {
            h->rec = backmux_recorder_open_spool(log_calls, h, h->th6.path, h->screen, s->not_before_ns);
            th6_spool_collect(&h->th6, &h->log, false);
        }
        (void)backmux_write_all(ready, "", 1);
        close(ready);
        return;
    }
    (void)backmux_write_all(ready, why, strlen(why));
    _exit(1);
}

_Noreturn void shim_holder_run(const struct shim_start *s, int ready) {
    static struct holder holder;
    struct holder *h = &holder;
    h->session = s->session, h->lost = s->lost;
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd < 0 || read(fd, &h->run, sizeof(h->run)) != (ssize_t)sizeof(h->run)) h->run = (uint64_t)getpid() << 32 ^ (uint64_t)time(NULL);
    if (fd >= 0) close(fd);
    if (!h->run) h->run = 1;
    start(h, s, ready);
    for (;;) {
        if (g_child) {
            g_child = 0;
            int st;
            if (!h->exited && waitpid(h->pid, &st, WNOHANG) == h->pid) {
                h->exited = true, h->status = st, h->exited_ms = mono_ms();
                h->inlen = 0;
            }
        }
        if (h->exited && !h->finished && ((h->pty < 0 && h->diagnostics < 0) || mono_ms() - h->exited_ms >= DRAIN_MS)) finish(h);
        if (h->finished && h->log.start == h->log.end) leave(h);
        /* Its folder is gone (its socket with it): no relay can reach it
         * again, so what it keeps can never be sent. A process that runs
         * on is not ended for that. */
        if (h->finished && access("sock", F_OK) != 0 && errno == ENOENT) {
            drop_client(h);
            _exit(0);
        }
        int64_t timeout = h->finished ? 60000 : -1;
        /* Fallback poll cap only when SIGCHLD self-pipe creation failed (EMFILE). */
        if (g_child_pipe[0] < 0 && !h->exited) cap_timeout(&timeout, 250);
        if (h->rec) {
            int64_t rec_due = backmux_recorder_tick(&h->rec, h->screen, INT_MAX);
            if (h->rec && rec_due < INT_MAX) cap_timeout(&timeout, rec_due);
            th6_spool_collect(&h->th6, &h->log, false);
        }
        if (h->exited && !h->finished) cap_timeout(&timeout, h->exited_ms + DRAIN_MS - mono_ms());
        if (h->oauth_watch && h->client >= 0 && h->live && !h->exited && h->pid > 0) {
            int64_t now = mono_ms();
            if (now - h->oauth_scan_ms >= 250) {
                h->oauth_scan_ms = now;
                uint16_t p = shim_tunnel_find_listen_port(h->pid);
                if (p && p != h->oauth_port) {
                    unsigned char pb[2];
                    remote_put_u16(pb, p);
                    if (remote_link_send(&h->link, SHIM_OAUTH_PORT, 0, pb, sizeof(pb), NULL, 0) == 0)
                        h->oauth_port = p;
                }
            }
            /* Linux /proc/net/tcp gives no fd event when a login child binds a loopback port; poll only during active sign-in (SHIM_OAUTH_PORT). */
            cap_timeout(&timeout, h->oauth_scan_ms + 250 - now);
        }
        /* Sent now, so the poll below waits on the connection only when it
         * is full: a frame queued here and sent after the poll would end
         * the poll at once, and every pass records a moment. */
        pump(h);
        if (h->client >= 0 && (remote_link_flush(&h->link) != 0 || h->link.closed)) drop_client(h);
        struct pollfd p[5 + SHIM_TUNNEL_MAX];
        int n = 0, si = -1, pi = -1, ei = -1, li = -1, ci = -1;
        int t_map[SHIM_TUNNEL_MAX];
        if (g_child_pipe[0] >= 0) si = n, p[n++] = (struct pollfd){.fd = g_child_pipe[0], .events = POLLIN};
        if (h->pty >= 0) pi = n, p[n++] = (struct pollfd){.fd = h->pty, .events = POLLIN | (h->inlen ? POLLOUT : 0)};
        if (h->diagnostics >= 0) ei = n, p[n++] = (struct pollfd){.fd = h->diagnostics, .events = POLLIN};
        li = n, p[n++] = (struct pollfd){.fd = h->listen_fd, .events = POLLIN};
        if (h->client >= 0)
            ci = n, p[n++] = (struct pollfd){.fd = h->client, .events = POLLIN | (remote_link_queued(&h->link) ? POLLOUT : 0)};
        int t_start = n;
        bool allow_tcp_read = h->client >= 0 && remote_link_queued(&h->link) < QUEUE_BYTES;
        int t_n = shim_tunnel_poll_fill(&h->tunnel, p + n, t_map, SHIM_TUNNEL_MAX, allow_tcp_read);
        n += t_n;
        int poll_to = timeout < 0 ? -1 : (timeout > INT_MAX ? INT_MAX : (int)timeout);
        if (poll(p, (nfds_t)n, poll_to) < 0 && errno != EINTR) _exit(1);
        if (si >= 0 && (p[si].revents & POLLIN)) {
            char drain[64];
            while (read(g_child_pipe[0], drain, sizeof(drain)) > 0) continue;
        }
        if (pi >= 0 && (p[pi].revents & POLLOUT)) flush_input(h);
        if (pi >= 0 && (p[pi].revents & (POLLIN | POLLHUP | POLLERR))) read_output(h, &h->pty);
        if (ei >= 0 && (p[ei].revents & (POLLIN | POLLHUP | POLLERR))) read_output(h, &h->diagnostics);
        if (p[li].revents & POLLIN) {
            int fd = accept(h->listen_fd, NULL, NULL);
            if (fd >= 0) {
                drop_client(h);
                (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
                (void)fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
                h->client = fd;
                remote_link_init(&h->link, fd, fd);
                ci = -1;
            }
        }
        if (ci >= 0 && (p[ci].revents & (POLLIN | POLLHUP | POLLERR))) {
            remote_link_read(&h->link);
            struct remote_frame f;
            while (h->client >= 0 && remote_link_next(&h->link, &f)) frame(h, &f);
        }
        if (t_n > 0 && h->client >= 0) shim_tunnel_poll_handle(&h->tunnel, &h->link, p + t_start, t_map, t_n);
        if (h->client >= 0) {
            pump(h);
            if (remote_link_flush(&h->link) != 0 || h->link.closed) drop_client(h);
        }
    }
}
