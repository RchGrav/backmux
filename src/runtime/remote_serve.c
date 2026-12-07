#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/runtime_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* runtime/remote_serve.c - backmux remote serve: the remote side of a
 * process started with --host, on the transport's stdin and stdout. It
 * starts the process with this build's own launcher, in a store of its own
 * beside the build (~/.cache/backmux/remote/<build>/state), so the broker
 * runs and records there as it does on any machine; carries each channel
 * to the broker's console socket; and sends the process's files as they
 * grow. A lost transport ends serve and nothing else: the process and its
 * files stay until a relay resumes, and are removed once a relay has every
 * byte of the ended process (REMOTE_DONE_ACK). */

#define SERVE_CHANNELS 32
#define SERVE_SCAN_MS 50
#define SERVE_HIGH (1u << 20) /* queued bytes past which nothing more is read */
#define SERVE_BUDGET (256u * 1024u)

struct channel {
    uint32_t id;
    int fd; /* -1: free */
    unsigned char *pending;
    size_t plen;
};

struct serve {
    struct remote_link link;
    char self[BACKMUX_PATH_MAX], state[BACKMUX_PATH_MAX];
    struct backmux_store store;
    char id[ID_STR_LEN], sock[BACKMUX_PATH_MAX];
    bool have_run, ended, done_sent;
    struct mirror_out mirror;
    struct channel ch[SERVE_CHANNELS];
    int64_t next_scan, next_look;
};

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static void fail(struct serve *s, const char *why) {
    (void)remote_link_send(&s->link, REMOTE_FAILED, 0, why, strlen(why), NULL, 0);
}

/* Runs this build with args, its store being serve's; the first line it
 * prints goes to out, and what it says on stderr to why. Its exit code. */
static int run_self(struct serve *s, char *const args[], char *out, size_t on, char *why, size_t wn) {
    int o[2], e[2];
    if (pipe(o) != 0) return -1;
    if (pipe(e) != 0) {
        close(o[0]), close(o[1]);
        return -1;
    }
    pid_t pid = fork();
    if (pid == 0) {
        int nul = open("/dev/null", O_RDONLY);
        dup2(nul, 0), dup2(o[1], 1), dup2(e[1], 2);
        for (int fd = 3; fd < 1024; fd++) close(fd);
        setenv("BACKMUX_STATE_DIR", s->state, 1);
        unsetenv("BACKMUX_ID"), unsetenv("BACKMUX_NAME"), unsetenv("BACKMUX_PARENT");
        execv(s->self, args);
        _exit(127);
    }
    close(o[1]), close(e[1]);
    if (out) out[0] = '\0';
    if (why) why[0] = '\0';
    char buf[4096];
    size_t olen = 0, elen = 0;
    for (int open_fds = 2; open_fds > 0;) {
        struct pollfd p[2] = {{.fd = o[0], .events = POLLIN}, {.fd = e[0], .events = POLLIN}};
        if (poll(p, 2, -1) < 0 && errno != EINTR) break;
        for (int k = 0; k < 2; k++) {
            if (p[k].fd < 0 || !(p[k].revents & (POLLIN | POLLHUP | POLLERR))) continue;
            ssize_t n = read(p[k].fd, buf, sizeof(buf));
            if (n <= 0) {
                close(k ? e[0] : o[0]);
                *(k ? &e[0] : &o[0]) = -1;
                open_fds--;
                continue;
            }
            char *dst = k ? why : out;
            size_t cap = k ? wn : on, *len = k ? &elen : &olen;
            if (dst && *len + 1 < cap) {
                size_t take = (size_t)n < cap - 1 - *len ? (size_t)n : cap - 1 - *len;
                memcpy(dst + *len, buf, take);
                *len += take;
                dst[*len] = '\0';
            }
        }
        if (o[0] < 0 && e[0] < 0) break;
    }
    int st = 0;
    while (waitpid(pid, &st, 0) < 0 && errno == EINTR) continue;
    if (out) out[strcspn(out, "\n")] = '\0';
    if (why) {
        size_t n = strlen(why);
        while (n && (why[n - 1] == '\n' || why[n - 1] == '\r')) why[--n] = '\0';
    }
    return WIFEXITED(st) ? WEXITSTATUS(st) : 128;
}

