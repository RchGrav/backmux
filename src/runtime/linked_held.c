#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* runtime/linked_held.c - the process's own machine's side of a console
 * stream to another machine (docs/linked-workspaces.md, section 9).
 *
 * A terminal on machine BY holds the process for a generation GEN that it
 * chose. <store>/links/ID.held says so: "BY ADDR PID GEN", and "waiting"
 * after them while the stream is down. Only the process that wrote the
 * file removes it. A newer attach of any kind takes the console from the
 * broker, which ends the copy here.
 *
 * When the stream drops and the broker still serves it, the process stays
 * held for the grace period (rule 5): a resume from BY for GEN is
 * admitted, and anything else is refused with LINKED_REFUSAL. When the
 * grace period ends, the console is let go, and the machine's primary is
 * told "return id=ID": it puts the process back in the place it left
 * (rule 6; console/mux_links.c keeps the place). */

static volatile sig_atomic_t stopping, dropped;
static int g_sig_pipe_rd = -1;
static volatile sig_atomic_t g_sig_pipe_wr = -1;
static void on_signal(int sig) {
    if (sig == SIGHUP) dropped = 1; /* the connection's end */
    else stopping = 1;
    int fd = (int)g_sig_pipe_wr;
    if (fd >= 0) {
        int saved = errno;
        char c = 1;
        (void)!write(fd, &c, 1);
        errno = saved;
    }
}

static void drain_sig_pipe(void) {
    if (g_sig_pipe_rd < 0) return;
    char buf[64];
    while (read(g_sig_pipe_rd, buf, sizeof(buf)) > 0) continue;
}

static void close_sig_pipe(void) {
    int wr = (int)g_sig_pipe_wr;
    g_sig_pipe_wr = -1;
    if (wr >= 0) close(wr);
    if (g_sig_pipe_rd >= 0) close(g_sig_pipe_rd), g_sig_pipe_rd = -1;
}

static void catch_signals(void) {
    int sp[2] = {-1, -1};
    if (backmux_cloexec_pipe(sp) == 0) {
        (void)fcntl(sp[0], F_SETFL, O_NONBLOCK);
        (void)fcntl(sp[1], F_SETFL, O_NONBLOCK);
        g_sig_pipe_rd = sp[0];
        g_sig_pipe_wr = sp[1];
    }
    struct sigaction sa = {.sa_handler = on_signal};
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGTERM, &sa, NULL);
    (void)sigaction(SIGINT, &sa, NULL);
    (void)sigaction(SIGHUP, &sa, NULL);
    (void)signal(SIGPIPE, SIG_IGN);
}

int64_t linked_grace_ms(void) {
    const char *t = getenv("BACKMUX_TEST_LINK_GRACE_MS");
    long long v = t ? atoll(t) : 0;
    return v > 0 ? (int64_t)v : LINKED_GRACE_MS;
}

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

/* The process's console channel, when it is a running terminal here; -1
 * with a message on standard error. */
static int open_console(const struct backmux_store *store, const char *id, int *w, char *view) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], name[ALIAS_MAX_LEN + 1], sock[BACKMUX_PATH_MAX];
    if (!backmux_valid_id(id) || backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) {
        fprintf(stderr, "backmux: no process %s here\n", id);
        return -1;
    }
    if (backmux_record_is_acp_broker(&r) && backmux_console_record_alive(&r)) {
        backmux_free_run_record(&r);
        char err[256];
        if (backmux_open_agent_view(id, view, ID_STR_LEN, err, sizeof(err)) != 0) {
            fprintf(stderr, "backmux: %s\n", err);
            return -1;
        }
        if (backmux_load_record_by_id(store->record_dir, view, &r, path, sizeof(path)) != 0) return -1;
    }
    bool ok = r.recipe.mode_tty && r.has_console && backmux_console_record_alive(&r);
    snprintf(sock, sizeof(sock), "%s", r.console_sock);
    snprintf(name, sizeof(name), "%s", r.has_name ? r.name : id);
    backmux_free_run_record(&r);
    if (!ok) {
        fprintf(stderr, "backmux: %s is not a running terminal\n", name);
        return -1;
    }
    int fd = backmux_open_channel(sock, 'A', w);
    if (fd < 0) fprintf(stderr, "backmux: cannot reach %s's console: %s\n", name, strerror(errno));
    return fd;
}

