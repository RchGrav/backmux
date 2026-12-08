#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* runtime/linked_commands.c - a command whose target is NAME@MACHINE, where
 * MACHINE links this one and this machine has no command that reaches it
 * (docs/linked-workspaces.md, section 11, rule 2). The command runs on
 * MACHINE over the link: this process asks for a stream back with "run
 * TOKEN" (linked_back, in linked_streams.c), and MACHINE's link runs
 * backmux remote _run NAME TOKEN, which connects through serve --accept.
 *
 * Over the stream, this side sends the command's words, each as "a LEN\n"
 * and LEN bytes, then "go\n"; before them, "s LEN\n" and LEN bytes give a
 * message's sender (linked_msgs.c), which the command there gets as
 * BACKMUX_LINK_SENDER. The other side runs backmux with them, with
 * standard input from /dev/null, and sends "o LEN\n" and LEN bytes of
 * standard output, "e LEN\n" and LEN bytes of standard error, and last
 * "x CODE\n", its exit status. */

#define MAX_WORDS 256
#define MAX_WORD 65536
#define REQUEST_WAIT_MS 20000

/* n bytes; -1 at the end of the stream, an error, or no data in wait_ms (-1:
 * no limit). */
static int read_full(int fd, void *buf, size_t n, int wait_ms) {
    char *at = buf;
    while (n) {
        struct pollfd p = {.fd = fd, .events = POLLIN};
        int ready = poll(&p, 1, wait_ms);
        if (ready < 0 && errno == EINTR) continue;
        if (ready <= 0) return -1;
        ssize_t r = read(fd, at, n);
        if (r < 0 && (errno == EINTR || errno == EAGAIN)) continue;
        if (r <= 0) return -1;
        at += r, n -= (size_t)r;
    }
    return 0;
}

/* One header line ("k NUMBER"): its letter and number. */
static int read_header(int fd, char *kind, long *number, int wait_ms) {
    char line[40];
    size_t n = 0;
    while (n < sizeof(line) - 1) {
        if (read_full(fd, line + n, 1, wait_ms) != 0) return -1;
        if (line[n] == '\n') break;
        n++;
    }
    line[n] = '\0';
    if (!strcmp(line, "go")) {
        *kind = 'g', *number = 0;
        return 0;
    }
    char *end;
    if (n < 3 || line[1] != ' ') return -1;
    *kind = line[0];
    *number = strtol(line + 2, &end, 10);
    return *end == '\0' && *number >= 0 ? 0 : -1;
}

static int send_frame(int fd, char kind, const char *data, size_t n) {
    char head[40];
    int k = snprintf(head, sizeof(head), "%c %zu\n", kind, n);
    return backmux_write_all(fd, head, (size_t)k) == 0 && (n == 0 || backmux_write_all(fd, data, n) == 0) ? 0 : -1;
}

/* ---- here: the command, run on the machine that links this one ----------- */

int linked_words_back(const struct backmux_store *store, const char *machine, char **words, int n, const char *sender,
                      bool quiet) {
    int fd = linked_back(store, machine, NULL, NULL, false);
    if (fd < 0) return -1;
    (void)signal(SIGPIPE, SIG_IGN);
    bool sent = !sender || send_frame(fd, 's', sender, strlen(sender)) == 0;
    for (int i = 0; i < n && sent; i++) sent = send_frame(fd, 'a', words[i], strlen(words[i])) == 0;
    if (sent) sent = backmux_write_all(fd, "go\n", 3) == 0;
    char buf[16384], kind;
    long number;
    while (sent && read_header(fd, &kind, &number, -1) == 0) {
        if (kind == 'x') {
            close(fd);
            return (int)number;
        }
        if (kind != 'o' && kind != 'e') break;
        for (long left = number; left > 0;) {
            size_t chunk = (size_t)left < sizeof(buf) ? (size_t)left : sizeof(buf);
            if (read_full(fd, buf, chunk, -1) != 0) goto ended;
            if (!quiet) (void)backmux_write_all(kind == 'o' ? STDOUT_FILENO : STDERR_FILENO, buf, chunk);
            left -= (long)chunk;
        }
    }
ended:
    close(fd);
    if (!quiet) fprintf(stderr, "backmux: error: the connection to %s ended before the command did\n", machine);
    return 1;
}

int linked_command_back(const struct backmux_store *store, const char *machine, const char *verb, int argc, char **argv,
                        int target, const char *name) {
    bool terminal = false;
    if (!linked_verb_forwarded(verb, &terminal) || terminal) {
        fprintf(stderr,
                "backmux: error: %s needs a terminal on %s, and this machine has no command that reaches it: "
                "attach %s@%s from the Record Manager, or add the machine with backmux remote add %s -- ssh HOST\n",
                verb, machine, name, machine, machine);
        return BACKMUX_EXIT_USAGE;
    }
    char **words = calloc((size_t)argc + 1, sizeof(*words));
    if (!words) return 1;
    words[0] = (char *)verb;
    for (int i = 0; i < argc; i++) words[i + 1] = i == target ? (char *)name : argv[i];
    int rc = linked_words_back(store, machine, words, argc + 1, NULL, false);
    free(words);
    return rc < 0 ? 1 : rc;
}

/* ---- there: backmux remote _run NAME TOKEN --------------------------------- */

/* The words of the request: a NULL-ended list after a "backmux" slot, or
 * NULL; and the sender, when it gives one. */
