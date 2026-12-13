/* backmux exec in a managed shell, for every shell Backmux hosts.
 *
 * The broker types one plain command into the shell's terminal:
 *
 *     BACKMUX _run ID.TOKEN
 *
 * with a leading space (kept out of shell history where the shell offers
 * that) and Enter. Every shell runs it the same way, so the helper starts
 * in the shell's live directory with its exported environment. The helper
 * (src/runtime/shell_run.c) connects back to this broker's console, trades
 * the single-use TOKEN for the request (argv, overrides, directory, input),
 * runs the program as its child, and sends the program's output and exit
 * status back in "run" requests (backmux_shell_exec_control).
 *
 * Why typing and not a hook: a prompt hook works in one shell only, and
 * anything put in a shell's environment is inherited by every program
 * started there. Nothing here changes the shell or its environment.
 *
 * A request is typed only into a shell that is idle: it has no child
 * processes, it holds the terminal's foreground, and no key has been sent
 * to it since its last Enter or Ctrl-C, so the line it reads is empty. */
#include "backmux/config.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/term.h"
#include "backmux/screen.h"
#include "shell_exec.h"

#define SHELL_OUTPUT_LIMIT (31u * 1024u * 1024u)
#define SHELL_TOKEN_BYTES 16
#define SHELL_FETCH_MS 10000   /* the token's life: the shell must run the command by then */
#define SHELL_CHECK_MS 500     /* how often a running helper is checked for */

struct capture {
    char *data;
    size_t len, cap;
};

struct backmux_shell_exec {
    char id[ID_STR_LEN];
    char token[2 * SHELL_TOKEN_BYTES + 1];
    char *request;              /* the exec request's JSON, until the helper fetches it */
    struct capture out, err;
    void *client;
    uint64_t generation;
    pid_t pid;
    bool job_foreground;
    bool active, fetched, detached, report, overflow, dirty;
    uint64_t deadline, next_check;
    int status;
    const char *error;
};

static uint64_t steady_ms(void) {
    struct timespec ts = {0};
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000 + (uint64_t)ts.tv_nsec / 1000000;
}

struct backmux_shell_exec *backmux_shell_exec_prepare(int argc, char **argv, const char *id) {
    if (!id || !backmux_argv_is_hosting_shell(argc, argv)) return NULL;
    struct backmux_shell_exec *shell = calloc(1, sizeof(*shell));
    if (shell) snprintf(shell->id, sizeof(shell->id), "%s", id);
    return shell;
}

void backmux_shell_exec_free(struct backmux_shell_exec *shell) {
    if (!shell) return;
    free(shell->request);
    free(shell->out.data);
    free(shell->err.data);
    free(shell);
}

/* A stopped or terminated job can leave mouse reporting active. Restore
 * the terminal before feeding the shell's first output to the screen. */
const char *backmux_shell_restore(struct backmux_shell_exec *shell, int master, pid_t pid,
                                  const struct backmux_screen *screen) {
    if (!shell || pid <= 1) return NULL;
    pid_t group = tcgetpgrp(master);
    if (group <= 0) return NULL;
    bool returning = shell->job_foreground && group == pid;
    shell->job_foreground = group != pid;
    if (!returning) return NULL;
    struct backmux_screen_modes modes;
    backmux_screen_modes(screen, &modes);
    if (modes.mouse == BACKMUX_MOUSE_NONE) return NULL;
    static const char reset[] = "\033[?1049l\033[?1000l\033[?1002l\033[?1003l\033[?1006l\033[?1015l\033[?1004l\033[?25h";
    return modes.alt_screen ? reset : reset + sizeof("\033[?1049l") - 1;
}

/* A pane can send a report before it receives the mode reset. Only
 * discard complete mouse frames, never a key or a paste containing one. */
bool backmux_shell_stale_mouse(const struct backmux_shell_exec *shell, int master, pid_t pid,
                               const struct backmux_screen *screen, const unsigned char *data, size_t len) {
    if (!shell || len < 6 || data[0] != 27 || data[1] != '[') return false;
    size_t i = 0;
    while (i < len) {
        if (len - i < 6 || data[i++] != 27 || data[i++] != '[') return false;
        if (data[i] == 'M') {
            i += 4;
            continue;
        }
        if (data[i++] != '<') return false;
        while (i < len && (isdigit(data[i]) || data[i] == ';')) i++;
        if (i == len || (data[i] != 'M' && data[i] != 'm')) return false;
        i++;
    }
    struct backmux_screen_modes modes;
    backmux_screen_modes(screen, &modes);
    return modes.mouse == BACKMUX_MOUSE_NONE || (shell->job_foreground && tcgetpgrp(master) == pid);
}

