#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/console_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* runtime/linked_relay.c - the workspace's side of a console stream to
 * another machine's process: backmux remote _console NAME ID GEN
 * (docs/linked-workspaces.md, section 9, rules 2, 5 and 6). It copies
 * between the pane (standard input and output) and the stream
 * (linked_streams.c), and reads the pane's frames as it goes: the first
 * ones, the last size, and a detach.
 *
 * When the stream ends and the pane did not detach, it connects again with
 * --resume for the grace period, sending the pane's first frames and size
 * again; the broker repaints the screen. The other machine admits it while
 * the process is still held for GEN, and otherwise answers LINKED_REFUSAL.
 * Meanwhile the pane stays, the keys typed in it are dropped, and
 * <store>/links/ID.state says "reconnecting", which its name bar shows. */

#define CONFIRM_MS 10000
#define RETRY_MAX_MS 5000

static volatile sig_atomic_t stopping;
static void on_stop(int sig) {
    (void)sig;
    stopping = 1;
}

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

struct relay {
    const struct backmux_store *store;
    const char *home, *name, *id, *gen;
    unsigned char hello[64]; /* the magic and the frames sent before the first size */
    size_t hello_len;
    unsigned char size[CONSOLE_FRAME_HEADER_LEN + 4];
    bool has_size, detached;
    unsigned char *in; /* the pane's bytes that are not a whole frame yet */
    size_t in_len;
};

#define IN_MAX (CONSOLE_ATTACH_MAGIC_LEN + CONSOLE_FRAME_HEADER_LEN + 65535 + 16384)

struct conn {
    int rd, wr, err;
    struct transport t;
    bool has_t;
};

static int conn_open(struct relay *r, bool resume, struct conn *c) {
    struct backmux_remote m;
    memset(c, 0, sizeof(*c));
    c->rd = c->wr = c->err = -1;
    if (backmux_remote_find(r->home, r->name, &m) != 0) { /* a machine that links this one */
        int fd = linked_back(r->store, r->name, r->id, r->gen, resume);
        c->rd = c->wr = fd;
        return fd < 0 ? -1 : 0;
    }
    char **words = NULL, host[ALIAS_MAX_LEN + 1], script[512];
    int nw = 0;
    if (backmux_split_words(m.command, &words, &nw) != 0 || !nw) {
        fprintf(stderr, "backmux: cannot read the command of %s\n", r->name);
        return -1;
    }
    linked_host(host, sizeof(host));
    snprintf(script, sizeof(script), REMOTE_FIND_BACKMUX "exec \"$b\" remote serve --console %s --from %s --gen %s%s", r->id,
             host, r->gen, resume ? " --resume" : "");
    int rc = transport_start(&c->t, words, script, true);
    backmux_free_argv_alloc(words, nw);
    if (rc != 0) return -1;
    c->has_t = true;
    c->rd = c->t.out, c->wr = c->t.in, c->err = c->t.err;
    return 0;
}

static void conn_close(struct conn *c) {
    if (c->has_t) transport_stop(&c->t);
    else if (c->rd >= 0) close(c->rd);
    c->rd = c->wr = c->err = -1;
    c->has_t = false;
}

static void set_state(const struct relay *r, bool on) {
    char path[BACKMUX_PATH_MAX], line[ALIAS_MAX_LEN + 20];
    if (linked_path(r->store, r->id, ".state", path, sizeof(path)) != 0) return;
    int n = snprintf(line, sizeof(line), "reconnecting %s\n", r->name);
    if (on) remote_write_whole(path, line, (size_t)n);
    else (void)unlink(path);
}

/* The pane's whole frames, noted and sent on c (NULL: dropped). False when
 * the stream failed. */
static bool pass_frames(struct relay *r, struct conn *c) {
    size_t at = 0;
    bool ok = true;
    if (r->hello_len < CONSOLE_ATTACH_MAGIC_LEN) { /* the magic, first */
        size_t k = CONSOLE_ATTACH_MAGIC_LEN - r->hello_len;
        if (k > r->in_len) k = r->in_len;
        memcpy(r->hello + r->hello_len, r->in, k);
        r->hello_len += k;
        if (c && k) ok = backmux_write_all(c->wr, r->in, k) == 0;
        at = k;
    }
    while (r->hello_len >= CONSOLE_ATTACH_MAGIC_LEN && r->in_len - at >= CONSOLE_FRAME_HEADER_LEN) {
        const unsigned char *f = r->in + at;
        size_t len = (size_t)f[1] << 8 | f[2], whole = CONSOLE_FRAME_HEADER_LEN + len;
        if (r->in_len - at < whole) break;
        if (f[0] == CONSOLE_FRAME_RESIZE && len == 4) {
            memcpy(r->size, f, whole);
            r->has_size = true;
        } else if (!r->has_size && f[0] != CONSOLE_FRAME_DATA && r->hello_len + whole <= sizeof(r->hello)) {
            memcpy(r->hello + r->hello_len, f, whole);
            r->hello_len += whole;
        }
        if (f[0] == CONSOLE_FRAME_DETACH) r->detached = true;
        if (c && ok) ok = backmux_write_all(c->wr, f, whole) == 0;
        at += whole;
    }
    memmove(r->in, r->in + at, r->in_len - at);
    r->in_len -= at;
    return ok;
}

enum pump { PANE_GONE, NET_ENDED, REFUSED, CONFIRMED, TIMEOUT };

