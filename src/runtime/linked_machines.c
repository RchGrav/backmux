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
 * a workspace, because it belongs to the machine (section 9, rule 5). It
 * runs the machine's command with backmux remote serve --link HOST there,
 * which sends that machine's running terminals whenever they change:
 *   list
 *   p ID NAME COMMAND
 *   end
 * The link keeps them in <store>/links/NAME.list ("pid PID" of the link,
 * then the "p" lines), which the Record Manager reads (console/mux_links.c).
 * Only the machine that links lists the other's: the other machine has no
 * command that reaches this one, so it could not attach what it listed.
 * Linked from both machines, each lists the other's. <store>/links/NAME.status says how the link
 * stands. A workspace attaches one of those processes through backmux
 * remote _console NAME ID, which runs backmux remote serve --console ID
 * there: its standard input and output are then that process's console.
 * The console protocol runs over it unchanged. */

#define LINK_TICK_MS 1000
#define LINK_RETRY_MS 5000
#define LIST_MAX (256 * 1024)

/* Finds backmux on the machine as the probe does (remote_probe.c). */
#define FIND_BACKMUX                                                                                                   \
    "b=$(command -v backmux 2>/dev/null); "                                                                            \
    "if [ -z \"$b\" ] && [ -x \"$HOME/.local/bin/backmux\" ]; then b=\"$HOME/.local/bin/backmux\"; fi; "             \
    "if [ -z \"$b\" ]; then echo 'backmux is not installed there' >&2; exit 127; fi; "

