#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "remote_internal.h"
#include "shim_relay.h"

/* runtime/shim_relay.c - backmux remote relay NAME -- COMMAND...: the
 * program of the broker of a process on a remote machine (shim_relay.h).
 * It reaches the machine over its command, starts the shim there (copying
 * it first when the machine has none), and asks it to start the process,
 * or to go on with it after a lost connection. Its terminal's input goes
 * to the process; the spool log comes back and is applied here. After a
 * lost connection it connects again, and the shim sends the log from the
 * last byte acknowledged. Input is kept until the shim acknowledges it, up
 * to INPUT_HELD bytes, and is sent again after a reconnection: input sent
 * into a connection as it was lost, or while it was down, still arrives. */

#define PREAMBLE_MS 30000
#define ACK_BYTES (64u * 1024)
#define ACK_MS 200
#define PING_MS 15000
#define SILENT_MS 45000 /* no frame for this long: the connection is gone */
#define RETRY_MAX_MS 10000
#define FIRST_TRIES 3   /* a machine never reached this many times: the process does not start */
/* Ended here (SIGHUP or SIGTERM, as backmux end sends): the process there
 * gets the signal, then SIGKILL after KILL_AFTER_MS, before backmux end
 * would kill the relay, which could pass nothing on after that. */
#define KILL_AFTER_MS 5000
#define END_WAIT_MS 3000
#define INPUT_HELD (1u << 20)
#define INPUT_FRAME (64u * 1024)

static int g_sig[2] = {-1, -1};

static void on_signal(int sig) {
    int saved = errno;
    unsigned char s = (unsigned char)sig;
    (void)!write(g_sig[1], &s, 1);
    errno = saved;
}

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

struct relay {
    char **transport;
    const char *id;
    int argc;
    char **argv;
    struct shim_apply a;
    struct transport t;
    struct remote_link link;
    bool up, started;
    bool hung_up; /* the terminal here closed */
    unsigned char *held; /* input the shim has not acknowledged, from held_at */
    size_t held_len, held_cap;
    uint64_t held_at;
    int tries, backoff_ms;
    int64_t retry_at, rx_ms, ping_ms, ack_ms;
    uint64_t acked;
    uint64_t token; /* this relay's, in every hello (backmux/link.h) */
    int ending;  /* the signal the process was ended with here */
    bool killed; /* SIGKILL went after it */
    int64_t end_by;
    char why[400];
};

/* A message on the terminal: it is the person's only view of the process. */
static void say(const char *fmt, const char *arg) {
    char msg[600];
    int n = snprintf(msg, sizeof(msg), "\r\nbackmux: ");
    n += snprintf(msg + n, sizeof(msg) - (size_t)n, fmt, arg);
    if (n > 0 && (size_t)n < sizeof(msg) - 2) msg[n++] = '\r', msg[n++] = '\n';
    (void)backmux_write_all(STDOUT_FILENO, msg, (size_t)n < sizeof(msg) ? (size_t)n : sizeof(msg));
}

static void window(struct relay *r) {
    struct winsize ws;
    unsigned char p[4];
    if (!r->up || ioctl(STDIN_FILENO, TIOCGWINSZ, &ws) != 0 || !ws.ws_col || !ws.ws_row) return;
    remote_put_u16(p, ws.ws_col), remote_put_u16(p + 2, ws.ws_row);
    (void)remote_link_send(&r->link, SHIM_WINDOW, 0, p, sizeof(p), NULL, 0);
}

static bool put(unsigned char **buf, size_t *len, size_t *cap, const void *p, size_t n) {
    if (*len + n > *cap) {
        size_t next = *cap ? *cap * 2 : 1024;
        while (next < *len + n) next *= 2;
        unsigned char *g = realloc(*buf, next);
        if (!g) return false;
        *buf = g, *cap = next;
    }
    memcpy(*buf + *len, p, n);
    *len += n;
    return true;
}