/* ---- <store>/links/ID.held -------------------------------------------------- */

struct held {
    char by[ALIAS_MAX_LEN + 1], addr[64], gen[LINKED_TOKEN_LEN + 1];
    int pid;
};

static bool read_held(const struct backmux_store *store, const char *id, struct held *h) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (linked_path(store, id, ".held", path, sizeof(path)) != 0 || backmux_read_owned_file_no_symlink(path, &text) != 0)
        return false;
    memset(h, 0, sizeof(*h));
    bool ok = sscanf(text, "%64s %63s %d %16s", h->by, h->addr, &h->pid, h->gen) == 4;
    free(text);
    return ok;
}

static void write_held(const struct backmux_store *store, const char *id, const char *by, const char *addr,
                       const char *gen, bool waiting) {
    char path[BACKMUX_PATH_MAX], line[200];
    int n = snprintf(line, sizeof(line), "%s %s %d %s%s\n", backmux_valid_alias(by) ? by : "-", addr[0] ? addr : "-",
                     (int)getpid(), gen, waiting ? " waiting" : "");
    if (n > 0 && linked_path(store, id, ".held", path, sizeof(path)) == 0) remote_write_whole(path, line, (size_t)n);
}

/* Removes the mark when this process wrote it, and the place the process
 * left (nothing returns it now). True when it was this process's. */
static bool let_go_held(const struct backmux_store *store, const char *id, bool keep_place) {
    struct held h;
    char path[BACKMUX_PATH_MAX];
    if (!read_held(store, id, &h) || h.pid != (int)getpid()) return false;
    if (linked_path(store, id, ".held", path, sizeof(path)) == 0) (void)unlink(path);
    if (!keep_place && linked_path(store, id, ".place", path, sizeof(path)) == 0) (void)unlink(path);
    return true;
}

/* ---- the copy ---------------------------------------------------------------- */

enum ended { BY_BROKER, BY_NETWORK, BY_STOP };

/* Copies the stream (in, out) and the console (fd, w) both ways until one
 * side ends. */
static enum ended copy_held(int in, int out, int fd, int w) {
    char buf[16384];
    while (!stopping && !dropped) {
        struct pollfd p[3] = {{.fd = in, .events = POLLIN}, {.fd = fd, .events = POLLIN},
                              {.fd = g_sig_pipe_rd, .events = POLLIN}};
        if (poll(p, g_sig_pipe_rd >= 0 ? 3 : 2, -1) < 0) {
            if (errno == EINTR) continue;
            return BY_NETWORK;
        }
        if (g_sig_pipe_rd >= 0 && (p[2].revents & POLLIN)) drain_sig_pipe();
        if (p[1].revents) {
            ssize_t r = read(fd, buf, sizeof(buf));
            if (r == 0 || (r < 0 && errno != EINTR && errno != EAGAIN)) return BY_BROKER;
            if (r > 0 && backmux_write_all(out, buf, (size_t)r) != 0) return BY_NETWORK;
        }
        if (p[0].revents) {
            ssize_t r = read(in, buf, sizeof(buf));
            if (r == 0 || (r < 0 && errno != EINTR && errno != EAGAIN)) return BY_NETWORK;
            if (r > 0 && backmux_write_all(w, buf, (size_t)r) != 0) return BY_BROKER;
        }
    }
    return stopping ? BY_STOP : BY_NETWORK;
}

/* The stream dropped: the console stays held, its output read and dropped,
 * until the broker ends it (a resume, or another attach) or the grace
 * period ends. True when the grace period ended. */