static volatile sig_atomic_t stopping;
static void on_stop(int sig) {
    (void)sig;
    stopping = 1;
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

/* ---- this machine's running terminals, as the list sends them ------------- */

struct listing {
    char *text;
    size_t len;
};

static int add_running(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct listing *l = ctx;
    if (!r || !r->recipe.mode_tty || !r->has_console || r->has_exit_code || r->has_ended_at ||
        (r->has_state && strcmp(r->state, "running") != 0) || !backmux_console_record_alive(r))
        return 0;
    char command[256];
    snprintf(command, sizeof(command), "%.*s", (int)sizeof(command) - 1, r->cmdline);
    for (char *c = command; *c; c++)
        if (*c == '\n' || *c == '\r' || *c == '\t') *c = ' ';
    int w = snprintf(l->text + l->len, LIST_MAX - l->len, "p %s %s %s\n", id, r->has_name && r->name[0] ? r->name : "-",
                     command);
    if (w > 0 && (size_t)w < LIST_MAX - l->len) l->len += (size_t)w;
    return 0;
}

/* "list\n...end\n" into text (LIST_MAX bytes); its length. */
static size_t running_list(const struct backmux_store *store, char *text) {
    struct listing l = {text, 0};
    l.len = (size_t)snprintf(text, LIST_MAX, "list\n");
    (void)backmux_for_each_record(store->record_dir, add_running, &l);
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

/* The other side's lines: a whole list (between "list" and "end") is kept
 * in <store>/links/NAME.list. False when the connection ended. */
struct reader {
    char buf[LIST_MAX], list[LIST_MAX];
    size_t len, list_len;
    bool in_list;
};

/* name NULL: the lines are read and not kept. */
static bool read_lines(int fd, struct reader *rd, const struct backmux_store *store, const char *name, bool *got) {
    ssize_t r = read(fd, rd->buf + rd->len, sizeof(rd->buf) - 1 - rd->len);
    if (r == 0 || (r < 0 && errno != EAGAIN && errno != EINTR)) return false;
    if (r < 0) return true;
    rd->len += (size_t)r;
    char *nl;
    while ((nl = memchr(rd->buf, '\n', rd->len))) {
        *nl = '\0';
        size_t used = (size_t)(nl - rd->buf) + 1;
        if (!strcmp(rd->buf, "list")) { /* kept with this process's ID: a list whose keeper is gone is not read */
            rd->in_list = true, rd->list_len = (size_t)snprintf(rd->list, sizeof(rd->list), "pid %d\n", (int)getpid());
        } else if (!strcmp(rd->buf, "end") && rd->in_list) {
            char path[BACKMUX_PATH_MAX];
            if (name && linked_path(store, name, ".list", path, sizeof(path)) == 0)
                remote_write_whole(path, rd->list, rd->list_len);
            rd->in_list = false;
            *got = true;
        } else if (rd->in_list && !strncmp(rd->buf, "p ", 2) && rd->list_len + used < sizeof(rd->list)) {
            memcpy(rd->list + rd->list_len, rd->buf, used - 1);
            rd->list[rd->list_len + used - 1] = '\n';
            rd->list_len += used;
        }
        memmove(rd->buf, rd->buf + used, rd->len - used);
        rd->len -= used;
    }
    if (rd->len == sizeof(rd->buf) - 1) rd->len = 0; /* a line too long: dropped */
    return true;
}

static void drop_file(const struct backmux_store *store, const char *name, const char *suffix) {
    char path[BACKMUX_PATH_MAX];
    if (linked_path(store, name, suffix, path, sizeof(path)) == 0) (void)unlink(path);
}

static void set_status(const struct backmux_store *store, const char *name, const char *text) {
    char path[BACKMUX_PATH_MAX], line[400];
    int n = snprintf(line, sizeof(line), "%s\n", text);
    if (n > 0 && linked_path(store, name, ".status", path, sizeof(path)) == 0)
        remote_write_whole(path, line, (size_t)n < sizeof(line) ? (size_t)n : sizeof(line) - 1);
}

/* Sends this machine's list on out when out >= 0, and keeps the lists read
 * from in as NAME's when name is given, until the connection ends or
 * stopping. */
static void exchange(const struct backmux_store *store, const char *name, int in, int out, int err, bool (*go_on)(void *),
                     void *ctx, bool *ever) {
    struct reader *rd = calloc(1, sizeof(*rd));
    char *mine = malloc(LIST_MAX), *sent = calloc(1, LIST_MAX);
    char why[300] = "";
    size_t sent_len = 0;
    int64_t tick = 0;
    while (rd && mine && sent && !stopping) {
        int64_t now = now_ms();
        if (now >= tick) {
            tick = now + LINK_TICK_MS;
            if (go_on && !go_on(ctx)) break;
            size_t n = out >= 0 ? running_list(store, mine) : 0;
            if (out >= 0 && (n != sent_len || memcmp(mine, sent, n)) && write_wait(out, mine, n) != 0) break;
            if (out >= 0) memcpy(sent, mine, n), sent_len = n;
        }
        struct pollfd p[2] = {{.fd = in, .events = POLLIN}, {.fd = err, .events = POLLIN}};
        int ready = poll(p, err >= 0 ? 2 : 1, (int)(tick - now > 0 ? tick - now : 0));
        if (ready < 0 && errno != EINTR) break;
        if (ready <= 0) continue;
        if (p[0].revents) {
            bool got = false;
            if (!read_lines(in, rd, store, name, &got)) break;
            if (got && ever && !*ever) set_status(store, name, "linked");
            if (got && ever) *ever = true;
        }
        if (err >= 0 && p[1].revents) {
            ssize_t r = read(err, why, sizeof(why) - 1);
            if (r > 0) {
                why[r] = '\0';
                why[strcspn(why, "\r\n")] = '\0';
                if (why[0] && ever) {
                    char text[340];
                    snprintf(text, sizeof(text), "unreachable: %s", why);
                    set_status(store, name, text);
                }
            } else if (r == 0) {
                err = -1;
            }
        }
    }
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
            exchange(store, name, t.out, -1, t.err, still_linked, &ctx, &ever);
            transport_stop(&t);
        }
        if (words) backmux_free_argv_alloc(words, nw);
        drop_file(store, name, ".list");
        if (stopping || !still_linked(&ctx)) break;
        if (ever) set_status(store, name, "unreachable: the connection ended");
        for (int64_t until = now_ms() + LINK_RETRY_MS; !stopping && now_ms() < until && still_linked(&ctx);) {
            struct timespec sl = {0, 200 * 1000000L};
            nanosleep(&sl, NULL);
        }
    }
    drop_file(store, name, ".list");
    drop_file(store, name, ".status");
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
    exchange(store, NULL, STDIN_FILENO, STDOUT_FILENO, -1, NULL, NULL, NULL); /* FROM shows in ps */
    return 0;
}