/* The environment the process gets from here: the terminal's type, the
 * language, and the variables the launch set (-e, --env-file), whose names
 * the relay is given (--env-names). The rest is the machine's own. */
static const char *g_env_names = "";

static bool passed(const char *entry) {
    if (!strncmp(entry, "TERM=", 5) || !strncmp(entry, "COLORTERM=", 10) || !strncmp(entry, "LANG=", 5) ||
        !strncmp(entry, "LC_", 3))
        return true;
    size_t n = strcspn(entry, "=");
    for (const char *p = g_env_names; *p; p += strcspn(p, ","), p += *p == ',') {
        size_t len = strcspn(p, ",");
        if (len == n && !strncmp(p, entry, n)) return true;
    }
    return false;
}

static int hello(struct relay *r) {
    extern char **environ;
    unsigned char *b = NULL, head[17];
    size_t len = 0, cap = 0;
    head[0] = SHIM_PROTOCOL;
    remote_put_u64(head + 1, r->a.applied);
    remote_put_u64(head + 9, r->token);
    bool ok = put(&b, &len, &cap, head, sizeof(head)) && put(&b, &len, &cap, r->id, strlen(r->id) + 1);
    if (ok && !r->started) {
        struct winsize ws = {.ws_col = 80, .ws_row = 24};
        unsigned char size[12];
        if (ioctl(STDIN_FILENO, TIOCGWINSZ, &ws) != 0 || !ws.ws_col || !ws.ws_row) ws.ws_col = 80, ws.ws_row = 24;
        remote_put_u16(size, ws.ws_col), remote_put_u16(size + 2, ws.ws_row);
        remote_put_u64(size + 4, r->a.not_before_ns);
        ok = put(&b, &len, &cap, size, sizeof(size));
        for (char **e = environ; ok && e && *e; e++)
            if (passed(*e)) ok = put(&b, &len, &cap, *e, strlen(*e) + 1);
        ok = ok && put(&b, &len, &cap, "", 1);
        for (int i = 0; ok && i < r->argc; i++) ok = put(&b, &len, &cap, r->argv[i], strlen(r->argv[i]) + 1);
    }
    int rc = ok ? remote_link_send(&r->link, SHIM_HELLO, 0, b, len, NULL, 0) : -1;
    free(b);
    return rc;
}

/* Reads what the machine prints before the shim's first frame, a byte at
 * a time so no frame byte is taken: the shim's banner, or the line that
 * asks for a copy of it. 1: the banner; 0: a copy is needed (os, arch). */
static int preamble(struct relay *r, char *os, char *arch) {
    char line[512];
    size_t n = 0;
    int64_t until = mono_ms() + PREAMBLE_MS;
    for (;;) {
        struct pollfd p[2] = {{.fd = r->t.out, .events = POLLIN}, {.fd = r->t.err, .events = POLLIN}};
        int64_t left = until - mono_ms();
        if (left <= 0 || poll(p, r->t.err >= 0 ? 2 : 1, (int)left) <= 0) {
            snprintf(r->why, sizeof(r->why), "the machine did not answer");
            return -1;
        }
        if (r->t.err >= 0 && (p[1].revents & (POLLIN | POLLHUP))) {
            char e[512];
            ssize_t k = read(r->t.err, e, sizeof(e) - 1);
            if (k > 0) {
                e[k] = '\0';
                char *last = e;
                for (char *nl = strchr(e, '\n'); nl && nl[1]; nl = strchr(nl + 1, '\n')) last = nl + 1;
                last[strcspn(last, "\r\n")] = '\0';
                if (*last) snprintf(r->why, sizeof(r->why), "%.380s", last);
            } else if (k == 0) {
                close(r->t.err), r->t.err = -1;
            }
        }
        if (!(p[0].revents & (POLLIN | POLLHUP))) continue;
        char c;
        ssize_t k = read(r->t.out, &c, 1);
        if (k == 0 || (k < 0 && errno != EAGAIN && errno != EINTR)) {
            if (!r->why[0]) snprintf(r->why, sizeof(r->why), "the connection closed");
            return -1;
        }
        if (k < 0) continue;
        if (c != '\n') {
            if (n < sizeof(line) - 1) line[n++] = c;
            continue;
        }
        line[n] = '\0';
        n = 0;
        if (!strncmp(line, SHIM_BANNER, strlen(SHIM_BANNER) - 1) && !line[strlen(SHIM_BANNER) - 1]) return 1;
        if (!strncmp(line, REMOTE_NEED_PREFIX, strlen(REMOTE_NEED_PREFIX)) &&
            sscanf(line + strlen(REMOTE_NEED_PREFIX), "%15s %15s", os, arch) == 2)
            return 0;
    }
}

