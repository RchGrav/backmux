#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"

#include <sys/socket.h>
#include <sys/un.h>

/* runtime/linked_streams.c - console streams between linked machines
 * (docs/linked-workspaces.md, section 9, rule 2). The console protocol runs
 * over each one unchanged.
 *
 * To a machine this one links: the workspace's pane runs backmux remote
 * _console NAME ID, which runs backmux remote serve --console ID there over
 * the machine's command. serve connects to the process's broker.
 *
 * From a machine that links this one: that machine has the command, so it
 * opens the stream. The pane here runs backmux remote _console FROM ID,
 * which listens on <store>/links/rev-TOKEN.sock and asks backmux remote
 * serve --link (linked_machines.c) through <store>/links/FROM.sock to send
 * "open TOKEN ID" up the link. The link there runs backmux remote _reverse
 * NAME TOKEN ID, which connects to the process's broker and runs backmux
 * remote serve --accept TOKEN here over the machine's command; that
 * connects to the waiting socket. */

#define ACCEPT_WAIT_MS 20000

static volatile sig_atomic_t stopping;
static void on_stop(int sig) {
    (void)sig;
    stopping = 1;
}

/* A signal (the connection's end: SIGHUP from sshd, SIGTERM) stops the
 * copy, so the held mark is removed. */
static void stop_on_signals(void) {
    struct sigaction sa = {.sa_handler = on_stop};
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGTERM, &sa, NULL);
    (void)sigaction(SIGINT, &sa, NULL);
    (void)sigaction(SIGHUP, &sa, NULL);
    (void)signal(SIGPIPE, SIG_IGN);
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

int linked_socket(const struct backmux_store *store, const char *file, bool listening) {
    char dir[BACKMUX_PATH_MAX];
    struct sockaddr_un a = {.sun_family = AF_UNIX};
    if (linked_path(store, "", "", dir, sizeof(dir)) != 0 || chdir(dir) != 0) return -1;
    if (strlen(file) >= sizeof(a.sun_path)) {
        errno = ENAMETOOLONG;
        return -1;
    }
    memcpy(a.sun_path, file, strlen(file) + 1);
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    bool ok = listening ? (unlink(file) == 0 || errno == ENOENT) && bind(fd, (struct sockaddr *)&a, sizeof(a)) == 0 &&
                              chmod(file, 0600) == 0 && listen(fd, 8) == 0
                        : connect(fd, (struct sockaddr *)&a, sizeof(a)) == 0;
    if (!ok) {
        int e = errno;
        close(fd);
        errno = e;
        return -1;
    }
    return fd;
}

/* The process's console channel and name, when it is a running terminal
 * here. -1 with a message on standard error. */
static int open_console(const struct backmux_store *store, const char *id, int *w, char *name, size_t nn) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (!backmux_valid_id(id) || backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) {
        fprintf(stderr, "backmux: no process %s here\n", id);
        return -1;
    }
    bool ok = r.recipe.mode_tty && r.has_console && backmux_console_record_alive(&r);
    char sock[BACKMUX_PATH_MAX];
    snprintf(sock, sizeof(sock), "%s", r.console_sock);
    snprintf(name, nn, "%s", r.has_name ? r.name : id);
    backmux_free_run_record(&r);
    if (!ok) {
        fprintf(stderr, "backmux: %s is not a running terminal\n", name);
        return -1;
    }
    int fd = backmux_open_channel(sock, 'A', w);
    if (fd < 0) fprintf(stderr, "backmux: cannot reach %s's console: %s\n", name, strerror(errno));
    return fd;
}

/* Marks process id as held by machine `by`, from addr, for this machine's
 * Record Manager (section 8, rules 8 and 9). 0 when marked. */
