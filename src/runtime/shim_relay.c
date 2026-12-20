#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "remote_internal.h"
#include "shim_relay.h"

/* runtime/shim_relay.c - backmux remote relay [--fresh] [--env-names
 * A,B] NAME -- COMMAND...: the program of the broker of a process on a
 * remote machine (shim_relay.h). It reaches the machine over its command,
 * starts the shim there (copying it first when the machine has none), and
 * asks it to start the process unless it runs there already. Its
 * terminal's input goes to the process; the spool log comes back and is
 * applied here. After a lost connection it connects again, and the shim
 * sends the log from the last byte acknowledged. Input is kept until the
 * shim acknowledges it, up to INPUT_HELD bytes, and is sent again after a
 * reconnection: input sent into a connection as it was lost, or while it
 * was down, still arrives.
 *
 * The shim is the truth about the process. The relay exits with the exit
 * status the shim reports, and with no other: when it cannot learn one, it
 * dies by SIGKILL, which the broker stamps on the record as Lost. Its place
 * in the log is kept beside the recording (NAME.place), so a relay started
 * later goes on with the process where this one stopped. --fresh (restart)
 * ends a process that still runs there first.
 *
 * The broker passes on backmux end as SIGUSR1 (SIGHUP there) or SIGTERM,
 * and backmux kill as SIGUSR2 (SIGKILL there). A SIGHUP here means the
 * terminal here is gone: the process there runs on. */

#define ACK_BYTES (1u << 20)
#define ACK_MS 1000 /* each acknowledgment makes the recording durable first */
#define PING_MS 15000
#define SILENT_MS 45000 /* no frame for this long: the connection is gone */
#define RETRY_MAX_MS 10000
#define FIRST_TRIES 3   /* a machine never reached this many times: nothing starts */
/* Ended (SIGHUP or SIGTERM): the process there gets the signal, then
 * SIGKILL after KILL_AFTER_MS. */
#define KILL_AFTER_MS 5000
#define INPUT_HELD (1u << 20)
#define INPUT_FRAME (64u * 1024)

static int message_fd = STDOUT_FILENO;
static int g_sig[2] = {-1, -1};

static void on_signal(int sig) {
    int saved = errno;
    unsigned char s = (unsigned char)sig;
    (void)!write(g_sig[1], &s, 1);
    errno = saved;
}

struct relay {
    char **transport;
    const char *id, *machine;
    int argc;
    char **argv;
    struct shim_apply a;
    struct transport t;
    struct remote_link link;
    struct shim_oauth oauth;
    bool up, sync_warned, input_warned, gap_warned, reconnecting;
    bool reached;  /* the shim answered a hello */
    bool attached; /* to this run of the process there: a hello no longer asks to start it */
    bool collect;  /* the run there is an earlier one: applied to its end, then the process starts */
    bool again;    /* connect again at once */
    bool hung_up;  /* the terminal here closed */
    unsigned char *held; /* input the shim has not acknowledged, from held_at */
    size_t held_len, held_cap;
    uint64_t held_at;
    int tries, backoff_ms;
    int64_t retry_at, rx_ms, ping_ms, ack_ms;
    uint64_t acked;
    uint64_t session; /* this relay's, in every hello (backmux/link.h) */
    uint64_t began;   /* the run there when this relay started (.place), 0 if none */
    int ending;  /* the signal the process was ended with here */
    bool killed; /* SIGKILL went after it */
    int kills;   /* SIGKILL was asked for this many times (backmux kill, or backmux end after 5 s) */
    bool told;   /* that the machine cannot be reached, while it is ending */
    int64_t end_by;
    char why[400];
};

