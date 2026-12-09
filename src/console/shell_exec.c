/* A Bash prompt hook reports readiness over a dedicated pipe. The shell
 * reads requests from another pipe and resolves them in its own context. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/term.h"
#include "shell_exec.h"

enum { SHELL_COMMAND, SHELL_STATUS, SHELL_STDOUT, SHELL_STDERR, SHELL_CHANNELS };
#define SHELL_OUTPUT_LIMIT (31u * 1024u * 1024u)

struct capture {
    char *data;
    size_t len, cap;
};

struct backmux_shell_exec {
    int channels[SHELL_CHANNELS][2], child_fd[SHELL_CHANNELS];
    char *prompt;
    char *pending;
    size_t sent, size;
    struct capture out, err;
    void *client;
    uint64_t generation;
    bool ready, active, detached, report, overflow, waiting_for_read, disabled;
    uint64_t submit_deadline;
    char status_line[8];
    size_t status_used;
    int status;
    const char *error;
};

static int broker_end(int channel) { return channel == SHELL_COMMAND ? 1 : 0; }

static uint64_t steady_ms(void) {
    struct timespec ts = {0};
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000 + (uint64_t)ts.tv_nsec / 1000000;
}

static void close_end(int *fd) {
    if (*fd >= 0) close(*fd);
    *fd = -1;
}

/* The hook reaches bash through its environment, the only way in before
 * its startup files run, and leaves it at the first prompt (export -n in
 * the hook): bash keeps it as a shell variable, so it still runs at each
 * prompt, and nothing started from the prompt inherits it. Why: an
 * inherited hook writes to this shell's pipes by descriptor number from
 * every program started here - other shells, agents, a daemon such as
 * Codex's app server - where the number is closed or names another file. */
static int shell_child(void *ctx) {
    struct backmux_shell_exec *shell = ctx;
    for (int i = 0; i < SHELL_CHANNELS; i++)
        if (fcntl(shell->child_fd[i], F_SETFD, 0) != 0) return -1;
    return setenv("PROMPT_COMMAND", shell->prompt, 1);
}

/* The inherited PROMPT_COMMAND, cut before the prompt hook of the Backmux
 * shell that started this one. That hook writes to the other shell's pipes
 * by descriptor number. In this shell the number is closed ("bash: 11: Bad
 * file descriptor" at each prompt) or names another file. Text after the
 * hook comes from that shell's startup files, which run again here. */
static char *inherited_prompt(void) {
    const char *existing = getenv("PROMPT_COMMAND");
    char *own = strdup(existing ? existing : "");
    if (!own) return NULL;
    char *hook = strstr(own, "__backmux_dispatch() {");
    if (hook) *hook = '\0';
    size_t n = strlen(own);
    while (n && own[n - 1] == '\n') own[--n] = '\0';
    return own;
}

static const char *program_name(const char *program) {
    const char *slash = strrchr(program, '/');
    const char *name = slash ? slash + 1 : program;
    return name[0] == '-' ? name + 1 : name;
}

struct backmux_shell_exec *backmux_shell_exec_prepare(struct backmux_term_spawn *spawn, int argc, char **argv) {
    if (!backmux_argv_is_hosting_shell(argc, argv) || strcmp(program_name(argv[0]), "bash")) return NULL;
    struct backmux_shell_exec *shell = calloc(1, sizeof(*shell));
    if (!shell) return NULL;
    for (int i = 0; i < SHELL_CHANNELS; i++)
        shell->channels[i][0] = shell->channels[i][1] = -1;
    for (int i = 0; i < SHELL_CHANNELS; i++) {
        if (backmux_cloexec_pipe(shell->channels[i]) != 0) goto failed;
        shell->child_fd[i] = shell->channels[i][1 - broker_end(i)];
        int fd = shell->channels[i][broker_end(i)];
        int flags = fcntl(fd, F_GETFL);
        if (flags < 0 || fcntl(fd, F_SETFL, flags | O_NONBLOCK) != 0) goto failed;
    }
    char *existing = inherited_prompt();
    if (!existing) goto failed;
    int made = asprintf(&shell->prompt,
                 "%s%s__backmux_dispatch() { local __backmux_request; "
                 "builtin printf 'q\\n' >&%d; "
                 "IFS= builtin read -r -u %d __backmux_request && builtin eval \"$__backmux_request\"; }; "
                 "builtin export -n PROMPT_COMMAND; builtin printf 'p\\n' >&%d",
                 existing, *existing ? "\n" : "",
                 shell->child_fd[SHELL_STATUS], shell->child_fd[SHELL_COMMAND], shell->child_fd[SHELL_STATUS]);
    free(existing);
    if (made < 0) goto failed;
    spawn->prepare_child = shell_child;
    spawn->context = shell;
    return shell;
failed:
    backmux_shell_exec_free(shell);
    return NULL;
}