static char **read_request(int fd, int *count, char *sender, size_t sn) {
    char **words = calloc(MAX_WORDS + 2, sizeof(*words));
    char kind;
    long number;
    int n = 0;
    if (!words) return NULL;
    words[n++] = "backmux";
    while (read_header(fd, &kind, &number, REQUEST_WAIT_MS) == 0) {
        if (kind == 'g' && n > 1) {
            *count = n;
            return words;
        }
        if (kind == 's' && n == 1 && (size_t)number < sn) {
            if (read_full(fd, sender, (size_t)number, REQUEST_WAIT_MS) != 0) break;
            sender[number] = '\0';
            continue;
        }
        if (kind != 'a' || number > MAX_WORD || n > MAX_WORDS) break;
        char *word = malloc((size_t)number + 1);
        if (!word || read_full(fd, word, (size_t)number, REQUEST_WAIT_MS) != 0) {
            free(word);
            break;
        }
        word[number] = '\0';
        words[n++] = word;
    }
    for (int i = 1; i < n; i++) free(words[i]);
    free(words);
    return NULL;
}

/* Runs backmux with words and sends what it writes, then its exit status. A
 * stream that ends first ends the command. */
static int run_words(char **words, const char *sender, int in, int out) {
    char self[BACKMUX_PATH_MAX];
    int o[2] = {-1, -1}, e[2] = {-1, -1};
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0 || pipe(o) != 0 || pipe(e) != 0) return 1;
    pid_t pid = fork();
    if (pid == 0) {
        int null = open("/dev/null", O_RDONLY);
        if (null >= 0) dup2(null, STDIN_FILENO);
        dup2(o[1], STDOUT_FILENO), dup2(e[1], STDERR_FILENO);
        (void)signal(SIGPIPE, SIG_DFL);
        if (sender[0]) (void)setenv("BACKMUX_LINK_SENDER", sender, 1);
        else (void)unsetenv("BACKMUX_LINK_SENDER");
        execv(self, words);
        _exit(127);
    }
    close(o[1]), close(e[1]);
    if (pid < 0) {
        close(o[0]), close(e[0]);
        return 1;
    }
    char buf[16384];
    int fds[2] = {o[0], e[0]};
    bool open_[2] = {true, true}, gone = false;
    while ((open_[0] || open_[1]) && !gone) {
        struct pollfd p[3] = {{.fd = open_[0] ? fds[0] : -1, .events = POLLIN},
                              {.fd = open_[1] ? fds[1] : -1, .events = POLLIN},
                              {.fd = in, .events = POLLIN}};
        if (poll(p, 3, -1) < 0) {
            if (errno == EINTR) continue;
            break;
        }
        for (int k = 0; k < 2; k++) {
            if (!p[k].revents) continue;
            ssize_t r = read(fds[k], buf, sizeof(buf));
            if (r > 0 && send_frame(out, k ? 'e' : 'o', buf, (size_t)r) != 0) gone = true;
            if (r == 0 || (r < 0 && errno != EINTR && errno != EAGAIN)) open_[k] = false;
        }
        if (p[2].revents) gone = true; /* the person stopped it there: the stream ended */
    }
    if (gone) (void)kill(pid, SIGTERM);
    close(fds[0]), close(fds[1]);
    int status = 0;
    while (waitpid(pid, &status, 0) < 0 && errno == EINTR) continue;
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + (WIFSIGNALED(status) ? WTERMSIG(status) : 0);
}

int linked_run_back(const char *home, const char *name, const char *token) {
    struct backmux_remote m;
    char **cmd = NULL, script[512];
    int nc = 0;
    if (!linked_valid_token(token) || backmux_remote_find(home, name, &m) != 0 || backmux_split_words(m.command, &cmd, &nc) != 0 ||
        !nc)
        return 6;
    (void)signal(SIGPIPE, SIG_IGN);
    snprintf(script, sizeof(script), REMOTE_FIND_BACKMUX "exec \"$b\" remote serve --accept %s", token);
    struct transport t;
    int rc = transport_start(&t, cmd, script, true);
    backmux_free_argv_alloc(cmd, nc);
    if (rc != 0) return 1;
    int count = 0;
    char sender[LINKED_SENDER_MAX] = "";
    char **words = read_request(t.out, &count, sender, sizeof(sender));
    bool terminal = true;
    /* remote _open WHAT FROM NAME (linked_open.c): with the name this
     * machine has for the one that asks, never one it gives */
    bool open_pane = words && count == 6 && !strcmp(words[1], "remote") && !strcmp(words[2], "_open");
    if (open_pane) {
        char *open_words[] = {"backmux", "remote", "_open", (char *)name, words[3], words[4], words[5], NULL};
        char code[24];
        int k = snprintf(code, sizeof(code), "x %d\n", run_words(open_words, sender, t.out, t.in));
        (void)backmux_write_all(t.in, code, (size_t)k);
    } else if (words && linked_verb_forwarded(words[1], &terminal) && !terminal) {
        char code[24];
        int k = snprintf(code, sizeof(code), "x %d\n", run_words(words, sender, t.out, t.in));
        (void)backmux_write_all(t.in, code, (size_t)k);
    } else if (words) {
        static const char refused[] = "backmux: error: that command does not run over a link\n";
        (void)send_frame(t.in, 'e', refused, sizeof(refused) - 1);
        (void)backmux_write_all(t.in, "x 2\n", 4);
    }
    for (int i = 1; words && i < count; i++) free(words[i]);
    free(words);
    /* the last frame reaches the other side before the command there ends */
    close(t.in), t.in = -1;
    char sink[256];
    struct pollfd p = {.fd = t.out, .events = POLLIN};
    while (poll(&p, 1, 5000) > 0 && read(t.out, sink, sizeof(sink)) > 0) continue;
    transport_stop(&t);
    return 0;
}
