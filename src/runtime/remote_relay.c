#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "remote_relay.h"

/* runtime/remote_relay.c - the relay: the forked child of a --host launch,
 * standing where a broker stands for a process here. It serves the console
 * socket the process record names (remote_clients.c), reaches the machine
 * through its command line, starts the process there (REMOTE_LAUNCH) or
 * finds it again after a lost connection (REMOTE_RESUME), and writes the
 * copy of its files as they arrive. When the process ends and every byte
 * is here, it stamps the record with the exit status and ends. */

#define RELAY_PING_MS 15000
#define RELAY_SILENT_MS 45000 /* nothing heard for this long: the connection is lost */
#define RELAY_CONNECT_MS 60000
#define RELAY_RETRY_MAX_MS 10000
#define RELAY_RETRY_ASKED_MS 2000 /* a client asking during an outage: the soonest next try */
#define RELAY_HIGH (1u << 20)

static volatile sig_atomic_t g_end_asked;

static void ask_end(int sig) {
    (void)sig;
    g_end_asked = 1;
}

static void finish(struct relay *r, int status, const char *why) {
    if (r->transport_up) transport_stop(&r->t);
    r->transport_up = false;
    clients_finish(r, why);
    mirror_in_sync(&r->mirror);
    mirror_in_close(&r->mirror);
    unlink(r->launch->sock_path);
    for (int i = 0; i < 50; i++) { /* the launcher may still be writing the record */
        int rc = backmux_mark_run_finished(r->launch->store, r->launch->id, status, getpid());
        if (rc == 0 || rc == 1) break;
        struct timespec sl = {0, 100 * 1000000L};
        nanosleep(&sl, NULL);
    }
    _exit(0);
}

static void fail_launch(struct relay *r, const char *why) {
    clients_say(r, "\r\nbackmux: %s on %s: %s\r\n", r->started ? "lost the process" : "cannot start the process",
                r->launch->host, why);
    finish(r, 255 << 8, why);
}

static void connect_now(struct relay *r) {
    char script[2048];
    r->pren = r->errn = 0;
    r->linked = r->live = false;
    if (transport_serve_script(script, sizeof(script)) != 0 || transport_start(&r->t, r->launch->transport, script) != 0) {
        r->retry_at = relay_now() + 1000;
        return;
    }
    r->transport_up = true;
    r->connect_at = r->heard_at = relay_now();
    remote_link_init(&r->link, r->t.out, r->t.in);
}

/* The connection was lost: the process runs on there, and its files wait. */
static void lost(struct relay *r, const char *why) {
    bool was_live = r->live;
    if (r->transport_up) transport_stop(&r->t);
    remote_link_free(&r->link);
    r->transport_up = r->linked = r->live = false;
    clients_link_down(r);
    if (!r->started) return fail_launch(r, why);
    int wait = 1000 << (r->retries < 5 ? r->retries : 5);
    if (wait > RELAY_RETRY_MAX_MS) wait = RELAY_RETRY_MAX_MS;
    r->retries++;
    r->retry_at = relay_now() + wait;
    if (was_live) clients_say(r, "\r\n[backmux: lost the connection to %s; reconnecting]\r\n", r->launch->host);
}

static void say_started(struct relay *r) {
    const struct remote_launch *L = r->launch;
    if (r->started) {
        unsigned char *p;
        size_t n;
        if (mirror_in_resume(&r->mirror, r->remote_id, &p, &n) != 0) return lost(r, "out of memory");
        (void)remote_link_send(&r->link, REMOTE_RESUME, 0, p, n, NULL, 0);
        free(p);
        return;
    }
    size_t cap = 4 + strlen(L->name ? L->name : "") + 1, len = 0;
    for (int i = 0; i < L->argc; i++) cap += strlen(L->argv[i]) + 1;
    unsigned char *p = malloc(cap);
    if (!p) return lost(r, "out of memory");
    p[0] = (unsigned char)(L->cols >> 8), p[1] = (unsigned char)L->cols;
    p[2] = (unsigned char)(L->rows >> 8), p[3] = (unsigned char)L->rows;
    len = 4 + (size_t)sprintf((char *)p + 4, "%s", L->name ? L->name : "") + 1;
    for (int i = 0; i < L->argc; i++) len += (size_t)sprintf((char *)p + len, "%s", L->argv[i]) + 1;
    (void)remote_link_send(&r->link, REMOTE_LAUNCH, 0, p, len, NULL, 0);
    free(p);
}

/* Before the banner: what the login printed, and maybe the request for a
 * copy of this build, which is made at once (the relay waits for it). */