void backmux_shell_exec_parent(struct backmux_shell_exec *shell) {
    if (!shell) return;
    for (int i = 0; i < SHELL_CHANNELS; i++) close_end(&shell->channels[i][1 - broker_end(i)]);
}

void backmux_shell_exec_free(struct backmux_shell_exec *shell) {
    if (!shell) return;
    for (int i = 0; i < SHELL_CHANNELS; i++)
        for (int end = 0; end < 2; end++) close_end(&shell->channels[i][end]);
    free(shell->prompt);
    free(shell->pending);
    free(shell->out.data);
    free(shell->err.data);
    free(shell);
}

void backmux_shell_exec_key(struct backmux_shell_exec *shell) {
    if (shell) shell->ready = false;
}

int backmux_shell_exec_poll(const struct backmux_shell_exec *shell, struct pollfd *fds) {
    if (!shell) return 0;
    int count = 0;
    for (int i = 0; i < SHELL_CHANNELS; i++) {
        if (i == SHELL_COMMAND && (!shell->pending || shell->waiting_for_read)) continue;
        fds[count++] = (struct pollfd){.fd = shell->channels[i][broker_end(i)],
                                     .events = i == SHELL_COMMAND ? POLLOUT : POLLIN};
    }
    return count;
}

static void fail(struct backmux_shell_exec *shell, const char *why) {
    if (shell->active && shell->client) {
        shell->error = why;
        shell->report = true;
    }
    shell->active = shell->ready = false;
    free(shell->pending);
    shell->pending = NULL;
}

static void flush_request(struct backmux_shell_exec *shell) {
    int fd = shell->channels[SHELL_COMMAND][1];
    if (!shell->pending || shell->waiting_for_read) return;
    while (shell->sent < shell->size) {
        ssize_t n = write(fd, shell->pending + shell->sent, shell->size - shell->sent);
        if (n > 0) shell->sent += (size_t)n;
        else if (n < 0 && errno == EINTR) continue;
        else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return;
        else {
            close_end(&shell->channels[SHELL_COMMAND][1]);
            fail(shell, "could not submit the shell request");
            return;
        }
    }
    free(shell->pending);
    shell->pending = NULL;
}

static void take_output(struct backmux_shell_exec *shell, struct capture *out, int channel) {
    int *fd = &shell->channels[channel][0];
    if (*fd < 0) return;
    char buf[8192];
    ssize_t n = 0;
    for (unsigned reads = 0; reads < 128 && (n = read(*fd, buf, sizeof(buf))) > 0; reads++) {
        if (!shell->active || shell->detached || shell->overflow) continue;
        if ((size_t)n > SHELL_OUTPUT_LIMIT - out->len) {
            shell->overflow = true;
            continue;
        }
        size_t need = out->len + (size_t)n;
        if (need > out->cap) {
            size_t cap = out->cap ? out->cap * 2 : sizeof(buf);
            if (cap < need) cap = need;
            char *next = realloc(out->data, cap);
            if (!next) {
                shell->overflow = true;
                continue;
            }
            out->data = next;
            out->cap = cap;
        }
        memcpy(out->data + out->len, buf, (size_t)n);
        out->len = need;
    }
    if (n == 0 || (n < 0 && errno != EAGAIN && errno != EINTR)) close_end(fd);
}