/* Copies bytes both ways until either side ends. */
static void copy_both(int a_in, int a_out, int b_in, int b_out) {
    char buf[16384];
    while (!stopping) {
        struct pollfd p[2] = {{.fd = a_in, .events = POLLIN}, {.fd = b_in, .events = POLLIN}};
        if (poll(p, 2, -1) < 0) {
            if (errno == EINTR) continue;
            return;
        }
        for (int k = 0; k < 2; k++) {
            if (!p[k].revents) continue;
            ssize_t r = read(p[k].fd, buf, sizeof(buf));
            if (r == 0 || (r < 0 && errno != EINTR && errno != EAGAIN)) return;
            if (r > 0 && backmux_write_all(k ? a_out : b_out, buf, (size_t)r) != 0) return;
        }
    }
}

int linked_serve_console(const struct backmux_store *store, const char *id, const char *from) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (!backmux_valid_id(id) || backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) {
        fprintf(stderr, "backmux: no process %s here\n", id);
        return 6;
    }
    bool ok = r.recipe.mode_tty && r.has_console && backmux_console_record_alive(&r);
    char sock[BACKMUX_PATH_MAX], name[ALIAS_MAX_LEN + 1];
    snprintf(sock, sizeof(sock), "%s", r.console_sock);
    snprintf(name, sizeof(name), "%s", r.has_name ? r.name : id);
    backmux_free_run_record(&r);
    if (!ok) {
        fprintf(stderr, "backmux: %s is not a running terminal\n", name);
        return 1;
    }
    stop_on_signals(); /* the held mark is removed */
    int w = -1, fd = backmux_open_channel(sock, 'A', &w);
    if (fd < 0) {
        fprintf(stderr, "backmux: cannot reach %s's console: %s\n", name, strerror(errno));
        return 1;
    }
    backmux_console_tell_attached(store, id); /* its pane here leaves the map */
    /* Who holds it, for this machine's Record Manager (section 8, rule 9):
     * the machine's name and the address it connected from. */
    char held[BACKMUX_PATH_MAX], line[200], addr[64] = "";
    const char *ssh = getenv("SSH_CONNECTION");
    if (ssh) snprintf(addr, sizeof(addr), "%.*s", (int)strcspn(ssh, " "), ssh);
    int n = snprintf(line, sizeof(line), "%s %s %d\n", backmux_valid_alias(from) ? from : "-", addr[0] ? addr : "-",
                     (int)getpid());
    bool marked = linked_path(store, id, ".held", held, sizeof(held)) == 0;
    if (marked) remote_write_whole(held, line, (size_t)n);
    copy_both(STDIN_FILENO, STDOUT_FILENO, fd, w);
    if (marked) (void)unlink(held);
    if (w != fd) close(w);
    close(fd);
    return 0;
}

/* ---- run here for a workspace: backmux remote _console NAME ID ------------ */

int linked_console_exec(const char *home, const char *name, const char *id) {
    struct backmux_remote m;
    char **words = NULL, host[ALIAS_MAX_LEN + 1], script[512];
    int nw = 0;
    if (!backmux_valid_id(id) || backmux_remote_find(home, name, &m) != 0 || backmux_split_words(m.command, &words, &nw) != 0 ||
        !nw) {
        fprintf(stderr, "backmux: no remote machine is named %s\n", name);
        return 6;
    }
    linked_host(host, sizeof(host));
    snprintf(script, sizeof(script), FIND_BACKMUX "exec \"$b\" remote serve --console %s --from %s", id, host);
    char **argv = calloc((size_t)nw + 2, sizeof(*argv));
    if (!argv) return 1;
    for (int i = 0; i < nw; i++) argv[i] = words[i];
    argv[nw] = script;
    execvp(argv[0], argv);
    fprintf(stderr, "backmux: cannot run %s: %s\n", argv[0], strerror(errno));
    return 127;
}
