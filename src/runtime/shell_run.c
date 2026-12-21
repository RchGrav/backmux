/* backmux _run ID.TOKEN: the helper backmux exec types into a managed shell
 * (src/console/shell_exec.c). It starts as the shell's child, in the
 * shell's directory with its exported environment, and:
 *
 *  1. trades the single-use TOKEN for the request at the broker of
 *     process ID (a "run" console request);
 *  2. applies the request's directory and environment overrides and runs
 *     the program as its child, with the request's input or /dev/null;
 *  3. sends stdout and stderr back in chunks and then the exit status,
 *     or, for a detached execution, leaves both on the terminal;
 *  4. exits with the program's status, which the shell then shows as its
 *     last status.
 *
 * Ctrl-C at the terminal reaches the program, which is in the same process
 * group; this helper ignores it and reports the program's end. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/store.h"
#include "backmux/term.h"

#define RUN_CHUNK (480u * 1024u) /* output bytes per request; hex doubles them, under the 1 MiB limit */

struct run {
    char sock[BACKMUX_PATH_MAX];
    char token[64];
};

/* The broker's console for process id: the user's store, else the system's. */
static bool find_console(const char *id, char *out, size_t n) {
    struct backmux_store store;
    struct stat st;
    memset(&store, 0, sizeof(store));
    if (backmux_ensure_user_store_for_current_user(&store) == 0 &&
        backmux_format_console_sock_path(&store, id, out, n) == 0 && lstat(out, &st) == 0)
        return true;
    memset(&store, 0, sizeof(store));
    return backmux_init_system_store(&store) == 0 && backmux_format_console_sock_path(&store, id, out, n) == 0 &&
           lstat(out, &st) == 0;
}

/* One "run" request; the reply's body after its status line, or NULL. */
static char *ask(const struct run *r, const char *extra, const char *body, size_t body_len, char **reply_out) {
    char *req = NULL;
    size_t len = 0;
    FILE *f = open_memstream(&req, &len);
    if (!f) return NULL;
    fprintf(f, "run token=%s%s\n", r->token, extra);
    if (body_len) fwrite(body, 1, body_len, f);
    if (fclose(f) != 0) {
        free(req);
        return NULL;
    }
    unsigned char *reply = NULL;
    size_t reply_len = 0;
    int rc;
    /* a broker with every control slot taken answers busy, having done
     * nothing: ask again, for up to about 10 s */
    for (int tries = 0;; tries++) {
        rc = backmux_console_request(r->sock, req, len, &reply, &reply_len);
        if (rc != 0 || !reply || strcmp((char *)reply, "error busy\n") != 0 || tries == 200) break;
        free(reply);
        reply = NULL;
        struct timespec pause = {0, 50 * 1000 * 1000};
        nanosleep(&pause, NULL);
    }
    free(req);
    if (rc != 0 || !reply) {
        free(reply);
        return NULL;
    }
    *reply_out = (char *)reply;
    char *nl = strchr((char *)reply, '\n');
    if (strncmp((char *)reply, "ok", 2) != 0 || !nl) {
        if (nl) *nl = '\0';
        fprintf(stderr, "backmux _run: %s\n", !strncmp((char *)reply, "error ", 6) ? (char *)reply + 6 : (char *)reply);
        free(reply);
        *reply_out = NULL;
        return NULL;
    }
    return nl + 1;
}

static bool send_output(const struct run *r, char stream, const char *data, size_t n) {
    size_t chunk = n < RUN_CHUNK ? n : RUN_CHUNK;
    if (chunk == 0) {
        return true;
    }
    size_t hex_cap = 2 * chunk + 1;
    char *hex = malloc(hex_cap);
    if (!hex) {
        return false;
    }
    bool ok = true;
    for (size_t at = 0; at < n; at += RUN_CHUNK) {
        size_t part = n - at < RUN_CHUNK ? n - at : RUN_CHUNK;
        backmux_hex_encode((const unsigned char *)data + at, part, hex, hex_cap);
        char *reply = NULL, extra[16];
        snprintf(extra, sizeof(extra), " stream=%c", stream);
        ok = ask(r, extra, hex, 2 * part, &reply) != NULL;
        free(reply);
        if (!ok) {
            break;
        }
    }
    free(hex);
    return ok;
}