/* Keys sent to the shell: the line it reads is empty again after Enter,
 * Ctrl-C or Ctrl-U, and holds text after anything else. A continuation
 * prompt (Enter inside an open quote) is not seen: a command typed there
 * joins the open line, and the execution ends at its fetch deadline. */
void backmux_shell_exec_key(struct backmux_shell_exec *shell, int master, pid_t pid, const void *buf, size_t n) {
    if (!shell || n == 0 || shell->active || pid <= 1 || tcgetpgrp(master) != pid) return;
    const unsigned char *b = buf;
    unsigned char last = b[n - 1];
    /* the terminal's answer to a prompt's query - a cursor position, device
     * attributes or status, an OSC or DCS string - leaves the line as it was */
    if (n > 2 && b[0] == 0x1b && (b[1] == ']' || b[1] == 'P' || (b[1] == '[' && (last == 'R' || last == 'c' || last == 'n'))))
        return;
    shell->dirty = !(last == '\r' || last == '\n' || last == 0x03 || last == 0x15);
}

static void finish(struct backmux_shell_exec *shell, const char *error, int status) {
    if (!shell->active) return;
    shell->error = error;
    shell->status = status;
    shell->active = false;
    shell->token[0] = '\0';
    free(shell->request);
    shell->request = NULL;
    if (shell->client) shell->report = true;
}

int64_t backmux_shell_exec_timeout(const struct backmux_shell_exec *shell, int64_t timeout) {
    if (shell && shell->report) return 0; /* a result to send */
    if (!shell || !shell->active) return timeout;
    uint64_t now = steady_ms(), due = shell->fetched ? shell->next_check : shell->deadline;
    int64_t in = due > now ? (int64_t)(due - now) : 0;
    return timeout < 0 || in < timeout ? in : timeout;
}

static int have_child(pid_t child, void *state) {
    (void)child;
    *(bool *)state = true;
    return 1;
}

/* The deadline for the helper to fetch the request, and, once it has, a
 * check that it still runs: a helper killed before it sent a status leaves
 * the shell with no child. */
void backmux_shell_exec_pump(struct backmux_shell_exec *shell) {
    if (!shell || !shell->active) return;
    uint64_t now = steady_ms();
    if (!shell->fetched) {
        if (now >= shell->deadline) finish(shell, "the shell did not run the execution request", 0);
        return;
    }
    if (shell->detached || now < shell->next_check) return;
    shell->next_check = now + SHELL_CHECK_MS;
    bool child = false;
    if (backmux_proc_for_each_child(shell->pid, have_child, &child) == 0 && !child)
        finish(shell, "the execution ended without an exit status", 0);
}

bool backmux_shell_exec_result(struct backmux_shell_exec *shell, struct backmux_shell_result *result) {
    if (!shell || !shell->report) return false;
    *result = (struct backmux_shell_result){.client = shell->client, .generation = shell->generation,
                                            .status = shell->status, .error = shell->error,
                                            .out = shell->out.data, .err = shell->err.data,
                                            .out_size = shell->out.len, .err_size = shell->err.len};
    if (shell->overflow && !result->error) result->error = "command output exceeded the capture limit";
    shell->client = NULL;
    shell->report = false;
    return true;
}

static bool new_token(char *out, size_t n) {
    unsigned char bytes[SHELL_TOKEN_BYTES];
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    size_t got = 0;
    while (got < sizeof(bytes)) {
        ssize_t r = read(fd, bytes + got, sizeof(bytes) - got);
        if (r > 0) got += (size_t)r;
        else if (r < 0 && errno == EINTR) continue;
        else break;
    }
    close(fd);
    bool ok = got == sizeof(bytes);
    if (ok) backmux_hex_encode(bytes, sizeof(bytes), out, n);
    return ok;
}

/* The command typed into the shell. The path is quoted only when it needs
 * to be. Inside single quotes a path holds no quote, backslash (fish reads
 * escapes there), ! (csh history) or control character: those single
 * quotes then mean the same in every shell Backmux hosts. */