static bool load_run(struct serve *s, struct backmux_run_record *r) {
    char path[BACKMUX_PATH_MAX];
    return backmux_load_record_by_id(s->store.record_dir, s->id, r, path, sizeof(path)) == 0;
}

static void started(struct serve *s) {
    struct backmux_run_record r;
    if (!load_run(s, &r)) {
        fail(s, "the process record is gone");
        return;
    }
    snprintf(s->sock, sizeof(s->sock), "%s", r.has_console ? r.console_sock : "");
    char pid[24];
    int n = snprintf(pid, sizeof(pid), "%ld", (long)r.pid);
    backmux_free_run_record(&r);
    s->have_run = true;
    (void)remote_link_send(&s->link, REMOTE_STARTED, 0, s->id, strlen(s->id) + 1, pid, (size_t)n + 1);
}

/* REMOTE_LAUNCH: u16 cols, u16 rows, name NUL, argv words NUL-ended. The
 * word $SHELL alone is the account's login shell. */
static void launch(struct serve *s, const unsigned char *p, size_t len) {
    if (s->have_run || len < 5) return fail(s, "a process was already started here");
    char cols[8], rows[8], *args[96];
    snprintf(cols, sizeof(cols), "%u", (unsigned)(p[0] << 8 | p[1]));
    snprintf(rows, sizeof(rows), "%u", (unsigned)(p[2] << 8 | p[3]));
    const char *at = (const char *)p + 4, *end = (const char *)p + len;
    const char *name = at;
    at += strnlen(at, (size_t)(end - at)) + 1;
    int n = 0;
    args[n++] = s->self, args[n++] = "-dt", args[n++] = "--size", args[n++] = cols, args[n++] = rows;
    if (*name) args[n++] = "--name", args[n++] = (char *)name;
    args[n++] = "--";
    int first = n;
    while (at < end && n < 94) {
        args[n++] = (char *)at;
        at += strnlen(at, (size_t)(end - at)) + 1;
    }
    char shell[BACKMUX_PATH_MAX];
    if (n == first + 1 && !strcmp(args[first], "$SHELL")) {
        const char *sh = getenv("SHELL");
        snprintf(shell, sizeof(shell), "%s", sh && sh[0] == '/' && access(sh, X_OK) == 0 ? sh : "/bin/sh");
        args[first] = shell, args[n++] = "-l";
    }
    if (n == first) return fail(s, "no program to run");
    args[n] = NULL;
    char id[96], why[512];
    int rc = run_self(s, args, id, sizeof(id), why, sizeof(why));
    if (rc != 0 || !backmux_valid_id(id)) return fail(s, why[0] ? why : "the launch failed");
    snprintf(s->id, sizeof(s->id), "%s", id);
    mirror_out_init(&s->mirror, s->store.log_dir, s->id);
    started(s);
}

static void resume(struct serve *s, const unsigned char *p, size_t len) {
    const unsigned char *nul = memchr(p, '\0', len);
    if (s->have_run || !nul || !backmux_valid_id((const char *)p)) return fail(s, "nothing to resume");
    snprintf(s->id, sizeof(s->id), "%s", (const char *)p);
    struct backmux_run_record r;
    if (!load_run(s, &r)) return fail(s, "the process and its files are gone from that machine");
    backmux_free_run_record(&r);
    mirror_out_init(&s->mirror, s->store.log_dir, s->id);
    mirror_out_resume(&s->mirror, nul + 1, len - (size_t)(nul + 1 - p));
    started(s);
}

static struct channel *channel_of(struct serve *s, uint32_t id) {
    for (int i = 0; i < SERVE_CHANNELS; i++)
        if (s->ch[i].fd >= 0 && s->ch[i].id == id) return &s->ch[i];
    return NULL;
}

static void close_channel(struct serve *s, struct channel *c, bool tell) {
    if (tell) (void)remote_link_send(&s->link, REMOTE_CLOSE, c->id, NULL, 0, NULL, 0);
    close(c->fd);
    free(c->pending);
    memset(c, 0, sizeof(*c));
    c->fd = -1;
}