static void disconnect(struct relay *r) {
    if (r->up) remote_link_free(&r->link);
    transport_stop(&r->t);
    r->up = false;
    shim_apply_reconnect(&r->a);
    r->acked = r->a.applied;
    r->retry_at = mono_ms() + r->backoff_ms;
    r->backoff_ms = r->backoff_ms * 2 > RETRY_MAX_MS ? RETRY_MAX_MS : r->backoff_ms * 2;
}

static void send_signal(struct relay *r, int sig) {
    unsigned char s[4];
    remote_put_u32(s, (uint32_t)sig);
    if (r->up) (void)remote_link_send(&r->link, SHIM_SIGNAL, 0, s, sizeof(s), NULL, 0);
}

/* Input from offset at, in frames the link takes. */
static void send_input(struct relay *r, uint64_t at, const unsigned char *p, size_t n) {
    while (r->up && n) {
        size_t piece = n < INPUT_FRAME ? n : INPUT_FRAME;
        unsigned char head[8];
        remote_put_u64(head, at);
        if (remote_link_send(&r->link, SHIM_INPUT, 0, head, sizeof(head), p, piece) != 0) return;
        at += piece, p += piece, n -= piece;
    }
}

static void connect_once(struct relay *r) {
    char script[4096], os[16], arch[16];
    r->why[0] = '\0';
    for (int copies = 0; copies < 2; copies++) {
        if (transport_shim_script(script, sizeof(script)) != 0 || transport_start(&r->t, r->transport, script, true) != 0) {
            snprintf(r->why, sizeof(r->why), "cannot run %s: %s", r->transport[0], strerror(errno));
            break;
        }
        int got = preamble(r, os, arch);
        if (got == 1) {
            remote_link_init(&r->link, r->t.out, r->t.in);
            r->up = true;
            if (hello(r) != 0) break;
            window(r);
            send_input(r, r->held_at, r->held, r->held_len);
            if (r->ending) send_signal(r, r->killed ? SIGKILL : r->ending);
            r->rx_ms = r->ping_ms = r->ack_ms = mono_ms();
            r->tries = 0;
            r->backoff_ms = 1000;
            return;
        }
        transport_stop(&r->t);
        if (got < 0 || transport_upload(r->transport, os, arch, r->why, sizeof(r->why)) != 0) break;
    }
    r->tries++;
    disconnect(r);
}

static int exit_code(int status) {
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    if (WIFSIGNALED(status)) return 128 + WTERMSIG(status);
    return 1;
}

/* The process ended there and its log is applied: the last acknowledgment
 * lets the shim leave the machine. */
static int finish(struct relay *r) {
    unsigned char at[8];
    remote_put_u64(at, r->a.applied);
    if (r->up && remote_link_send(&r->link, SHIM_ACK, 0, at, sizeof(at), NULL, 0) == 0) {
        int64_t until = mono_ms() + 3000;
        while (remote_link_queued(&r->link) && mono_ms() < until && remote_link_flush(&r->link) == 0) {
            struct pollfd p = {.fd = r->t.in, .events = POLLOUT};
            (void)poll(&p, 1, 100);
        }
        struct pollfd p = {.fd = r->t.out, .events = POLLIN};
        while (mono_ms() < until && poll(&p, 1, 100) >= 0) {
            char buf[4096];
            if (read(r->t.out, buf, sizeof(buf)) == 0) break;
        }
    }
    if (r->up) remote_link_free(&r->link), r->up = false;
    transport_stop(&r->t);
    shim_apply_close(&r->a);
    return exit_code(r->a.status);
}

