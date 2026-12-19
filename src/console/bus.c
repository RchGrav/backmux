#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "bus.h"

/* console/bus.c - the machine's bus: the lock, the socket, the primary's
 * clients, and the succession (bus.h). */

#define BUS_TURN_MS 150  /* each place in the order of succession waits this much longer */
#define BUS_RETRY_MS 100 /* a copy without a primary tries to connect this often */

struct bus_conn {
    int fd;
    char in[2 * BUS_LINE_MAX];
    size_t in_len;
    char *out;
    size_t out_len, out_cap;
    int pid;
    int64_t start; /* when the copy started, ms since the epoch; 0 before its hello */
    bool is_tool;  /* one-shot tool (`hello tool ...`): never enters copies[] */
    bool hello_ok; /* completed a valid BUS_VERSION hello */
    bool other_version; /* its hello gave another BUS_VERSION: refused */
};

struct copy {
    int pid;
    int64_t start;
};

struct bus {
    struct bus_events ev;
    char lock_path[BACKMUX_PATH_MAX], sock_path[BACKMUX_PATH_MAX];
    enum bus_role role;
    int lock_fd, listen_fd;
    struct bus_conn up;                   /* a client's connection to the primary */
    struct bus_conn peers[BUS_MAX_PEERS]; /* the primary's clients */
    struct copy copies[BUS_MAX_PEERS];    /* the primary's clients, in the order they started */
    int ncopies;
    int pid;
    int64_t start;
    int64_t try_lock_at, try_connect_at; /* while waiting for a primary */
};

static int64_t wall_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static void conn_reset(struct bus_conn *c) {
    free(c->out);
    memset(c, 0, sizeof(*c));
    c->fd = -1;
}

static void conn_close(struct bus_conn *c) {
    if (c->fd >= 0) close(c->fd);
    conn_reset(c);
}

static void no_sigpipe(int fd) {
#ifdef SO_NOSIGPIPE
    int one = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof(one));
#else
    (void)fd;
#endif
}