static void open_channel(struct serve *s, uint32_t id) {
    int fd = s->sock[0] && !s->ended ? backmux_connect_console_socket(s->sock) : -1;
    struct channel *c = NULL;
    for (int i = 0; i < SERVE_CHANNELS && !c; i++)
        if (s->ch[i].fd < 0) c = &s->ch[i];
    if (fd < 0 || !c) {
        if (fd >= 0) close(fd);
        (void)remote_link_send(&s->link, REMOTE_CLOSE, id, NULL, 0, NULL, 0);
        return;
    }
    (void)fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
    c->id = id, c->fd = fd;
}

static void channel_write(struct serve *s, struct channel *c, const unsigned char *p, size_t n) {
    if (!c->plen) {
        ssize_t w = write(c->fd, p, n);
        if (w < 0 && errno != EAGAIN && errno != EINTR) return close_channel(s, c, true);
        if (w > 0) p += w, n -= (size_t)w;
    }
    if (!n) return;
    unsigned char *grown = realloc(c->pending, c->plen + n);
    if (!grown) return close_channel(s, c, true);
    memcpy(grown + c->plen, p, n);
    c->pending = grown, c->plen += n;
}

/* Every byte of the ended process is with the relay: its record and files go. */
static void remove_run(struct serve *s) {
    char *args[] = {s->self, "delete", s->id, NULL};
    (void)run_self(s, args, NULL, 0, NULL, 0);
}

static void end_run(struct serve *s) {
    if (!s->have_run || s->ended) return;
    pid_t pid = fork();
    if (pid == 0) {
        if (fork() == 0) { /* not waited for: end takes up to its grace period */
            char *args[] = {s->self, "end", s->id, NULL};
            int nul = open("/dev/null", O_RDWR);
            dup2(nul, 0), dup2(nul, 1), dup2(nul, 2);
            setenv("BACKMUX_STATE_DIR", s->state, 1);
            execv(s->self, args);
        }
        _exit(0);
    }
    while (pid > 0 && waitpid(pid, NULL, 0) < 0 && errno == EINTR) continue;
}

/* The process ended: once every file is sent, its exit status, then DONE. */
static void look(struct serve *s) {
    if (!s->have_run || s->ended) return;
    struct backmux_run_record r;
    if (!load_run(s, &r)) return;
    char boot[128];
    bool over = backmux_eval_state(&r, backmux_boot_id_or_null(boot)) != STATE_RUNNING &&
                (r.has_exit_code || r.has_term_signal || r.has_ended_at);
    int status = r.has_term_signal ? r.term_signal & 0x7f : (r.has_exit_code ? r.exit_code : 255) << 8;
    backmux_free_run_record(&r);
    if (!over) return;
    s->ended = true;
    unsigned char st[4];
    remote_put_u32(st, (uint32_t)status);
    (void)remote_link_send(&s->link, REMOTE_EXIT, 0, st, 4, NULL, 0);
}

static void handle(struct serve *s, const struct remote_frame *f) {
    struct channel *c;
    switch (f->type) {
    case REMOTE_LAUNCH: launch(s, f->payload, f->len); break;
    case REMOTE_RESUME: resume(s, f->payload, f->len); break;
    case REMOTE_OPEN: open_channel(s, f->channel); break;
    case REMOTE_DATA:
        if ((c = channel_of(s, f->channel))) channel_write(s, c, f->payload, f->len);
        break;
    case REMOTE_CLOSE:
        if ((c = channel_of(s, f->channel))) close_channel(s, c, false);
        break;
    case REMOTE_END: end_run(s); break;
    case REMOTE_PING: (void)remote_link_send(&s->link, REMOTE_PONG, 0, NULL, 0, NULL, 0); break;
    case REMOTE_DONE_ACK:
        if (s->done_sent) {
            remove_run(s);
            s->link.closed = true;
        }
        break;
    default: break;
    }
}