static int mark_held(const struct backmux_store *store, const char *id, const char *by, const char *addr, char *held,
                     size_t hn) {
    char line[200];
    int n = snprintf(line, sizeof(line), "%s %s %d\n", backmux_valid_alias(by) ? by : "-", addr[0] ? addr : "-",
                     (int)getpid());
    if (n <= 0 || linked_path(store, id, ".held", held, hn) != 0) return -1;
    remote_write_whole(held, line, (size_t)n);
    return 0;
}

/* Copies between in/out and the console of id: its pane here leaves the
 * map, and the process is marked held by `by` while the copy runs. */
static int serve_console_over(const struct backmux_store *store, const char *id, const char *by, const char *addr,
                              int in, int out) {
    char name[ALIAS_MAX_LEN + 1], held[BACKMUX_PATH_MAX];
    int w = -1, fd = open_console(store, id, &w, name, sizeof(name));
    if (fd < 0) return 1;
    backmux_console_tell_attached(store, id); /* its pane here leaves the map */
    bool marked = mark_held(store, id, by, addr, held, sizeof(held)) == 0;
    copy_both(in, out, fd, w);
    if (marked) (void)unlink(held);
    if (w != fd) close(w);
    close(fd);
    return 0;
}

int linked_serve_console(const struct backmux_store *store, const char *id, const char *from) {
    char addr[64] = "";
    const char *ssh = getenv("SSH_CONNECTION");
    if (ssh) snprintf(addr, sizeof(addr), "%.*s", (int)strcspn(ssh, " "), ssh);
    stop_on_signals();
    return serve_console_over(store, id, from, addr, STDIN_FILENO, STDOUT_FILENO);
}

/* ---- run for a workspace: backmux remote _console NAME ID ----------------- */

int linked_random_hex(char *out, size_t hexlen) {
    unsigned char raw[32];
    size_t need = (hexlen + 1) / 2;
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    bool ok = fd >= 0 && need <= sizeof(raw) && read(fd, raw, need) == (ssize_t)need;
    if (fd >= 0) close(fd);
    if (!ok) return -1;
    for (size_t i = 0; i < hexlen; i++) out[i] = "0123456789abcdef"[(raw[i / 2] >> (i % 2 ? 0 : 4)) & 15];
    out[hexlen] = '\0';
    return 0;
}

bool linked_valid_token(const char *t) {
    size_t n = strlen(t);
    if (n != LINKED_TOKEN_LEN) return false;
    for (size_t i = 0; i < n; i++)
        if (!isxdigit((unsigned char)t[i])) return false;
    return true;
}

int linked_back(const struct backmux_store *store, const char *name, const char *id) {
    char token[LINKED_TOKEN_LEN + 1], file[LINKED_TOKEN_LEN + 16], ask[ALIAS_MAX_LEN + 8], line[96];
    if (linked_random_hex(token, LINKED_TOKEN_LEN) != 0) {
        fprintf(stderr, "backmux: error: cannot read /dev/urandom\n");
        return -1;
    }
    snprintf(file, sizeof(file), "rev-%s.sock", token);
    snprintf(ask, sizeof(ask), "%s.sock", name);
    int lis = linked_socket(store, file, true);
    if (lis < 0) {
        fprintf(stderr, "backmux: error: cannot wait for %s: %s\n", name, strerror(errno));
        return -1;
    }
    int req = linked_socket(store, ask, false);
    int n = id ? snprintf(line, sizeof(line), "open %s %s\n", token, id) : snprintf(line, sizeof(line), "run %s\n", token);
    bool asked = req >= 0 && backmux_write_all(req, line, (size_t)n) == 0;
    if (req >= 0) close(req);
    struct pollfd p = {.fd = lis, .events = POLLIN};
    int conn = asked && poll(&p, 1, ACCEPT_WAIT_MS) > 0 ? accept(lis, NULL, NULL) : -1;
    (void)unlink(file);
    close(lis);
    if (conn < 0) fprintf(stderr, "backmux: error: %s %s\n", name, asked ? "did not answer" : "is not linked to this machine");
    return conn;
}