static char *typed_command(const struct backmux_shell_exec *shell) {
    char self[BACKMUX_PATH_MAX], *line = NULL;
    if (backmux_resolve_self_executable_path(NULL, self, sizeof(self)) != 0) return NULL;
    for (const unsigned char *c = (const unsigned char *)self; *c; c++)
        if (*c < 0x20 || *c == 0x7f || *c == '\'' || *c == '\\' || *c == '!') return NULL;
    bool plain = strspn(self, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789/._-+") == strlen(self);
    if (asprintf(&line, plain ? " %s _run %s.%s\r" : " '%s' _run %s.%s\r", self, shell->id, shell->token) < 0)
        return NULL;
    return line;
}

const char *backmux_shell_exec_submit(struct backmux_shell_exec *shell, pid_t pid, int master,
                                      backmux_shell_type_fn type, void *type_ctx, bool detached,
                                      const char *request, void *client, uint64_t generation) {
    if (!shell || pid <= 1) return "no supported hosting shell";
    if (shell->active || shell->report) return "a shell execution is already pending";
    bool child = false;
    if (backmux_proc_for_each_child(pid, have_child, &child) != 0) return "could not observe the shell's children";
    if (child) return "shell has child processes";
    if (tcgetpgrp(master) != pid) return "the shell is not at its prompt";
    if (shell->dirty) return "the shell's command line holds text";
    char **argv;
    int argc;
    if (backmux_proc_argv(pid, &argv, &argc) != 0) return "could not observe the hosting shell";
    bool supported = backmux_argv_is_hosting_shell(argc, argv);
    backmux_free_argv_alloc(argv, argc);
    if (!supported) return "no supported hosting shell";
    if (!new_token(shell->token, sizeof(shell->token))) return "could not make an execution token";
    char *line = typed_command(shell);
    free(shell->request);
    shell->request = strdup(request);
    if (!line || !shell->request || type(type_ctx, line, strlen(line)) != 0) {
        free(line);
        free(shell->request);
        shell->request = NULL;
        shell->token[0] = '\0';
        return "could not type the request into the shell";
    }
    free(line);
    shell->out.len = shell->err.len = 0;
    shell->error = NULL;
    shell->status = 0;
    shell->overflow = shell->fetched = false;
    shell->active = true;
    shell->pid = pid;
    shell->deadline = steady_ms() + SHELL_FETCH_MS;
    shell->detached = detached;
    shell->client = client;
    shell->generation = generation;
    return NULL;
}

static bool append(struct backmux_shell_exec *shell, struct capture *out, const char *hex) {
    size_t n = strlen(hex);
    if (n % 2) return false;
    if (n / 2 > SHELL_OUTPUT_LIMIT - out->len) {
        shell->overflow = true;
        return true;
    }
    if (out->len + n / 2 > out->cap) {
        size_t cap = out->cap ? out->cap : 65536;
        while (cap < out->len + n / 2) cap *= 2;
        char *next = realloc(out->data, cap);
        if (!next) {
            shell->overflow = true;
            return true;
        }
        out->data = next, out->cap = cap;
    }
    for (size_t i = 0; i < n; i += 2) {
        int hi = backmux_console_hex_value((unsigned char)hex[i]), lo = backmux_console_hex_value((unsigned char)hex[i + 1]);
        if (hi < 0 || lo < 0) return false;
        out->data[out->len++] = (char)(hi << 4 | lo);
    }
    return true;
}

/* The token compared in time that does not depend on where it differs. */
static bool same_token(const char *a, const char *b, size_t n) {
    unsigned char diff = 0;
    for (size_t i = 0; i < n; i++) diff |= (unsigned char)(a[i] ^ b[i]);
    return diff == 0;
}

/* A "run" request from the helper: "token=T" fetches the request (a
 * detached execution is then reported started), "token=T stream=o|e" with
 * hex output after the first line adds to stdout or stderr, and
 * "token=T status=N" ends it. The token is compared in full, and is gone
 * once the execution ends. */
char *backmux_shell_exec_control(struct backmux_shell_exec *shell, const char *args, const char *body) {
    const char *token = backmux_console_kv_get(args, "token");
    size_t len = token ? strcspn(token, " ") : 0;
    if (!shell || !shell->active || !shell->token[0] || len != strlen(shell->token) ||
        !same_token(token, shell->token, len))
        return strdup("error no execution waits for this token\n");
    const char *stream = backmux_console_kv_get(args, "stream"), *status = backmux_console_kv_get(args, "status");
    char *reply = NULL;
    if (!stream && !status) {
        if (shell->fetched || asprintf(&reply, "ok detach=%d\n%s", shell->detached, shell->request) < 0)
            return strdup("error the request was fetched already\n");
        shell->fetched = true;
        shell->next_check = steady_ms() + SHELL_CHECK_MS;
        if (shell->detached) finish(shell, NULL, 0);
        return reply;
    }
    if (!shell->fetched) return strdup("error the request was not fetched\n");
    if (stream) {
        if (!append(shell, *stream == 'e' ? &shell->err : &shell->out, body))
            return strdup("error invalid output\n");
        return strdup("ok\n");
    }
    char *end;
    long n = strtol(status, &end, 10);
    if (end == status || (*end && *end != ' ') || n < 0 || n > 255) return strdup("error invalid status\n");
    finish(shell, NULL, (int)n);
    return strdup("ok\n");
}