static void mark(struct backmux_shell_exec *shell) {
    char *line = shell->status_line;
    line[shell->status_used] = '\0';
    if (!strcmp(line, "p") && !shell->active) {
        shell->ready = true;
    } else if (!strcmp(line, "q")) {
        if (shell->active && shell->waiting_for_read) {
            shell->waiting_for_read = false;
            flush_request(shell);
        } else if (!shell->active) {
            (void)backmux_write_all(shell->channels[SHELL_COMMAND][1], ":\n", 2);
        }
    } else if (!strcmp(line, "s") && shell->active && shell->detached) {
        shell->report = true;
    } else if (line[0] == 'd' && shell->active) {
        char *end;
        long status = strtol(line + 1, &end, 10);
        if (end == line + 1 || *end || status < 0 || status > 255) return;
        take_output(shell, &shell->out, SHELL_STDOUT);
        take_output(shell, &shell->err, SHELL_STDERR);
        shell->status = shell->detached ? 0 : (int)status;
        shell->active = false;
        if (shell->client) shell->report = true;
    }
}

void backmux_shell_exec_pump(struct backmux_shell_exec *shell) {
    if (!shell) return;
    flush_request(shell);
    take_output(shell, &shell->out, SHELL_STDOUT);
    take_output(shell, &shell->err, SHELL_STDERR);
    int *fd = &shell->channels[SHELL_STATUS][0];
    if (*fd < 0) return;
    char buf[64];
    ssize_t n;
    while ((n = read(*fd, buf, sizeof(buf))) > 0) {
        for (ssize_t i = 0; i < n; i++) {
            if (buf[i] == '\n') {
                mark(shell);
                shell->status_used = 0;
            } else if (shell->status_used + 1 < sizeof(shell->status_line))
                shell->status_line[shell->status_used++] = buf[i];
        }
    }
    if (n == 0 || (n < 0 && errno != EAGAIN && errno != EINTR)) {
        close_end(fd);
        fail(shell, "the shell integration closed during execution");
    }
    if (shell->active && shell->waiting_for_read && steady_ms() >= shell->submit_deadline) {
        shell->disabled = true;
        fail(shell, "the hosting shell did not receive the execution request");
    }
}

bool backmux_shell_exec_result(struct backmux_shell_exec *shell, struct backmux_shell_result *result) {
    if (!shell || !shell->report) return false;
    *result = (struct backmux_shell_result){.client = shell->client, .generation = shell->generation,
                                        .status = shell->status, .error = shell->error,
                                        .out = shell->out.data, .err = shell->err.data,
                                        .out_size = shell->out.len, .err_size = shell->err.len};
    if (shell->overflow) result->error = "command output exceeded the capture limit";
    shell->client = NULL;
    shell->report = false;
    return true;
}

static void put_word(FILE *f, const char *word) {
    fputs("$'", f);
    for (const unsigned char *p = (const unsigned char *)word; *p; p++) {
        if (*p == '\'' || *p == '\\') fprintf(f, "\\%c", *p);
        else if (*p < 0x20 || *p >= 0x7f) fprintf(f, "\\x%02x", (unsigned)*p);
        else fputc(*p, f);
    }
    fputs("'", f);
}

static bool put_input(FILE *f, const char *request) {
    const char *value;
    if (backmux_json_find_key(request, "stdin", &value) != 0) return fputs(" </dev/null", f) >= 0;
    if (*value++ != '"') return false;
    fputs(" < <(builtin printf '%b' '", f);
    while (*value != '"') {
        if (!isxdigit((unsigned char)value[0]) || !isxdigit((unsigned char)value[1])) return false;
        fprintf(f, "\\x%c%c", value[0], value[1]);
        value += 2;
    }
    return fputs("')", f) >= 0;
}