/* Copies between the pane and c (NULL: none, and the pane's keys are
 * dropped) until one ends, or until `until` (0: no limit). With check set,
 * the first bytes from c are compared with the refusal, and CONFIRMED comes
 * when they are not it. */
static enum pump pump(struct relay *r, struct conn *c, bool check, int64_t until) {
    char buf[16384], head[sizeof(LINKED_REFUSAL)];
    size_t head_len = 0, refusal = sizeof(LINKED_REFUSAL) - 1;
    while (!stopping) {
        int wait = -1;
        if (until) {
            int64_t left = until - mono_ms();
            if (left <= 0) return TIMEOUT;
            wait = (int)left;
        }
        struct pollfd p[3] = {{.fd = STDIN_FILENO, .events = POLLIN},
                              {.fd = c ? c->rd : -1, .events = POLLIN},
                              {.fd = c ? c->err : -1, .events = POLLIN}};
        if (poll(p, 3, wait) < 0) {
            if (errno == EINTR) continue;
            return NET_ENDED;
        }
        if (p[2].revents) {
            ssize_t e = read(c->err, buf, sizeof(buf));
            if (e > 0) (void)!write(STDERR_FILENO, buf, (size_t)e);
            else if (e == 0) c->err = -1;
        }
        if (p[0].revents) {
            ssize_t n = read(STDIN_FILENO, r->in + r->in_len, IN_MAX - r->in_len);
            if (n == 0 || (n < 0 && errno != EINTR && errno != EAGAIN)) return PANE_GONE;
            if (n > 0) {
                r->in_len += (size_t)n;
                if (!pass_frames(r, c)) return NET_ENDED;
                if (r->in_len == IN_MAX) r->in_len = 0; /* not frames: dropped */
                if (!c && r->detached) return PANE_GONE;
            }
        }
        if (p[1].revents) {
            ssize_t n = read(c->rd, buf, sizeof(buf));
            if (n == 0 || (n < 0 && errno != EINTR && errno != EAGAIN)) return NET_ENDED;
            if (n <= 0) continue;
            const char *out = buf;
            if (check) {
                size_t k = (size_t)n < refusal - head_len ? (size_t)n : refusal - head_len;
                memcpy(head + head_len, buf, k);
                head_len += k;
                if (memcmp(head, LINKED_REFUSAL, head_len) == 0 && head_len < refusal) continue; /* not yet known */
                if (head_len == refusal && memcmp(head, LINKED_REFUSAL, refusal) == 0) return REFUSED;
                /* the console: what was held back first */
                if (backmux_write_all(STDOUT_FILENO, head, head_len) != 0) return PANE_GONE;
                out = buf + k, n -= (ssize_t)k;
            }
            if (n > 0 && backmux_write_all(STDOUT_FILENO, out, (size_t)n) != 0) return PANE_GONE;
            if (check) return CONFIRMED;
        }
    }
    return PANE_GONE;
}

/* The stream dropped: connects again for the grace period. True when it is
 * up again on c. */
static bool reconnect(struct relay *r, struct conn *c) {
    int64_t until = mono_ms() + linked_grace_ms(), delay = 500;
    set_state(r, true);
    while (!stopping) {
        int64_t now = mono_ms();
        if (now >= until) break;
        if (pump(r, NULL, false, now + (delay < until - now ? delay : until - now)) == PANE_GONE) break;
        delay = delay * 2 < RETRY_MAX_MS ? delay * 2 : RETRY_MAX_MS;
        if (conn_open(r, true, c) != 0) continue;
        bool sent = backmux_write_all(c->wr, r->hello, r->hello_len) == 0 &&
                    (!r->has_size || backmux_write_all(c->wr, r->size, sizeof(r->size)) == 0);
        int64_t confirm_by = mono_ms() + CONFIRM_MS;
        enum pump e = sent ? pump(r, c, true, confirm_by < until ? confirm_by : until) : NET_ENDED;
        if (e == CONFIRMED) {
            set_state(r, false);
            return true;
        }
        conn_close(c);
        if (e == REFUSED || e == PANE_GONE) break;
    }
    set_state(r, false);
    return false;
}

int linked_console_exec(const struct backmux_store *store, const char *home, const char *name, const char *id,
                        const char *gen) {
    if (!backmux_valid_id(id) || !backmux_valid_alias(name) || !linked_valid_token(gen)) {
        fprintf(stderr, "backmux: no process %s on %s\n", id, name);
        return 6;
    }
    struct sigaction sa = {.sa_handler = on_stop};
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGTERM, &sa, NULL);
    (void)sigaction(SIGINT, &sa, NULL);
    (void)signal(SIGHUP, SIG_IGN);
    (void)signal(SIGPIPE, SIG_IGN);
    struct relay r = {.store = store, .home = home, .name = name, .id = id, .gen = gen, .in = malloc(IN_MAX)};
    struct conn c;
    if (!r.in || conn_open(&r, false, &c) != 0) {
        free(r.in);
        return 1;
    }
    /* Nothing came yet: the attach failed, and there is nothing to resume. */
    enum pump e = pump(&r, &c, true, 0);
    while (e == CONFIRMED) {
        e = pump(&r, &c, false, 0);
        conn_close(&c);
        if (e != NET_ENDED || r.detached || stopping || !reconnect(&r, &c)) break;
        e = CONFIRMED;
    }
    conn_close(&c);
    free(r.in);
    return 0;
}