static void frame(struct relay *r, const struct remote_frame *f) {
    r->rx_ms = mono_ms();
    if (f->type == SHIM_LOG && f->len >= 8) {
        r->started = true;
        if (shim_apply_log(&r->a, remote_get_u64(f->payload), f->payload + 8, f->len - 8) != 0) {
            say("%s", r->a.why);
            _exit(1);
        }
    } else if (f->type == SHIM_INPUT_ACK && f->len >= 8) {
        uint64_t to = remote_get_u64(f->payload);
        if (to > r->held_at && to <= r->held_at + r->held_len) {
            size_t done = (size_t)(to - r->held_at);
            memmove(r->held, r->held + done, r->held_len - done);
            r->held_len -= done, r->held_at = to;
        }
    } else if (f->type == SHIM_GONE) {
        char why[300];
        snprintf(why, sizeof(why), "%.*s", (int)(f->len < 299 ? f->len : 299), (const char *)f->payload);
        say("%s", why);
        _exit(1);
    }
}

static void input(struct relay *r) {
    char buf[16384];
    ssize_t n = read(STDIN_FILENO, buf, sizeof(buf));
    /* Past INPUT_HELD unacknowledged, the process is not reading: more is dropped. */
    if (n > 0 && !r->ending && r->held_len + (size_t)n <= INPUT_HELD) {
        uint64_t at = r->held_at + r->held_len;
        if (put(&r->held, &r->held_len, &r->held_cap, buf, (size_t)n)) send_input(r, at, (unsigned char *)buf, (size_t)n);
    }
    if (n == 0 || (n < 0 && errno != EINTR && errno != EAGAIN)) r->hung_up = true;
}

static void signals(struct relay *r) {
    unsigned char s[16];
    ssize_t n = read(g_sig[0], s, sizeof(s));
    for (ssize_t i = 0; i < n; i++) {
        if (s[i] == SIGWINCH) {
            window(r);
            continue;
        }
        if ((s[i] == SIGHUP || s[i] == SIGTERM) && !r->ending) r->ending = s[i], r->end_by = mono_ms() + KILL_AFTER_MS;
        send_signal(r, s[i]);
    }
}

/* Acknowledges what is applied, at most every ACK_MS or ACK_BYTES, and
 * asks for an answer when the connection has been quiet. */
static void timers(struct relay *r) {
    int64_t now = mono_ms();
    if (r->a.applied > r->acked && (r->a.applied - r->acked >= ACK_BYTES || now - r->ack_ms >= ACK_MS)) {
        unsigned char at[8];
        remote_put_u64(at, r->a.applied);
        if (remote_link_send(&r->link, SHIM_ACK, 0, at, sizeof(at), NULL, 0) == 0) r->acked = r->a.applied, r->ack_ms = now;
    }
    if (now - r->ping_ms >= PING_MS) {
        (void)remote_link_send(&r->link, SHIM_PING, 0, NULL, 0, NULL, 0);
        r->ping_ms = now;
    }
    if (now - r->rx_ms >= SILENT_MS) r->link.closed = true;
}