static void read_preamble(struct relay *r) {
    ssize_t n = read(r->t.out, r->pre + r->pren, sizeof(r->pre) - 1 - r->pren);
    if (n == 0 || (n < 0 && errno != EAGAIN && errno != EINTR)) {
        r->err[r->errn] = '\0';
        char why[300];
        snprintf(why, sizeof(why), "%s", r->errn ? r->err : "the connection closed");
        why[strcspn(why, "\n")] = '\0';
        return lost(r, why);
    }
    if (n < 0) return;
    r->pren += (size_t)n;
    r->pre[r->pren] = '\0';
    char *banner = strstr(r->pre, REMOTE_SERVE_BANNER);
    if (banner) {
        size_t skip = (size_t)(banner - r->pre) + strlen(REMOTE_SERVE_BANNER);
        r->linked = true;
        r->link.ilen = 0;
        if (r->pren > skip) { /* frames that came with the banner */
            r->link.icap = r->pren - skip;
            r->link.ibuf = malloc(r->link.icap);
            if (r->link.ibuf) memcpy(r->link.ibuf, r->pre + skip, r->pren - skip), r->link.ilen = r->pren - skip;
        }
        return say_started(r);
    }
    char *need = strstr(r->pre, REMOTE_NEED_PREFIX);
    if (need && strchr(need, '\n')) {
        char os[64] = "", arch[64] = "", why[300];
        if (sscanf(need + strlen(REMOTE_NEED_PREFIX), "%63s %63s", os, arch) != 2) return lost(r, "unexpected answer");
        transport_stop(&r->t);
        r->transport_up = false;
        clients_say(r, "Copying backmux to %s (%s, %s)...\r\n", r->launch->host, os, arch);
        if (transport_upload(r->launch->transport, os, arch, why, sizeof(why)) != 0) return fail_launch(r, why);
        return connect_now(r);
    }
    if (r->pren + 1 >= sizeof(r->pre)) memmove(r->pre, r->pre + r->pren / 2, r->pren - r->pren / 2), r->pren -= r->pren / 2;
}

static void read_errors(struct relay *r) {
    char buf[512];
    ssize_t n = read(r->t.err, buf, sizeof(buf));
    if (n <= 0) return;
    if (r->errn + (size_t)n >= sizeof(r->err)) r->errn = 0; /* the latest lines say why */
    memcpy(r->err + r->errn, buf, (size_t)n);
    r->errn += (size_t)n;
}

static void handle(struct relay *r, const struct remote_frame *f) {
    r->heard_at = relay_now();
    switch (f->type) {
    case REMOTE_STARTED: {
        const char *pid = memchr(f->payload, '\0', f->len);
        snprintf(r->remote_id, sizeof(r->remote_id), "%.*s", (int)strnlen((const char *)f->payload, f->len), f->payload);
        r->started = r->live = true;
        r->retries = 0;
        (void)pid;
        clients_link_up(r);
        if (r->ending) (void)remote_link_send(&r->link, REMOTE_END, 0, NULL, 0, NULL, 0);
        break;
    }
    case REMOTE_FAILED: {
        char why[400];
        snprintf(why, sizeof(why), "%.*s", (int)(f->len < 399 ? f->len : 399), f->payload);
        return fail_launch(r, why);
    }
    case REMOTE_DATA: clients_data(r, f->channel, f->payload, f->len); break;
    case REMOTE_CLOSE: clients_closed(r, f->channel); break;
    case REMOTE_FILE:
    case REMOTE_UNLINK:
        if (mirror_in_apply(&r->mirror, f) != 0) r->failed = true;
        break;
    case REMOTE_EXIT:
        if (f->len == 4) r->status = (int)remote_get_u32(f->payload);
        r->exited = true;
        break;
    case REMOTE_DONE:
        /* Every byte is here: once on disk, the remote copy may go. */
        if (mirror_in_sync(&r->mirror) == 0 && !r->failed)
            (void)remote_link_send(&r->link, REMOTE_DONE_ACK, 0, NULL, 0, NULL, 0);
        r->done = true;
        break;
    default: break;
    }
}

/* After DONE_ACK: the remote side removes its copy of the process and
 * closes the connection. It is stopped only if it has not within 10 s. */
static void await_close(struct relay *r) {
    int64_t until = relay_now() + 10000;
    while (r->transport_up && relay_now() < until) {
        if (remote_link_flush(&r->link) != 0) break;
        if (!remote_link_queued(&r->link) && r->t.in >= 0) {
            close(r->t.in);
            r->t.in = -1;
        }
        struct pollfd p = {.fd = r->t.out, .events = POLLIN};
        if (poll(&p, 1, 100) < 0 && errno != EINTR) break;
        char buf[4096];
        ssize_t n = p.revents ? read(r->t.out, buf, sizeof(buf)) : -1;
        if (n == 0 || (n < 0 && p.revents && errno != EAGAIN && errno != EINTR)) break;
    }
}