/* From a machine that links this one: the stream comes back over its link. */
static int console_back(const struct backmux_store *store, const char *name, const char *id) {
    int conn = linked_back(store, name, id);
    if (conn < 0) return 1;
    stop_on_signals();
    copy_both(STDIN_FILENO, STDOUT_FILENO, conn, conn);
    close(conn);
    return 0;
}

int linked_console_exec(const struct backmux_store *store, const char *home, const char *name, const char *id) {
    struct backmux_remote m;
    char **words = NULL, host[ALIAS_MAX_LEN + 1], script[512];
    int nw = 0;
    if (!backmux_valid_id(id) || !backmux_valid_alias(name)) {
        fprintf(stderr, "backmux: no process %s on %s\n", id, name);
        return 6;
    }
    if (backmux_remote_find(home, name, &m) != 0) return console_back(store, name, id);
    if (backmux_split_words(m.command, &words, &nw) != 0 || !nw) {
        fprintf(stderr, "backmux: cannot read the command of %s\n", name);
        return 1;
    }
    linked_host(host, sizeof(host));
    snprintf(script, sizeof(script), REMOTE_FIND_BACKMUX "exec \"$b\" remote serve --console %s --from %s", id, host);
    char **argv = calloc((size_t)nw + 2, sizeof(*argv));
    if (!argv) return 1;
    for (int i = 0; i < nw; i++) argv[i] = words[i];
    argv[nw] = script;
    execvp(argv[0], argv);
    fprintf(stderr, "backmux: cannot run %s: %s\n", argv[0], strerror(errno));
    return 127;
}

/* ---- the other way: backmux remote _reverse NAME TOKEN ID, and serve --accept */

int linked_reverse(const struct backmux_store *store, const char *home, const char *name, const char *token,
                   const char *id) {
    struct backmux_remote m;
    char **words = NULL, script[512], pname[ALIAS_MAX_LEN + 1], held[BACKMUX_PATH_MAX];
    int nw = 0;
    if (!linked_valid_token(token) || backmux_remote_find(home, name, &m) != 0 || backmux_split_words(m.command, &words, &nw) != 0 ||
        !nw)
        return 6;
    stop_on_signals();
    int w = -1, fd = open_console(store, id, &w, pname, sizeof(pname));
    /* refused: the waiting pane there is still answered, with nothing */
    snprintf(script, sizeof(script), REMOTE_FIND_BACKMUX "exec \"$b\" remote serve --accept %s%s", token,
             fd < 0 ? " --refused" : "");
    struct transport t;
    int rc = transport_start(&t, words, script, true);
    backmux_free_argv_alloc(words, nw);
    if (rc != 0) {
        if (fd >= 0 && w != fd) close(w);
        if (fd >= 0) close(fd);
        return 1;
    }
    if (fd >= 0) {
        backmux_console_tell_attached(store, id); /* its pane here leaves the map */
        bool marked = mark_held(store, id, name, "", held, sizeof(held)) == 0;
        copy_both(t.out, t.in, fd, w);
        if (marked) (void)unlink(held);
        if (w != fd) close(w);
        close(fd);
    } else {
        char sink[256];
        while (read(t.out, sink, sizeof(sink)) > 0) continue;
    }
    transport_stop(&t);
    return 0;
}

int linked_serve_accept(const struct backmux_store *store, const char *token, bool refused) {
    char file[LINKED_TOKEN_LEN + 16];
    if (!linked_valid_token(token)) return BACKMUX_EXIT_USAGE;
    snprintf(file, sizeof(file), "rev-%s.sock", token);
    int conn = linked_socket(store, file, false);
    if (conn < 0) {
        fprintf(stderr, "backmux: no workspace here waits for that console\n");
        return 1;
    }
    if (!refused) {
        stop_on_signals();
        copy_both(STDIN_FILENO, STDOUT_FILENO, conn, conn);
    }
    close(conn);
    return 0;
}