static int run(struct relay *r) {
    r->backoff_ms = 1000;
    connect_once(r);
    for (;;) {
        if (r->a.exited) return finish(r);
        int64_t now = mono_ms();
        if (r->ending && now >= r->end_by) {
            if (r->killed) return 128 + r->ending;
            send_signal(r, SIGKILL);
            r->killed = true, r->end_by = now + END_WAIT_MS;
        }
        if (!r->up && !r->started && r->tries >= FIRST_TRIES) {
            say("%s", r->why[0] ? r->why : "the machine cannot be reached");
            return 1;
        }
        if (!r->up && now >= r->retry_at) {
            connect_once(r);
            continue;
        }
        int64_t wait = r->up ? ACK_MS : r->retry_at - now;
        if (r->ending && r->end_by - now < wait) wait = r->end_by - now;
        int timeout = wait > 0 ? (int)wait : 0;
        struct pollfd p[4] = {{.fd = r->hung_up ? -1 : STDIN_FILENO, .events = POLLIN}, {.fd = g_sig[0], .events = POLLIN},
                              {.fd = r->up ? r->t.out : -1, .events = POLLIN},
                              {.fd = r->up && remote_link_queued(&r->link) ? r->t.in : -1, .events = POLLOUT}};
        if (poll(p, 4, timeout) < 0 && errno != EINTR) return 1;
        if (p[1].revents & POLLIN) signals(r);
        if (p[0].revents & (POLLIN | POLLHUP | POLLERR)) input(r);
        if (!r->up) continue;
        if (p[2].revents & (POLLIN | POLLHUP | POLLERR)) {
            remote_link_read(&r->link);
            struct remote_frame f;
            while (remote_link_next(&r->link, &f)) frame(r, &f);
        }
        if (r->a.exited) continue;
        timers(r);
        if (remote_link_flush(&r->link) != 0 || r->link.closed) disconnect(r);
    }
}

int backmux_remote_relay(const struct backmux_store *store, int argc, char **argv) {
    const char *home = getenv("HOME"), *id = getenv("BACKMUX_ID");
    struct backmux_remote machine;
    static struct relay r;
    char log_path[BACKMUX_PATH_MAX];
    if (argc >= 2 && !strcmp(argv[0], "--env-names")) g_env_names = argv[1], argc -= 2, argv += 2;
    /* The command line's parser takes the -- that keeps the command's
     * options from being read as backmux's. */
    int skip = argc >= 2 && !strcmp(argv[1], "--") ? 2 : 1;
    if (argc <= skip || !id || !*id) {
        fprintf(stderr, "backmux: remote relay is run by a broker for a process on a remote machine\n");
        return BACKMUX_EXIT_USAGE;
    }
    int tn = 0;
    if (!home || backmux_remote_find(home, argv[0], &machine) != 0 || backmux_split_words(machine.command, &r.transport, &tn) != 0 || !tn) {
        say("no remote machine is named %s", argv[0]);
        return 1;
    }
    r.id = id, r.argc = argc - skip, r.argv = argv + skip;
    if (backmux_checked_snprintf(log_path, sizeof(log_path), "%s/%s.log", store->log_dir, id) != 0 ||
        shim_apply_open(&r.a, log_path, STDOUT_FILENO) != 0) {
        say("%s", r.a.why[0] ? r.a.why : "the process's log path is too long");
        return 1;
    }
    /* Every byte typed goes to the process as it is. */
    struct termios raw;
    if (tcgetattr(STDIN_FILENO, &raw) == 0) {
        cfmakeraw(&raw);
        (void)tcsetattr(STDIN_FILENO, TCSANOW, &raw);
    }
    if (pipe(g_sig) != 0) return 1;
    (void)fcntl(g_sig[0], F_SETFL, O_NONBLOCK), (void)fcntl(g_sig[1], F_SETFL, O_NONBLOCK);
    signal(SIGPIPE, SIG_IGN);
    struct sigaction sa = {.sa_handler = on_signal};
    sigemptyset(&sa.sa_mask);
    int sigs[] = {SIGWINCH, SIGTERM, SIGHUP, SIGINT, SIGQUIT};
    for (size_t i = 0; i < sizeof(sigs) / sizeof(*sigs); i++) sigaction(sigs[i], &sa, NULL);
    r.t.pid = -1, r.t.in = r.t.out = r.t.err = -1;
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd < 0 || read(fd, &r.token, sizeof(r.token)) != (ssize_t)sizeof(r.token))
        r.token = (uint64_t)getpid() << 32 ^ (uint64_t)mono_ms() ^ (uint64_t)time(NULL) << 20;
    if (fd >= 0) close(fd);
    return run(&r);
}