static int conn_flush(struct bus_conn *c) {
    while (c->out_len) {
#ifdef MSG_NOSIGNAL
        ssize_t w = send(c->fd, c->out, c->out_len, MSG_NOSIGNAL | MSG_DONTWAIT);
#else
        ssize_t w = send(c->fd, c->out, c->out_len, MSG_DONTWAIT);
#endif
        if (w < 0 && errno == EINTR) continue;
        if (w < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return 0;
        if (w <= 0) return -1;
        memmove(c->out, c->out + w, c->out_len - (size_t)w);
        c->out_len -= (size_t)w;
    }
    return 0;
}

static int conn_queue(struct bus_conn *c, const char *line) {
    size_t n = strlen(line);
    if (c->fd < 0 || n >= BUS_LINE_MAX || memchr(line, '\n', n)) return -1;
    if (c->out_len + n + 1 > c->out_cap) {
        size_t cap = c->out_cap ? c->out_cap : 4096;
        while (cap < c->out_len + n + 1) cap *= 2;
        if (cap > 64 * BUS_LINE_MAX) return -1; /* a client that reads nothing */
        char *g = realloc(c->out, cap);
        if (!g) return -1;
        c->out = g, c->out_cap = cap;
    }
    memcpy(c->out + c->out_len, line, n);
    c->out[c->out_len + n] = '\n';
    c->out_len += n + 1;
    return conn_flush(c);
}

/* Reads what is there and hands each whole line to fn. -1 when the
 * connection closed or sent a line that is too long. */
static int conn_read(struct bus_conn *c, void (*fn)(struct bus *, int, const char *), struct bus *b, int peer) {
    for (;;) {
        ssize_t r = read(c->fd, c->in + c->in_len, sizeof(c->in) - c->in_len);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return 0;
        if (r <= 0) return -1;
        c->in_len += (size_t)r;
        char *nl;
        while ((nl = memchr(c->in, '\n', c->in_len))) {
            *nl = '\0';
            size_t used = (size_t)(nl - c->in) + 1;
            fn(b, peer, c->in);
            if (c->fd < 0) return -1; /* fn closed it, and emptied the buffer */
            memmove(c->in, c->in + used, c->in_len - used);
            c->in_len -= used;
        }
        if (c->in_len == sizeof(c->in)) return -1;
    }
}

static void set_nonblock(int fd) {
    int fl = fcntl(fd, F_GETFL);
    if (fl >= 0) (void)fcntl(fd, F_SETFL, fl | O_NONBLOCK);
}

/* ---- the primary ---------------------------------------------------------- */

static int copy_cmp(const void *a, const void *b) {
    const struct copy *x = a, *y = b;
    if (x->start != y->start) return x->start < y->start ? -1 : 1;
    return x->pid < y->pid ? -1 : x->pid > y->pid;
}

/* The order of succession, sent to every client when it changes. */
static void send_copies(struct bus *b) {
    b->ncopies = 0;
    for (int i = 0; i < BUS_MAX_PEERS; i++)
        if (b->peers[i].fd >= 0 && b->peers[i].start && !b->peers[i].is_tool)
            b->copies[b->ncopies++] = (struct copy){b->peers[i].pid, b->peers[i].start};
    qsort(b->copies, (size_t)b->ncopies, sizeof(b->copies[0]), copy_cmp);
    char line[BUS_LINE_MAX];
    size_t k = (size_t)snprintf(line, sizeof(line), "copies");
    for (int i = 0; i < b->ncopies && k < sizeof(line) - 48; i++)
        k += (size_t)snprintf(line + k, sizeof(line) - k, " %d:%lld", b->copies[i].pid, (long long)b->copies[i].start);
    bus_send(b, -1, line);
}

static void drop_peer(struct bus *b, int i) {
    bool known = b->peers[i].start != 0 && !b->peers[i].is_tool;
    bool was_tool = b->peers[i].is_tool;
    conn_close(&b->peers[i]);
    if (!was_tool && b->ev.peer) b->ev.peer(b->ev.ctx, i, false);
    if (known) send_copies(b);
}

static void from_peer(struct bus *b, int peer, const char *line) {
    struct bus_conn *c = &b->peers[peer];
    if (c->other_version) return;
    if (!strncmp(line, "hello tool ", 11)) {
        const char *pid = backmux_console_kv_get(line, "pid");
        const char *version = backmux_console_kv_get(line, "v");
        if (!pid) return;
        if (!version || atoi(version) != BUS_VERSION) {
            char mine[32];
            snprintf(mine, sizeof(mine), "version %d", BUS_VERSION);
            if (conn_queue(c, mine) != 0) drop_peer(b, peer);
            else c->other_version = true;
            return;
        }
        c->pid = atoi(pid);
        c->is_tool = true;
        c->hello_ok = true;
        /* One-shot tools never join copies[] or primary succession. */
        if (conn_queue(c, "tool_ok") != 0) drop_peer(b, peer);
        return;
    }
    if (!strncmp(line, "hello ", 6)) {
        const char *pid = backmux_console_kv_get(line, "pid"), *start = backmux_console_kv_get(line, "start");
        const char *version = backmux_console_kv_get(line, "v");
        if (!pid || !start) return;
        if (!version || atoi(version) != BUS_VERSION) {
            char mine[32];
            snprintf(mine, sizeof(mine), "version %d", BUS_VERSION);
            if (conn_queue(c, mine) != 0) drop_peer(b, peer);
            else c->other_version = true;
            return;
        }
        c->pid = atoi(pid);
        c->start = strtoll(start, NULL, 10);
        if (c->start <= 0) c->start = 1;
        c->hello_ok = true;
        send_copies(b);
        if (b->ev.peer) b->ev.peer(b->ev.ctx, peer, true);
        return;
    }
    if ((!strncmp(line, "approval_open ", 14) || !strncmp(line, "approval_done ", 14)) && !c->hello_ok) return;
    if (!strncmp(line, "activity ", 9)) {
        if (!c->hello_ok) c->is_tool = true;
        for (int i = 0; i < BUS_MAX_PEERS; i++)
            if (i != peer && b->peers[i].start && !b->peers[i].is_tool) bus_send(b, i, line);
    }
    if (b->ev.line) b->ev.line(b->ev.ctx, peer, line);
}

static void accept_peers(struct bus *b) {
    for (;;) {
        int fd = accept(b->listen_fd, NULL, NULL);
        if (fd < 0) return;
        uid_t uid = (uid_t)-1;
        int slot = -1;
        for (int i = 0; i < BUS_MAX_PEERS && slot < 0; i++)
            if (b->peers[i].fd < 0) slot = i;
        /* The socket is the user's alone; the peer's user is checked too. */
        if (slot < 0 || backmux_console_peer_uid(fd, &uid) != 0 || uid != geteuid()) {
            close(fd);
            continue;
        }
        (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
        set_nonblock(fd);
        no_sigpipe(fd);
        conn_reset(&b->peers[slot]);
        b->peers[slot].fd = fd;
    }
}

/* Takes the lock if it is free, and with it the socket. */
static bool become_primary(struct bus *b) {
    if (b->lock_fd < 0) b->lock_fd = open(b->lock_path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (b->lock_fd < 0 || flock(b->lock_fd, LOCK_EX | LOCK_NB) != 0) return false;
    (void)unlink(b->sock_path);
    int fifo = -1;
    int fd = backmux_make_console_listener(b->sock_path, &fifo);
    if (fd < 0 || fifo >= 0) {
        if (fd >= 0) close(fd);
        if (fifo >= 0) close(fifo);
        (void)flock(b->lock_fd, LOCK_UN);
        return false;
    }
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    set_nonblock(fd);
    b->listen_fd = fd;
    /* Who holds the bus, for a person or a test to read. */
    char who[64];
    int n = snprintf(who, sizeof(who), "%d %lld\n", b->pid, (long long)b->start);
    if (ftruncate(b->lock_fd, 0) == 0) (void)!pwrite(b->lock_fd, who, (size_t)n, 0);
    conn_close(&b->up);
    b->role = BUS_PRIMARY;
    if (b->ev.role) b->ev.role(b->ev.ctx, BUS_PRIMARY);
    return true;
}

/* ---- a client ------------------------------------------------------------- */

static void from_primary(struct bus *b, int peer, const char *line) {
    (void)peer;
    if (!strncmp(line, "copies", 6) && (line[6] == ' ' || line[6] == '\0')) {
        b->ncopies = 0;
        const char *p = line + 6;
        while (*p == ' ' && b->ncopies < BUS_MAX_PEERS) {
            int pid = 0;
            long long start = 0;
            if (sscanf(p, " %d:%lld", &pid, &start) != 2) break;
            b->copies[b->ncopies++] = (struct copy){pid, start};
            p = strchr(p + 1, ' ');
            if (!p) break;
        }
        return;
    }
    if (b->ev.line) b->ev.line(b->ev.ctx, -1, line);
}

static bool connect_up(struct bus *b) {
    int fd = backmux_connect_console_socket(b->sock_path);
    if (fd < 0) return false;
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    set_nonblock(fd);
    no_sigpipe(fd);
    conn_reset(&b->up);
    b->up.fd = fd;
    char hello[96];
    snprintf(hello, sizeof(hello), "hello pid=%d start=%lld v=%d", b->pid, (long long)b->start, BUS_VERSION);
    if (conn_queue(&b->up, hello) != 0) {
        conn_close(&b->up);
        return false;
    }
    b->role = BUS_CLIENT;
    if (b->ev.role) b->ev.role(b->ev.ctx, BUS_CLIENT);
    return true;
}

/* The primary is gone: wait for this copy's turn, connecting to a new
 * primary meanwhile. Copies that started earlier go first. */
static void lost_primary(struct bus *b, int64_t now) {
    conn_close(&b->up);
    int rank = 0;
    for (int i = 0; i < b->ncopies; i++)
        if (b->copies[i].pid != b->pid && copy_cmp(&b->copies[i], &(struct copy){b->pid, b->start}) < 0) rank++;
    b->role = BUS_WAITING;
    b->try_lock_at = now + (int64_t)rank * BUS_TURN_MS;
    b->try_connect_at = now + BUS_RETRY_MS;
    if (b->ev.role) b->ev.role(b->ev.ctx, BUS_WAITING);
}

/* ---- the interface -------------------------------------------------------- */

struct bus *bus_open(const struct backmux_store *store, const struct bus_events *ev) {
    if (!store || backmux_console_fallback_selected()) return NULL;
    struct bus *b = calloc(1, sizeof(*b));
    if (!b) return NULL;
    b->ev = *ev;
    b->lock_fd = b->listen_fd = -1;
    conn_reset(&b->up);
    for (int i = 0; i < BUS_MAX_PEERS; i++) conn_reset(&b->peers[i]);
    b->pid = (int)getpid();
    b->start = wall_ms();
    char dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/bus", store->base) != 0 || backmux_mkdir_p_mode(dir, 0700) != 0 ||
        backmux_checked_snprintf(b->lock_path, sizeof(b->lock_path), "%s/lock", dir) != 0 ||
        backmux_checked_snprintf(b->sock_path, sizeof(b->sock_path), "%s/sock", dir) != 0) {
        free(b);
        return NULL;
    }
    if (!become_primary(b) && !connect_up(b)) lost_primary(b, mono_ms());
    return b;
}

void bus_close(struct bus *b) {
    if (!b) return;
    for (int i = 0; i < BUS_MAX_PEERS; i++) conn_close(&b->peers[i]);
    conn_close(&b->up);
    if (b->listen_fd >= 0) {
        close(b->listen_fd);
        (void)unlink(b->sock_path);
    }
    if (b->lock_fd >= 0) close(b->lock_fd); /* the lock goes with it */
    free(b);
}

enum bus_role bus_role(const struct bus *b) { return b ? b->role : BUS_WAITING; }

void bus_tell(const struct backmux_store *store, const char *line) {
    char path[BACKMUX_PATH_MAX], buf[BUS_LINE_MAX];
    if (!store || backmux_console_fallback_selected() ||
        backmux_checked_snprintf(path, sizeof(path), "%s/bus/sock", store->base) != 0 || !backmux_path_exists(path))
        return;
    int n = snprintf(buf, sizeof(buf), "%s\n", line), fd = backmux_connect_console_socket(path);
    if (fd < 0) return;
    no_sigpipe(fd);
    if (n > 0 && (size_t)n < sizeof(buf)) (void)send(fd, buf, (size_t)n, MSG_NOSIGNAL);
    close(fd);
}

void bus_mouse_add(struct bus_mouse *mouse, const char *action, int x, int y) {
    size_t i = mouse->count < 8 ? mouse->count++ : 7;
    snprintf(mouse->points[i], sizeof(mouse->points[i]), " %.15s %d %d", action, x, y);
}

void bus_activity(const struct backmux_store *store, const char *id, const struct bus_mouse *mouse, int fifo_pid) {
    if (!store || !id || (mouse && !mouse->count)) return;
    char path[BACKMUX_PATH_MAX], buf[BUS_ACTIVITY_SIZE] = {0};
    static const char prefix[] = "activity ";
    _Static_assert(sizeof(struct bus_mouse) + sizeof(prefix) + 13 < BUS_ACTIVITY_SIZE, "notice too long");
    size_t len = (size_t)snprintf(buf, sizeof(buf), "%s%.12s", prefix, id);
    for (size_t i = 0; mouse && i < mouse->count; i++) {
        size_t n = strlen(mouse->points[i]);
        memcpy(buf + len, mouse->points[i], n);
        len += n;
    }
    if (fifo_pid >= 0) {
        if (fifo_pid) bus_activity_fifo(store, fifo_pid, buf);
        return;
    }
    if (backmux_checked_snprintf(path, sizeof(path), "%s/bus/sock", store->base)) return;
    /* A busy console must never hold up its program's broker. */
    struct backmux_control ctl = {.wake = -1, .deadline = mono_ms() + 1};
    int fd = backmux_control_socket(path, &ctl);
    if (fd < 0) return;
    no_sigpipe(fd);
    buf[len++] = '\n';
    (void)send(fd, buf, len, MSG_NOSIGNAL | MSG_DONTWAIT);
    close(fd);
}

void backmux_console_tell_attached(const struct backmux_store *store, const char *id) {
    char line[ID_STR_LEN + 16];
    snprintf(line, sizeof(line), "attached id=%s", id);
    bus_tell(store, line);
}

void backmux_console_tell_return(const struct backmux_store *store, const char *id) {
    char line[ID_STR_LEN + 16];
    snprintf(line, sizeof(line), "return id=%s", id);
    bus_tell(store, line);
}

void backmux_console_tell_setup_done(const struct backmux_store *store) {
    bus_tell(store, "setup_done");
}

int bus_peer_pid(const struct bus *b, int peer) {
    return b && peer >= 0 && peer < BUS_MAX_PEERS && b->peers[peer].fd >= 0 ? b->peers[peer].pid : 0;
}

int bus_poll_fds(struct bus *b, struct pollfd *pfds, int max) {
    int n = 0;
    if (!b) return 0;
    if (b->role == BUS_PRIMARY) {
        if (n < max) pfds[n++] = (struct pollfd){.fd = b->listen_fd, .events = POLLIN};
        for (int i = 0; i < BUS_MAX_PEERS && n < max; i++)
            pfds[n++] = (struct pollfd){.fd = b->peers[i].fd, .events = (short)(POLLIN | (b->peers[i].out_len ? POLLOUT : 0))};
    } else if (b->role == BUS_CLIENT && n < max) {
        pfds[n++] = (struct pollfd){.fd = b->up.fd, .events = (short)(POLLIN | (b->up.out_len ? POLLOUT : 0))};
    }
    return n;
}

void bus_poll_done(struct bus *b, const struct pollfd *pfds, int n, int64_t now_ms) {
    (void)now_ms;
    if (!b) return;
    int64_t now = mono_ms();
    if (b->role == BUS_PRIMARY) {
        if (n > 0 && (pfds[0].revents & POLLIN)) accept_peers(b);
        for (int i = 0; i < BUS_MAX_PEERS && 1 + i < n; i++) {
            struct bus_conn *c = &b->peers[i];
            short ev = pfds[1 + i].revents;
            if (c->fd < 0 || pfds[1 + i].fd != c->fd || !ev) continue;
            if (((ev & POLLOUT) && conn_flush(c) != 0) || ((ev & (POLLIN | POLLHUP | POLLERR)) && conn_read(c, from_peer, b, i) != 0))
                drop_peer(b, i);
        }
    } else if (b->role == BUS_CLIENT) {
        short ev = n > 0 && pfds[0].fd == b->up.fd ? pfds[0].revents : 0;
        if (((ev & POLLOUT) && conn_flush(&b->up) != 0) || ((ev & (POLLIN | POLLHUP | POLLERR)) && conn_read(&b->up, from_primary, b, -1) != 0))
            lost_primary(b, now);
    }
    if (b->role == BUS_WAITING) {
        if (now >= b->try_connect_at) {
            b->try_connect_at = now + BUS_RETRY_MS;
            if (connect_up(b)) return;
        }
        if (now >= b->try_lock_at) (void)become_primary(b);
    }
}

void bus_receive_pending(struct bus *b) {
    if (b && b->role == BUS_CLIENT && conn_read(&b->up, from_primary, b, -1) != 0)
        lost_primary(b, mono_ms());
}

int64_t bus_due_in(const struct bus *b, int64_t now_ms) {
    (void)now_ms;
    if (!b || b->role != BUS_WAITING) return -1;
    int64_t now = mono_ms(), at = b->try_connect_at < b->try_lock_at ? b->try_connect_at : b->try_lock_at;
    return at > now ? at - now : 0;
}

void bus_send(struct bus *b, int peer, const char *line) {
    if (!b) return;
    if (b->role == BUS_CLIENT) {
        if (conn_queue(&b->up, line) != 0) lost_primary(b, mono_ms());
        return;
    }
    if (b->role != BUS_PRIMARY) return;
    for (int i = 0; i < BUS_MAX_PEERS; i++) {
        if (b->peers[i].fd < 0 || b->peers[i].other_version || (peer < 0 && b->peers[i].is_tool) ||
            (peer >= 0 && i != peer))
            continue;
        if (conn_queue(&b->peers[i], line) != 0) drop_peer(b, i);
    }
}