/* A message on the terminal: it is the person's only view of the process. */
static void say(const char *fmt, const char *arg) {
    char msg[600];
    int n = snprintf(msg, sizeof(msg), "\r\nbackmux: ");
    n += snprintf(msg + n, sizeof(msg) - (size_t)n, fmt, arg);
    if (n > 0 && (size_t)n < sizeof(msg) - 2) msg[n++] = '\r', msg[n++] = '\n';
    (void)backmux_write_all(message_fd, msg, (size_t)n < sizeof(msg) ? (size_t)n : sizeof(msg));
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
    unsigned char *b = NULL, head[SHIM_HELLO_HEAD];
    size_t len = 0, cap = 0;
    head[0] = SHIM_PROTOCOL;
    remote_put_u64(head + 1, r->session);
    remote_put_u64(head + 9, r->a.durable_run);
    remote_put_u64(head + 17, r->a.durable);
    bool ok = put(&b, &len, &cap, head, sizeof(head)) && put(&b, &len, &cap, r->id, strlen(r->id) + 1);
    if (ok && !r->attached && !r->collect) {
        struct winsize ws = {.ws_col = 80, .ws_row = 24};
        unsigned char size[12];
        if (ioctl(STDIN_FILENO, TIOCGWINSZ, &ws) != 0 || !ws.ws_col || !ws.ws_row) ws.ws_col = 80, ws.ws_row = 24;
        /* A zero window requests a byte stream without a PTY. */
        if (r->a.stream) ws.ws_col = ws.ws_row = 0;
        remote_put_u16(size, ws.ws_col), remote_put_u16(size + 2, ws.ws_row);
        remote_put_u64(size + 4, r->a.not_before_ns);
        ok = put(&b, &len, &cap, size, sizeof(size));
        for (char **e = environ; !r->a.stream && ok && e && *e; e++)
            if (passed(*e)) ok = put(&b, &len, &cap, *e, strlen(*e) + 1);
        ok = ok && put(&b, &len, &cap, "", 1);
        for (int i = 0; ok && i < r->argc; i++) ok = put(&b, &len, &cap, r->argv[i], strlen(r->argv[i]) + 1);
    }
    int rc = ok ? remote_link_send(&r->link, SHIM_HELLO, 0, b, len, NULL, 0) : -1;
    free(b);
    return rc;
}