/* The request's input, hex in the JSON, as bytes; NULL with *n 0 for none. */
static unsigned char *input_of(const char *json, size_t *n, bool *bad) {
    const char *v;
    *n = 0, *bad = false;
    if (backmux_json_find_key(json, "stdin", &v) != 0) return NULL;
    if (*v++ != '"') return *bad = true, NULL;
    size_t hex = strcspn(v, "\"");
    unsigned char *out = malloc(hex / 2 + 1);
    if (!out || hex % 2) return free(out), *bad = true, NULL;
    for (size_t i = 0; i < hex; i += 2) {
        int hi = backmux_console_hex_value((unsigned char)v[i]), lo = backmux_console_hex_value((unsigned char)v[i + 1]);
        if (hi < 0 || lo < 0) return free(out), *bad = true, NULL;
        out[(*n)++] = (unsigned char)(hi << 4 | lo);
    }
    return out;
}

static int status_of(int wstatus) {
    if (WIFEXITED(wstatus)) return WEXITSTATUS(wstatus);
    if (WIFSIGNALED(wstatus)) return 128 + WTERMSIG(wstatus);
    return 1;
}

static bool put(char **buf, size_t *len, size_t *cap, const char *data, size_t n) {
    if (*len + n > *cap) {
        size_t c = *cap ? *cap * 2 : 65536;
        while (c < *len + n) c *= 2;
        char *next = realloc(*buf, c);
        if (!next) return false;
        *buf = next, *cap = c;
    }
    memcpy(*buf + *len, data, n);
    *len += n;
    return true;
}

static void close_pipe(int p[2]) {
    for (int i = 0; i < 2; i++)
        if (p[i] >= 0) close(p[i]), p[i] = -1;
}

/* Runs argv with input on its stdin; captures stdout and stderr unless
 * detached. Returns the exit status, or -1 if it could not start. */
static int run_program(char **argv, const unsigned char *input, size_t input_len, bool want_input, bool detached,
                       struct run *r) {
    int in[2] = {-1, -1}, out[2] = {-1, -1}, err[2] = {-1, -1};
    /* close-on-exec: the program gets only the ends dup2 puts on 0, 1, 2 */
    if ((want_input && backmux_cloexec_pipe(in) != 0) ||
        (!detached && (backmux_cloexec_pipe(out) != 0 || backmux_cloexec_pipe(err) != 0))) {
        close_pipe(in), close_pipe(out), close_pipe(err);
        return -1;
    }
    pid_t pid = fork();
    if (pid < 0) {
        close_pipe(in), close_pipe(out), close_pipe(err);
        return -1;
    }
    if (pid == 0) {
        signal(SIGINT, SIG_DFL), signal(SIGQUIT, SIG_DFL), signal(SIGPIPE, SIG_DFL);
        int input_fd = want_input ? in[0] : open("/dev/null", O_RDONLY);
        if (input_fd < 0 || dup2(input_fd, STDIN_FILENO) < 0 ||
            (!detached && (dup2(out[1], STDOUT_FILENO) < 0 || dup2(err[1], STDERR_FILENO) < 0))) {
            fprintf(stderr, "backmux exec: cannot set up the program's input and output: %s\n", strerror(errno));
            _exit(127);
        }
        execvp(argv[0], argv);
        fprintf(stderr, "backmux exec: %s: %s\n", argv[0], strerror(errno));
        _exit(127);
    }
    close(in[0]), close(out[1]), close(err[1]);
    /* written as the pipe takes it: a blocking write of a large input would
     * wait on a program that waits for its output to be read */
    if (in[1] >= 0 && (input_len == 0 || fcntl(in[1], F_SETFL, fcntl(in[1], F_GETFL) | O_NONBLOCK) != 0))
        close(in[1]), in[1] = -1;
    char *bufs[2] = {NULL, NULL};
    size_t lens[2] = {0, 0}, caps[2] = {0, 0}, written = 0;
    struct pollfd p[3];
    int fds[2] = {out[0], err[0]};
    while (true) {
        int n = 0;
        if (in[1] >= 0) p[n++] = (struct pollfd){.fd = in[1], .events = POLLOUT};
        for (int i = 0; i < 2; i++)
            if (fds[i] >= 0) p[n++] = (struct pollfd){.fd = fds[i], .events = POLLIN};
        if (n == 0) break;
        if (poll(p, (nfds_t)n, -1) < 0 && errno != EINTR) break;
        for (int k = 0; k < n; k++) {
            if (!p[k].revents) continue;
            if (p[k].fd == in[1]) {
                ssize_t w = write(in[1], input + written, input_len - written);
                if (w > 0) written += (size_t)w;
                if ((w < 0 && errno != EINTR && errno != EAGAIN) || written == input_len) close(in[1]), in[1] = -1;
                continue;
            }
            int i = p[k].fd == fds[0] ? 0 : 1;
            char buf[65536];
            ssize_t got = read(fds[i], buf, sizeof(buf));
            if (got > 0) {
                if (!put(&bufs[i], &lens[i], &caps[i], buf, (size_t)got)) { /* no memory: send what is held first */
                    (void)send_output(r, i ? 'e' : 'o', bufs[i], lens[i]);
                    lens[i] = 0;
                    if (!put(&bufs[i], &lens[i], &caps[i], buf, (size_t)got))
                        (void)send_output(r, i ? 'e' : 'o', buf, (size_t)got);
                }
                if (lens[i] >= RUN_CHUNK) { /* keep memory bounded: send what is here */
                    (void)send_output(r, i ? 'e' : 'o', bufs[i], lens[i]);
                    lens[i] = 0;
                }
            } else if (got == 0 || errno != EINTR) {
                close(fds[i]), fds[i] = -1;
            }
        }
    }
    if (in[1] >= 0) close(in[1]);
    int wstatus = 0;
    while (waitpid(pid, &wstatus, 0) < 0 && errno == EINTR) {}
    for (int i = 0; i < 2; i++) {
        if (lens[i]) (void)send_output(r, i ? 'e' : 'o', bufs[i], lens[i]);
        free(bufs[i]);
    }
    return status_of(wstatus);
}