static void serve_loop(struct relay *r) {
    for (;;) {
        int64_t now = relay_now();
        if (g_end_asked && !r->ending) {
            r->ending = true;
            if (r->live) (void)remote_link_send(&r->link, REMOTE_END, 0, NULL, 0, NULL, 0);
        }
        if (!r->transport_up && now >= r->retry_at) connect_now(r);
        struct pollfd p[4 + RELAY_CLIENTS];
        int idx[RELAY_CLIENTS], np = 0, out_i = -1, err_i = -1;
        p[np++] = (struct pollfd){.fd = r->listener, .events = POLLIN};
        if (r->transport_up) {
            out_i = np;
            p[np++] = (struct pollfd){.fd = r->t.out, .events = POLLIN};
            err_i = np;
            p[np++] = (struct pollfd){.fd = r->t.err, .events = POLLIN};
            if (r->linked && remote_link_queued(&r->link)) p[np++] = (struct pollfd){.fd = r->t.in, .events = POLLOUT};
        }
        int first_client = np;
        np += clients_poll(r, p + np, idx, !r->linked || remote_link_queued(&r->link) < RELAY_HIGH);
        for (int i = 0; i < RELAY_CLIENTS; i++)
            if (idx[i] >= 0) idx[i] += first_client;
        int timeout = r->transport_up ? 1000 : (int)(r->retry_at > now ? r->retry_at - now : 0);
        if (!r->live && timeout > 250) timeout = 250; /* waiting requests expire on time */
        if (poll(p, (nfds_t)np, timeout) < 0 && errno != EINTR) _exit(1);
        if (p[0].revents & POLLIN) {
            clients_accept(r);
            /* Someone wants the process: try again now, not at the end of the backoff. */
            if (!r->transport_up && r->started && r->retry_at > now) {
                int64_t soonest = r->connect_at + RELAY_RETRY_ASKED_MS;
                r->retry_at = soonest > now ? soonest : now;
            }
        }
        if (err_i >= 0 && (p[err_i].revents & (POLLIN | POLLHUP))) read_errors(r);
        if (out_i >= 0 && r->transport_up && (p[out_i].revents & (POLLIN | POLLHUP | POLLERR))) {
            if (!r->linked) read_preamble(r);
            else remote_link_read(&r->link);
        }
        struct remote_frame f;
        while (r->linked && remote_link_next(&r->link, &f)) handle(r, &f);
        clients_pump(r, p, idx);
        now = relay_now();
        clients_expire(r, now);
        if (r->linked && now >= r->ping_at) {
            (void)remote_link_send(&r->link, REMOTE_PING, 0, NULL, 0, NULL, 0);
            r->ping_at = now + RELAY_PING_MS;
        }
        if (r->linked && remote_link_flush(&r->link) != 0) r->link.closed = true;
        if (r->done && r->exited) {
            await_close(r);
            finish(r, r->status, "the process has ended");
        }
        if (r->transport_up && r->linked && r->link.closed) lost(r, "the connection closed");
        else if (r->transport_up && now - r->heard_at > (r->linked ? RELAY_SILENT_MS : RELAY_CONNECT_MS))
            lost(r, r->linked ? "no answer from the machine" : "no answer while connecting");
    }
}

_Noreturn void backmux_remote_relay(const struct remote_launch *launch, int ready_fd) {
    static struct relay r;
    memset(&r, 0, sizeof(r));
    r.launch = launch;
    r.listener = r.fifo_writer = -1;
    clients_init(&r);
    signal(SIGPIPE, SIG_IGN);
    signal(SIGINT, SIG_IGN);
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = ask_end;
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGTERM, &sa, NULL);
    (void)sigaction(SIGHUP, &sa, NULL);
    mirror_in_init(&r.mirror, launch->store->log_dir, launch->id);
    r.listener = backmux_make_console_listener(launch->sock_path, &r.fifo_writer);
    char ok = r.listener >= 0 && r.fifo_writer < 0 ? 'R' : 'E';
    (void)!write(ready_fd, &ok, 1);
    close(ready_fd);
    if (ok != 'R') _exit(1);
    (void)fcntl(r.listener, F_SETFL, fcntl(r.listener, F_GETFL) | O_NONBLOCK);
    serve_loop(&r);
    _exit(0);
}