static void disconnect(struct relay *r) {
    shim_oauth_on_disconnect(&r->oauth);
    if (r->up) remote_link_free(&r->link);
    transport_stop(&r->t);
    r->up = false;
    shim_apply_reconnect(&r->a);
    r->reconnecting = r->attached;
    r->acked = r->a.durable;
    r->retry_at = backmux_monotonic_ms() + r->backoff_ms;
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
        int got = transport_preamble(&r->t, r->why, sizeof(r->why), os, arch);
        if (got == 1) {
            remote_link_init(&r->link, r->t.out, r->t.in);
            r->up = true;
            if (hello(r) != 0) break;
            window(r);
            send_input(r, r->held_at, r->held, r->held_len);
            if (r->ending) send_signal(r, r->killed ? SIGKILL : r->ending);
            if (r->ending && !r->killed) r->end_by = backmux_monotonic_ms() + KILL_AFTER_MS; /* from when it can arrive */
            r->rx_ms = r->ping_ms = r->ack_ms = backmux_monotonic_ms();
            r->tries = 0;
            r->backoff_ms = 1000;
            r->told = false;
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

/* A failed checkpoint must not enqueue an ACK, even at exit. */
int shim_relay_checkpoint(struct shim_apply *a, struct remote_link *ack) {
    if (shim_apply_keep_place(a) != 0) return -1;
    if (!ack) return 0;
    unsigned char at[8];
    remote_put_u64(at, a->durable);
    return remote_link_send(ack, SHIM_ACK, 0, at, sizeof(at), NULL, 0) == 0 ? 0 : 1;
}

static bool checkpoint(struct relay *r, bool acknowledge) {
    if (r->a.held_len) return false;
    int rc = shim_relay_checkpoint(&r->a, acknowledge && r->up ? &r->link : NULL);
    if (rc >= 0) {
        r->sync_warned = false;
        if (rc > 0) r->link.closed = true;
        return rc == 0;
    }
    if (!r->sync_warned) say("Cannot sync history. Withholding the acknowledgment to %s.", r->machine);
    r->sync_warned = true;
    return false;
}

/* Keep the exit checkpoint until the holder closes the connection. */
static void last_ack(struct relay *r) {
    if (!checkpoint(r, true) || !r->up) return;
    int64_t until = backmux_monotonic_ms() + 3000, left;
    while (remote_link_queued(&r->link) && remote_link_flush(&r->link) == 0 && remote_link_queued(&r->link) &&
           (left = until - backmux_monotonic_ms()) > 0) {
        struct pollfd p = {.fd = r->t.in, .events = POLLOUT};
        int ready = poll(&p, 1, (int)left);
        if (ready == 0 || (ready < 0 && errno != EINTR)) break;
    }
    if (remote_link_queued(&r->link)) return;
    for (struct pollfd p = {.fd = r->t.out, .events = POLLIN}; (left = until - backmux_monotonic_ms()) > 0;) {
        int ready = poll(&p, 1, (int)left);
        if (ready == 0 || (ready < 0 && errno != EINTR)) break;
        if (ready < 0) continue;
        char buf[4096];
        ssize_t n = read(r->t.out, buf, sizeof(buf));
        if (n == 0) { shim_apply_drop_place(&r->a); break; }
        if (n < 0 && errno != EAGAIN && errno != EINTR) break;
    }
}

static int finish(struct relay *r) {
    shim_oauth_destroy(&r->oauth);
    last_ack(r);
    if (r->up) remote_link_free(&r->link), r->up = false;
    transport_stop(&r->t);
    shim_apply_close(&r->a);
    return exit_code(r->a.status);
}

/* No exit status can be learned: the broker stamps the record Lost. keep:
 * the process there may run on, and a later relay goes on with it. */
static _Noreturn void lost(struct relay *r, const char *fmt, bool keep) {
    if (fmt) say(fmt, r->machine);
    if (keep) {
        if (!r->sync_warned && !r->a.why[0]) (void)checkpoint(r, false);
    }
    else shim_apply_drop_place(&r->a);
    transport_stop(&r->t);
    (void)kill(getpid(), SIGKILL);
    _exit(1);
}

/* The earlier run's end is applied (--fresh, or a run found ended): the
 * process starts now. */
static void collected(struct relay *r) {
    char status[64];
    snprintf(status, sizeof(status), "%d", exit_code(r->a.status));
    say("the earlier process there ended with exit status %s", status);
    last_ack(r);
    if (r->sync_warned) lost(r, NULL, true);
    r->a.exited = false;
    r->collect = r->attached = false;
    r->ending = r->kills = 0, r->killed = false;
    disconnect(r);
    r->retry_at = backmux_monotonic_ms(), r->backoff_ms = 1000;
}

static void end_there(struct relay *r, int sig) {
    if (!r->ending) r->ending = sig, r->end_by = backmux_monotonic_ms() + KILL_AFTER_MS;
    if (!r->up) r->retry_at = backmux_monotonic_ms(); /* try the machine now */
    send_signal(r, sig);
}

/* The holder's answer to a hello (backmux/link.h). */
static void state(struct relay *r, const unsigned char *p) {
    uint64_t run = remote_get_u64(p);
    unsigned flags = p[16];
    r->reached = true;
    if (!run && r->collect) { /* nothing runs there to end first */
        r->collect = false, r->again = true, r->link.closed = true;
        return;
    }
    if (!run) lost(r, "the process on %s is gone: the machine restarted, or the shim's holder there was stopped; how it ended is not known", false);
    if (r->a.stream && r->attached && run != r->a.run)
        lost(r, "the stream on %s belongs to a different execution", false);
    shim_apply_state(&r->a, run, remote_get_u64(p + 8), flags & SHIM_STATE_ENDED);
    if (r->a.durable_run != run) r->acked = 0;
    r->reconnecting = false;
    if (r->attached) return;
    if (flags & SHIM_STATE_LOST) say("the process that ran on %s before ended with its holder; it was started again", r->machine);
    if (r->collect) {
        if (!(flags & SHIM_STATE_ENDED)) end_there(r, SIGHUP);
    } else if (!r->a.stream && (flags & SHIM_STATE_ENDED) && !(flags & SHIM_STATE_STARTED)) {
        r->collect = true; /* its end comes first; then the process starts */
    } else {
        r->attached = true;
        /* Another run was started by this relay's own hello, whose answer
         * the connection lost: no reconnect to tell of. */
        if (!(flags & SHIM_STATE_STARTED) && run == r->began)
            say("reconnected to the process on %s: it was still running", r->machine);
    }
}

static void frame(struct relay *r, const struct remote_frame *f) {
    r->rx_ms = backmux_monotonic_ms();
    if (f->type == SHIM_STATE && f->len >= 17) {
        state(r, f->payload);
    } else if (f->type == SHIM_LOG && f->len >= 8) {
        if (shim_apply_log(&r->a, remote_get_u64(f->payload), f->payload + 8, f->len - 8) != 0) {
            say("%s", r->a.why);
            if (r->attached) lost(r, NULL, true);
            _exit(1);
        }
        if (r->a.gap && !r->gap_warned) {
            say("Line history from %s is incomplete after relay replacement.", r->machine);
            r->gap_warned = true;
        }
    } else if (f->type == SHIM_INPUT_ACK && f->len >= 8) {
        uint64_t to = remote_get_u64(f->payload);
        if (to > r->held_at && to <= r->held_at + r->held_len) {
            size_t done = (size_t)(to - r->held_at);
            memmove(r->held, r->held + done, r->held_len - done);
            r->held_len -= done, r->held_at = to;
            if (!r->held_len) r->input_warned = false;
        }
    } else if (f->type == SHIM_GONE) {
        char why[300];
        snprintf(why, sizeof(why), "%.*s", (int)(f->len < 299 ? f->len : 299), (const char *)f->payload);
        say("%s", why);
        if (r->attached) lost(r, NULL, true);
        _exit(1);
    } else if (f->type == SHIM_TCP_OPEN || f->type == SHIM_TCP_DATA || f->type == SHIM_TCP_CLOSE) {
        shim_oauth_on_tcp(&r->oauth, &r->link, f);
    }
}

static void input(struct relay *r) {
    char buf[16384];
    size_t room = INPUT_HELD - r->held_len;
    ssize_t n = read(STDIN_FILENO, buf, r->a.stream && room < sizeof(buf) ? room : sizeof(buf));
    if (n > 0) {
        uint64_t at = r->held_at + r->held_len;
        if (!r->ending && r->held_len + (size_t)n <= INPUT_HELD &&
            put(&r->held, &r->held_len, &r->held_cap, buf, (size_t)n)) {
            if (r->reconnecting) {
                say("Reconnecting to %s. Input queued up to 1 MiB.", r->machine);
                r->reconnecting = false;
            }
            send_input(r, at, (unsigned char *)buf, (size_t)n);
        } else if (r->a.stream) {
            if (!r->ending) lost(r, "cannot queue stream input for %s", true);
        } else if (!r->input_warned) {
            say("Input dropped. The queue for %s is unavailable or full.", r->machine);
            r->input_warned = true;
        }
    }
    if (n == 0 || (n < 0 && errno != EINTR && errno != EAGAIN)) {
        r->hung_up = true;
        if (r->a.stream && !r->ending) end_there(r, SIGTERM);
    }
}

static void signals(struct relay *r) {
    unsigned char s[16];
    ssize_t n = read(g_sig[0], s, sizeof(s));
    for (ssize_t i = 0; i < n; i++) {
        switch (s[i]) {
        case SIGWINCH: window(r); break;
        case SIGUSR1: end_there(r, SIGHUP); break;
        case SIGTERM: end_there(r, SIGTERM); break;
        case SIGUSR2: /* asked again while the machine cannot be reached: stop waiting */
            if (++r->kills > 1 && !r->up)
                lost(r, "the kill has not reached %s; this machine stops waiting, and the process there may still be running", true);
            end_there(r, SIGKILL);
            r->killed = true;
            break;
        case SIGHUP: lost(r, NULL, true); /* the terminal here is gone */
        default: send_signal(r, s[i]); break; /* SIGINT, SIGQUIT */
        }
    }
}

/* Acknowledges what is applied, at most every ACK_MS or ACK_BYTES, and
 * asks for an answer when the connection has been quiet. */
static void timers(struct relay *r) {
    int64_t now = backmux_monotonic_ms();
    if (r->a.applied > r->acked && ((!r->sync_warned && r->a.applied - r->acked >= ACK_BYTES) || now - r->ack_ms >= ACK_MS)) {
        r->ack_ms = now;
        if (checkpoint(r, true)) r->acked = r->a.durable;
    } else if (r->a.output_pending && !r->sync_warned) {
        /* A replacement relay needs the output position before the next
         * batched acknowledgment can release the remote spool. */
        (void)checkpoint(r, false);
    }
    if (now - r->ping_ms >= PING_MS) {
        (void)remote_link_send(&r->link, SHIM_PING, 0, NULL, 0, NULL, 0);
        r->ping_ms = now;
    }
    if (now - r->rx_ms >= SILENT_MS) r->link.closed = true;
    shim_oauth_tick(&r->oauth, r->up ? &r->link : NULL);
}

static int run(struct relay *r) {
    r->backoff_ms = 1000;
    connect_once(r);
    for (;;) {
        if (r->a.exited && !r->collect) return finish(r);
        if (r->a.exited) collected(r);
        int64_t now = backmux_monotonic_ms();
        if (r->ending && !r->killed && r->up && now >= r->end_by) send_signal(r, SIGKILL), r->killed = true;
        if (r->ending && !r->up && !r->told) {
            say("%s cannot be reached now; the signal goes there when it can be", r->machine);
            r->told = true;
        }
        if (!r->up && !r->reached && r->tries >= FIRST_TRIES) {
            const char *why = r->why[0] ? r->why : "the machine cannot be reached";
            /* A place kept: a process may run there still. */
            if (r->a.run) say("%s", why), lost(r, NULL, true);
            say("%s", why);
            return 1;
        }
        if (!r->up && now >= r->retry_at) {
            connect_once(r);
            continue;
        }
        int64_t wait = r->up ? r->ping_ms + PING_MS - now : r->retry_at - now;
        if (r->up) {
            int64_t sil = r->rx_ms + SILENT_MS - now, oa = shim_oauth_next_ms(&r->oauth);
            if (sil < wait) wait = sil;
            if (r->a.applied > r->acked && r->ack_ms + ACK_MS - now < wait) wait = r->ack_ms + ACK_MS - now;
            if (r->ending && !r->killed && r->end_by - now < wait) wait = r->end_by - now;
            if (oa >= 0 && oa < wait) wait = oa;
        }
        int timeout = wait <= 0 ? 0 : (wait > INT_MAX ? INT_MAX : (int)wait);
        bool pause = r->a.stream && r->held_len == INPUT_HELD;
        struct pollfd p[5] = {{.fd = r->hung_up || pause ? -1 : STDIN_FILENO, .events = POLLIN}, {.fd = g_sig[0], .events = POLLIN},
                              {.fd = r->up ? r->t.out : -1, .events = POLLIN},
                              {.fd = r->up && remote_link_queued(&r->link) ? r->t.in : -1, .events = POLLOUT},
                              {.fd = r->up ? shim_oauth_wake_fd(&r->oauth) : -1, .events = POLLIN}};
        if (poll(p, 5, timeout) < 0 && errno != EINTR) return 1;
        if (p[1].revents & POLLIN) signals(r);
        if (p[0].revents & (POLLIN | POLLHUP | POLLERR)) input(r);
        if (!r->up) continue;
        if (p[4].revents & POLLIN) shim_oauth_drain(&r->oauth, &r->link);
        if (p[2].revents & (POLLIN | POLLHUP | POLLERR)) {
            remote_link_read(&r->link);
            struct remote_frame f;
            while (remote_link_next(&r->link, &f)) frame(r, &f);
        }
        if (r->a.exited) continue;
        timers(r);
        if (remote_link_flush(&r->link) != 0 || r->link.closed) {
            disconnect(r);
            if (r->again) r->again = false, r->retry_at = backmux_monotonic_ms(), r->backoff_ms = 1000;
        } else if (remote_link_queued(&r->link) < SHIM_OAUTH_QUEUE_MAX) {
            shim_oauth_drain(&r->oauth, &r->link);
        }
    }
}

int backmux_remote_relay(const struct backmux_store *store, int argc, char **argv) {
    char log_path[BACKMUX_PATH_MAX], home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf)), *id = getenv("BACKMUX_ID");
    struct backmux_remote machine;
    static struct relay r;
    for (;;) {
        if (argc >= 2 && !strcmp(argv[0], "--stream")) {
            r.a.stream = true;
            message_fd = STDERR_FILENO;
            id = argv[1];
            argc -= 2, argv += 2;
        } else if (argc >= 1 && !strcmp(argv[0], "--fresh")) r.collect = true, argc--, argv++;
        else if (argc >= 2 && !strcmp(argv[0], "--env-names")) g_env_names = argv[1], argc -= 2, argv += 2;
        else break;
    }
    /* The command line's parser takes the -- that keeps the command's
     * options from being read as backmux's. */
    int skip = argc >= 2 && !strcmp(argv[1], "--") ? 2 : 1;
    if (argc <= skip || !id || !*id) {
        fprintf(stderr, "backmux: remote relay is run by a broker for a process on a remote machine\n");
        return BACKMUX_EXIT_USAGE;
    }
    int tn = 0;
    char now[ALIAS_MAX_LEN + 1]; /* a broker that started before backmux remote rename says the old name */
    bool found = home && (backmux_remote_find(home, argv[0], &machine) == 0 ||
                          (backmux_link_renamed(store, argv[0], now, sizeof(now)) && backmux_remote_find(home, now, &machine) == 0));
    char *ssh[] = {"ssh", "-T", "--", argv[0], NULL};
    if (!found && r.a.stream && *argv[0] && argv[0][0] != '-') {
        r.transport = ssh;
    } else if (!found || backmux_split_words(machine.command, &r.transport, &tn) != 0 || !tn) {
        say("no remote machine is named %s", argv[0]);
        return 1;
    }
    r.id = id, r.machine = found ? machine.name : argv[0], r.argc = argc - skip, r.argv = argv + skip;
    if (r.a.stream) {
        r.a.out = STDOUT_FILENO;
        r.a.run_file_fd = -1;
    } else if (backmux_checked_snprintf(log_path, sizeof(log_path), "%s/%s.log", store->log_dir, id) != 0 ||
        shim_apply_open(&r.a, log_path, STDOUT_FILENO) != 0) {
        say("%s", r.a.why[0] ? r.a.why : "the process's log path is too long");
        return 1;
    }
    r.began = r.a.run;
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
    int sigs[] = {SIGWINCH, SIGTERM, SIGHUP, SIGINT, SIGQUIT, SIGUSR1, SIGUSR2};
    for (size_t i = 0; i < sizeof(sigs) / sizeof(*sigs); i++) sigaction(sigs[i], &sa, NULL);
    r.t.pid = -1, r.t.in = r.t.out = r.t.err = -1;
    shim_oauth_init(&r.oauth);
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd < 0 || read(fd, &r.session, sizeof(r.session)) != (ssize_t)sizeof(r.session))
        r.session = (uint64_t)getpid() << 32 ^ (uint64_t)backmux_monotonic_ms() ^ (uint64_t)time(NULL) << 20;
    if (fd >= 0) close(fd);
    return run(&r);
}
