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
 * _console NAME ID GEN (linked_relay.c), which runs backmux remote serve
 * --console ID --from HOST --gen GEN there over the machine's command.
 * serve holds the process's console (linked_held.c).
 *
 * From a machine that links this one: that machine has the command, so it
 * opens the stream. _console here listens on <store>/links/rev-TOKEN.sock
 * and asks backmux remote serve --link (linked_machines.c) through
 * <store>/links/FROM.sock to send "open TOKEN ID GEN 0|1" up the link (1: a
 * resume). The link there runs backmux remote _reverse NAME TOKEN ID GEN
 * [--resume], which runs backmux remote serve --accept TOKEN here over the
 * machine's command, and holds the console as serve --console does; serve
 * --accept connects to the waiting socket. */

#define ACCEPT_WAIT_MS 20000

static volatile sig_atomic_t stopping;
static void on_stop(int sig) {
    (void)sig;
    stopping = 1;
}

/* A signal (the connection's end: SIGHUP from sshd, SIGTERM) stops the
 * copy. */
static void stop_on_signals(void) {
    struct sigaction sa = {.sa_handler = on_stop};
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGTERM, &sa, NULL);
    (void)sigaction(SIGINT, &sa, NULL);
    (void)sigaction(SIGHUP, &sa, NULL);
    (void)signal(SIGPIPE, SIG_IGN);
}

void linked_copy_both(int a_in, int a_out, int b_in, int b_out) {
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

int linked_serve_console(const struct backmux_store *store, int argc, char **argv) {
    const char *id = argc > 0 ? argv[0] : "", *from = NULL, *gen = NULL;
    bool resume = false;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--from") && i + 1 < argc) from = argv[++i];
        else if (!strcmp(argv[i], "--gen") && i + 1 < argc) gen = argv[++i];
        else if (!strcmp(argv[i], "--resume")) resume = true;
        else return BACKMUX_EXIT_USAGE;
    }
    if (!from || !gen) return BACKMUX_EXIT_USAGE;
    char addr[64] = "";
    const char *ssh = getenv("SSH_CONNECTION");
    if (ssh) snprintf(addr, sizeof(addr), "%.*s", (int)strcspn(ssh, " "), ssh);
    return linked_hold(store, id, from, addr, gen, resume, STDIN_FILENO, STDOUT_FILENO);
}

/* ---- the stream back -------------------------------------------------------- */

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

int linked_back(const struct backmux_store *store, const char *name, const char *id, const char *gen, bool resume) {
    char token[LINKED_TOKEN_LEN + 1], file[LINKED_TOKEN_LEN + 16], ask[ALIAS_MAX_LEN + 8], line[96], now[ALIAS_MAX_LEN + 1];
    if (backmux_link_renamed(store, name, now, sizeof(now))) name = now; /* backmux remote rename */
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
    int n = id && gen ? snprintf(line, sizeof(line), "open %s %s %s %d\n", token, id, gen, resume ? 1 : 0)
            : id      ? snprintf(line, sizeof(line), "files %s %s\n", token, id)
                      : snprintf(line, sizeof(line), "run %s\n", token);
    bool asked = req >= 0 && backmux_write_all(req, line, (size_t)n) == 0;
    if (req >= 0) close(req);
    struct pollfd p = {.fd = lis, .events = POLLIN};
    int conn = asked && poll(&p, 1, ACCEPT_WAIT_MS) > 0 ? accept(lis, NULL, NULL) : -1;
    (void)unlink(file);
    close(lis);
    if (conn < 0) fprintf(stderr, "backmux: error: %s %s\n", name, asked ? "did not answer" : "is not linked to this machine");
    return conn;
}

/* ---- the other way: backmux remote _reverse NAME TOKEN ID, and serve --accept */

int linked_reverse(const struct backmux_store *store, const char *home, int argc, char **argv) {
    if (argc != 4 && !(argc == 5 && !strcmp(argv[4], "--resume"))) return BACKMUX_EXIT_USAGE;
    const char *name = argv[0], *token = argv[1], *id = argv[2], *gen = argv[3];
    bool files = !strcmp(gen, "--files"); /* the process's recording (linked_files.c), not its console */
    struct backmux_remote m;
    char **words = NULL, script[512];
    int nw = 0;
    if (!linked_valid_token(token) || backmux_remote_find(home, name, &m) != 0 || backmux_split_words(m.command, &words, &nw) != 0 ||
        !nw)
        return 6;
    snprintf(script, sizeof(script), REMOTE_FIND_BACKMUX "exec \"$b\" remote serve --accept %s", token);
    struct transport t;
    int rc = transport_start(&t, words, script, true);
    backmux_free_argv_alloc(words, nw);
    if (rc != 0) return 1;
    rc = files ? linked_files_serve(store, id, t.out, t.in) : linked_hold(store, id, name, "", gen, argc == 5, t.out, t.in);
    transport_stop(&t);
    return rc;
}

int linked_serve_accept(const struct backmux_store *store, const char *token) {
    char file[LINKED_TOKEN_LEN + 16];
    if (!linked_valid_token(token)) return BACKMUX_EXIT_USAGE;
    snprintf(file, sizeof(file), "rev-%s.sock", token);
    int conn = linked_socket(store, file, false);
    if (conn < 0) {
        fprintf(stderr, "backmux: no workspace here waits for that console\n");
        return 1;
    }
    stop_on_signals();
    linked_copy_both(STDIN_FILENO, STDOUT_FILENO, conn, conn);
    close(conn);
    return 0;
}