static char *prepare_request(const struct backmux_shell_exec *shell, bool detached, const char *request,
                             size_t *size) {
    char **argv = NULL, **env = NULL, cwd[BACKMUX_PATH_MAX];
    int argc = 0, envc = 0;
    char *line = NULL;
    const char *encoded_env;
    if (backmux_json_get_argv_alloc(request, &argv, &argc) != 0 || argc < 1 || !argv[0][0] ||
        (backmux_json_find_key(request, "env", &encoded_env) == 0 && backmux_json_get_env_alloc(request, &env, &envc) != 0) ||
        backmux_json_get_str(request, "cwd", cwd, sizeof(cwd)) != 0)
        goto done;
    FILE *f = open_memstream(&line, size);
    if (!f) goto done;
    fprintf(f, "if ( builtin printf 's\\n' >&%d; ", shell->child_fd[SHELL_STATUS]);
    if (cwd[0]) {
        fputs("builtin cd -- ", f);
        put_word(f, cwd);
        fputs(" && ", f);
    }
    for (int i = 0; i < envc; i++) {
        fputs("builtin export -- ", f);
        put_word(f, env[i]);
        fputs(" && ", f);
    }
    fputs("builtin command --", f);
    for (int i = 0; i < argc; i++) {
        fputc(' ', f);
        put_word(f, argv[i]);
    }
    fputs(" )", f);
    bool valid_input = put_input(f, request);
    if (!detached)
        fprintf(f, " >&%d 2>&%d", shell->child_fd[SHELL_STDOUT], shell->child_fd[SHELL_STDERR]);
    fprintf(f, "; then builtin printf 'd0\\n' >&%d; else builtin printf 'd%%d\\n' \"$?\" >&%d; fi\n",
            shell->child_fd[SHELL_STATUS], shell->child_fd[SHELL_STATUS]);
    if (fclose(f) != 0 || !valid_input) {
        free(line);
        line = NULL;
    }
done:
    backmux_free_argv_alloc(argv, argc);
    backmux_free_argv_alloc(env, envc);
    return line;
}

static int have_child(pid_t child, void *state) {
    (void)child;
    *(bool *)state = true;
    return 1;
}

const char *backmux_shell_exec_submit(struct backmux_shell_exec *shell, pid_t pid, int master, bool detached,
                                   const char *request, void *client, uint64_t generation) {
    if (!shell || shell->disabled || pid <= 1 ||
        shell->channels[SHELL_STATUS][0] < 0 || shell->channels[SHELL_COMMAND][1] < 0)
        return "no supported hosting shell";
    if (shell->active || shell->report) return "a shell execution is already pending";
    bool child = false;
    if (backmux_proc_for_each_child(pid, have_child, &child) != 0) return "could not observe the shell's children";
    if (child) return "shell has child processes";
    if (!shell->ready || tcgetpgrp(master) != pid) return "shell is waiting for a Backmux prompt";
    char **argv;
    int argc;
    if (backmux_proc_argv(pid, &argv, &argc) != 0) return "could not observe the hosting shell";
    bool supported = backmux_argv_is_hosting_shell(argc, argv) && !strcmp(program_name(argv[0]), "bash");
    backmux_free_argv_alloc(argv, argc);
    if (!supported) return "no supported hosting shell";
    shell->pending = prepare_request(shell, detached, request, &shell->size);
    if (!shell->pending) return "could not prepare the shell request";
    if (backmux_write_all(master, " __backmux_dispatch\r", sizeof(" __backmux_dispatch\r") - 1) != 0) {
        free(shell->pending);
        shell->pending = NULL;
        shell->ready = false;
        return "could not wake the hosting shell";
    }
    shell->sent = shell->out.len = shell->err.len = 0;
    shell->error = NULL;
    shell->status = 0;
    shell->ready = shell->overflow = false;
    shell->active = true;
    shell->waiting_for_read = true;
    shell->submit_deadline = steady_ms() + 3000;
    shell->detached = detached;
    shell->client = client;
    shell->generation = generation;
    return NULL;
}