int backmux_shell_run(const char *arg) {
    struct run r = {0};
    const char *dot = arg ? strchr(arg, '.') : NULL;
    char id[ID_STR_LEN];
    size_t idlen = dot ? (size_t)(dot - arg) : 0, toklen = dot ? strlen(dot + 1) : 0;
    if (!dot || idlen == 0 || idlen >= sizeof(id) || strspn(arg, "0123456789abcdef") != idlen || toklen == 0 ||
        toklen >= sizeof(r.token) || strspn(dot + 1, "0123456789abcdef") != toklen) {
        fprintf(stderr, "backmux _run: backmux exec types this command; it is not run by hand\n");
        return 2;
    }
    snprintf(id, sizeof(id), "%.*s", (int)(dot - arg), arg);
    snprintf(r.token, sizeof(r.token), "%s", dot + 1);
    if (!find_console(id, r.sock, sizeof(r.sock))) {
        fprintf(stderr, "backmux _run: no console for %s\n", id);
        return 2;
    }
    signal(SIGINT, SIG_IGN), signal(SIGQUIT, SIG_IGN), signal(SIGPIPE, SIG_IGN);
    char *reply = NULL, *json = ask(&r, "", NULL, 0, &reply);
    if (!json) return 2;
    bool detached = strncmp(reply, "ok detach=1", 11) == 0, bad = false;
    char **argv = NULL, **env = NULL, cwd[BACKMUX_PATH_MAX] = "";
    int argc = 0, envc = 0, status = 2;
    const char *has_env;
    size_t input_len = 0;
    unsigned char *input = input_of(json, &input_len, &bad);
    bool want_input = !bad && backmux_json_find_key(json, "stdin", &has_env) == 0;
    if (bad || backmux_json_get_argv_alloc(json, &argv, &argc) != 0 || argc < 1 || !argv[0][0] ||
        (backmux_json_find_key(json, "env", &has_env) == 0 && backmux_json_get_env_alloc(json, &env, &envc) != 0) ||
        backmux_json_get_str(json, "cwd", cwd, sizeof(cwd)) != 0) {
        fprintf(stderr, "backmux _run: invalid request\n");
    } else if (cwd[0] && chdir(cwd) != 0) {
        char why[BACKMUX_PATH_MAX + 128];
        int n = snprintf(why, sizeof(why), "backmux exec: %s: %s\n", cwd, strerror(errno));
        if (detached) fputs(why, stderr); /* on the terminal, as its output would be */
        else (void)send_output(&r, 'e', why, n < (int)sizeof(why) ? (size_t)n : sizeof(why) - 1);
        status = 1;
    } else {
        for (int i = 0; i < envc; i++) {
            char *eq = strchr(env[i], '=');
            if (eq) *eq = '\0', setenv(env[i], eq + 1, 1), *eq = '=';
        }
        int ran = run_program(argv, input, input_len, want_input, detached, &r);
        status = ran < 0 ? 127 : ran;
    }
    if (!detached) {
        char extra[32], *done = NULL;
        snprintf(extra, sizeof(extra), " status=%d", status);
        (void)ask(&r, extra, NULL, 0, &done);
        free(done);
    }
    free(input);
    free(reply);
    backmux_free_argv_alloc(argv, argc);
    backmux_free_argv_alloc(env, envc);
    return status;
}