static bool wait_grace(int fd) {
    char buf[16384];
    int64_t until = mono_ms() + linked_grace_ms();
    drain_sig_pipe();
    while (!stopping) {
        int64_t left = until - mono_ms();
        if (left <= 0) return true;
        int to = left > INT_MAX ? INT_MAX : (int)left;
        struct pollfd p[2] = {{.fd = fd, .events = POLLIN}, {.fd = g_sig_pipe_rd, .events = POLLIN}};
        int ready = poll(p, g_sig_pipe_rd >= 0 ? 2 : 1, to);
        if (ready < 0 && errno != EINTR) return true;
        if (ready <= 0) continue;
        if (g_sig_pipe_rd >= 0 && (p[1].revents & POLLIN)) drain_sig_pipe();
        if (!p[0].revents) continue;
        ssize_t r = read(fd, buf, sizeof(buf));
        if (r == 0 || (r < 0 && errno != EINTR && errno != EAGAIN)) return false;
    }
    return false;
}

static bool is_held_by(const struct backmux_store *store, const char *id, const char *by, const char *gen) {
    struct held h;
    return read_held(store, id, &h) && !strcmp(h.by, by) && !strcmp(h.gen, gen) && h.pid > 1 &&
           !(kill(h.pid, 0) != 0 && errno == ESRCH);
}

int linked_hold(const struct backmux_store *store, const char *id, const char *by, const char *addr, const char *gen,
                bool resume, int in, int out) {
    int rc = 0;
    catch_signals();
    if (!backmux_valid_alias(by) || !linked_valid_token(gen)) {
        rc = BACKMUX_EXIT_USAGE;
        goto out;
    }
    char first[16384];
    ssize_t first_len = 0;
    if (resume) {
        if (!is_held_by(store, id, by, gen)) {
            /* taken here or elsewhere since, or the process ended */
            (void)backmux_write_all(out, LINKED_REFUSAL, sizeof(LINKED_REFUSAL) - 1);
            rc = 3;
            goto out;
        }
        /* Wait for the resuming client's first bytes before taking over the
         * console or clearing "waiting": a reverse transport that fails before
         * connecting must not disturb the waiting holder. */
        while (!stopping && !dropped) {
            struct pollfd p[2] = {{.fd = in, .events = POLLIN}, {.fd = g_sig_pipe_rd, .events = POLLIN}};
            int ready = poll(p, g_sig_pipe_rd >= 0 ? 2 : 1, -1);
            if (ready < 0 && errno == EINTR) continue;
            if (ready <= 0) { rc = 1; goto out; }
            if (g_sig_pipe_rd >= 0 && (p[1].revents & POLLIN)) drain_sig_pipe();
            if (!p[0].revents) continue;
            first_len = read(in, first, sizeof(first));
            if (first_len < 0 && (errno == EINTR || errno == EAGAIN)) continue;
            if (first_len <= 0) { rc = 1; goto out; }
            break;
        }
        if (stopping || dropped) { rc = 1; goto out; }
        if (!is_held_by(store, id, by, gen)) {
            (void)backmux_write_all(out, LINKED_REFUSAL, sizeof(LINKED_REFUSAL) - 1);
            rc = 3;
            goto out;
        }
    }
    /* Marked before the broker lets go of the last client: a terminal
     * here that loses the console sees who took it and keeps its place. */
    write_held(store, id, by, addr, gen, false);
    char view[ID_STR_LEN] = "";
    int w = -1, fd = open_console(store, id, &w, view);
    if (fd < 0) {
        if (*view) backmux_close_agent_view(view);
        (void)let_go_held(store, id, false);
        rc = 1;
        goto out;
    }
    if (!resume) backmux_console_tell_attached(store, id); /* its pane here leaves the map */
    enum ended e = first_len > 0 && backmux_write_all(w, first, (size_t)first_len) != 0 ? BY_BROKER
                                                                                        : copy_held(in, out, fd, w);
    bool returns = false;
    if (e == BY_NETWORK) {
        write_held(store, id, by, addr, gen, true);
        returns = wait_grace(fd);
    }
    if (w != fd) close(w);
    close(fd);
    if (*view) backmux_close_agent_view(view);
    if (let_go_held(store, id, returns) && returns) backmux_console_tell_return(store, id);
out:
    close_sig_pipe();
    return rc;
}