static void pump_channels(struct serve *s, struct pollfd *p, const int *idx) {
    for (int i = 0; i < SERVE_CHANNELS; i++) {
        struct channel *c = &s->ch[i];
        if (c->fd < 0 || idx[i] < 0) continue;
        short re = p[idx[i]].revents;
        if ((re & POLLOUT) && c->plen) {
            ssize_t w = write(c->fd, c->pending, c->plen);
            if (w > 0) {
                memmove(c->pending, c->pending + w, c->plen - (size_t)w);
                c->plen -= (size_t)w;
            } else if (w < 0 && errno != EAGAIN && errno != EINTR) {
                close_channel(s, c, true);
                continue;
            }
        }
        if (re & (POLLIN | POLLHUP | POLLERR)) {
            unsigned char buf[32768];
            ssize_t n = read(c->fd, buf, sizeof(buf));
            if (n > 0) (void)remote_link_send(&s->link, REMOTE_DATA, c->id, buf, (size_t)n, NULL, 0);
            else if (n == 0 || (errno != EAGAIN && errno != EINTR)) close_channel(s, c, true);
        }
    }
}

int backmux_remote_serve(void) {
    static struct serve s;
    signal(SIGPIPE, SIG_IGN);
    for (int i = 0; i < SERVE_CHANNELS; i++) s.ch[i].fd = -1;
    if (backmux_resolve_self_executable_path("backmux", s.self, sizeof(s.self)) != 0) return 1;
    char *slash = strrchr(s.self, '/');
    if (!slash || backmux_checked_snprintf(s.state, sizeof(s.state), "%.*s/state", (int)(slash - s.self), s.self) != 0)
        return 1;
    setenv("BACKMUX_STATE_DIR", s.state, 1);
    if (backmux_ensure_user_store_for_current_user(&s.store) != 0) return 1;
    if (backmux_write_all(1, REMOTE_SERVE_BANNER, strlen(REMOTE_SERVE_BANNER)) != 0) return 1;
    (void)fcntl(0, F_SETFL, fcntl(0, F_GETFL) | O_NONBLOCK);
    (void)fcntl(1, F_SETFL, fcntl(1, F_GETFL) | O_NONBLOCK);
    remote_link_init(&s.link, 0, 1);
    while (!s.link.closed) {
        struct pollfd p[2 + SERVE_CHANNELS];
        int idx[SERVE_CHANNELS], np = 0;
        bool room = remote_link_queued(&s.link) < SERVE_HIGH;
        p[np++] = (struct pollfd){.fd = 0, .events = POLLIN};
        p[np++] = (struct pollfd){.fd = 1, .events = remote_link_queued(&s.link) ? POLLOUT : 0};
        for (int i = 0; i < SERVE_CHANNELS; i++) {
            idx[i] = -1;
            if (s.ch[i].fd < 0) continue;
            idx[i] = np;
            p[np++] = (struct pollfd){.fd = s.ch[i].fd, .events = (short)((room ? POLLIN : 0) | (s.ch[i].plen ? POLLOUT : 0))};
        }
        int64_t now = mono_ms();
        int timeout = s.have_run ? (int)(s.next_scan > now ? s.next_scan - now : 0) : 1000;
        if (poll(p, (nfds_t)np, timeout) < 0 && errno != EINTR) break;
        if (p[0].revents & (POLLIN | POLLHUP | POLLERR)) remote_link_read(&s.link);
        struct remote_frame f;
        while (remote_link_next(&s.link, &f)) handle(&s, &f);
        pump_channels(&s, p, idx);
        now = mono_ms();
        if (s.have_run && now >= s.next_look) {
            look(&s);
            s.next_look = now + 250;
        }
        if (s.have_run && now >= s.next_scan) {
            s.next_scan = now + SERVE_SCAN_MS;
            if (remote_link_queued(&s.link) < SERVE_HIGH) {
                bool all = mirror_out_scan(&s.mirror, &s.link, SERVE_BUDGET);
                if (all && s.ended && !s.done_sent) {
                    (void)remote_link_send(&s.link, REMOTE_DONE, 0, NULL, 0, NULL, 0);
                    s.done_sent = true;
                }
            }
        }
        if (remote_link_flush(&s.link) != 0) break;
    }
    /* A lost transport leaves the process running, and its files here. */
    (void)fcntl(1, F_SETFL, fcntl(1, F_GETFL) & ~O_NONBLOCK);
    (void)remote_link_flush(&s.link);
    return 0;
}
