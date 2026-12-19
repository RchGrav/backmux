/* cli/mcp.c - backmux mcp: Backmux as an MCP server on standard input and
 * output (docs/linked-workspaces.md, section 13, rule 5).
 *
 * Each tool uses the name of its CLI command. A call runs
 * `backmux NAME ARGV...` in a child process, with the
 * call's stdin text or none, and returns what the command printed and its
 * exit code. attach, shell, manager, and top need a terminal and are not
 * tools. Each message is one line of JSON-RPC 2.0 (the MCP stdio
 * transport). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/cli.h"
#include "backmux/runtime.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/help_text.h"
#include "backmux_ffi.h"
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <sys/wait.h>

#define MCP_PROTOCOL "2025-06-18"
#define OUTPUT_MAX (1024 * 1024)       /* of each of stdout and stderr */
#define TIMEOUT_DEFAULT_MS 30000
#define TIMEOUT_MAX_MS 600000

/* A shared MCP server can lack the calling pane's identity. */
static const char message_help[] = "To send a message, run `backmux msg TARGET \"TEXT\"` in your shell.";
static const char *const not_tools[] = {
    "attach", "shell", "interface", "manager", "top", "mcp", "acp", "vault", "connect", "msg", NULL
};

static bool is_tool(const char *name) {
    for (int i = 0; not_tools[i]; i++)
        if (!strcmp(not_tools[i], name)) return false;
    char page[64];
    snprintf(page, sizeof(page), "commands/%s", name);
    return !strcmp(backmux_cli_command_canon(name), name) && backmux_help_exists(page);
}

/* ---- JSON out ------------------------------------------------------------- */

/* s as the inside of a JSON string. Bytes that are not UTF-8 become U+FFFD:
 * a command's output may hold any bytes, and JSON text must be UTF-8. */
static void put_text(FILE *f, const char *s, size_t n) {
    for (size_t i = 0; i < n;) {
        unsigned char c = (unsigned char)s[i];
        if (c == '"' || c == '\\') fprintf(f, "\\%c", c), i++;
        else if (c == '\n') fputs("\\n", f), i++;
        else if (c == '\t') fputs("\\t", f), i++;
        else if (c < 0x20 || c == 0x7f) fprintf(f, "\\u%04x", c), i++;
        else if (c < 0x80) fputc(c, f), i++;
        else {
            size_t len = c >= 0xf0 && c <= 0xf4 ? 4 : c >= 0xe0 ? 3 : c >= 0xc2 && c < 0xe0 ? 2 : 0;
            bool ok = len && i + len <= n;
            for (size_t k = 1; ok && k < len; k++) ok = ((unsigned char)s[i + k] & 0xc0) == 0x80;
            if (ok && len == 3 && c == 0xe0) ok = (unsigned char)s[i + 1] >= 0xa0;
            if (ok && len == 3 && c == 0xed) ok = (unsigned char)s[i + 1] < 0xa0; /* no surrogates */
            if (ok && len == 4 && c == 0xf0) ok = (unsigned char)s[i + 1] >= 0x90;
            if (ok && len == 4 && c == 0xf4) ok = (unsigned char)s[i + 1] < 0x90;
            if (ok) fwrite(s + i, 1, len, f), i += len;
            else fputs("\\ufffd", f), i++;
        }
    }
}

static void put_str(FILE *f, const char *s) { put_text(f, s, strlen(s)); }

/* One message: {"jsonrpc":"2.0","id":ID,BODY}, on one line. */
static void send_message(const char *id, const char *body, size_t n) {
    printf("{\"jsonrpc\":\"2.0\",\"id\":%s,%.*s}\n", id, (int)n, body);
    fflush(stdout);
}

static void send_error(const char *id, int code, const char *message) {
    char *body = NULL;
    size_t n = 0;
    FILE *f = open_memstream(&body, &n);
    if (!f) return;
    fprintf(f, "\"error\":{\"code\":%d,\"message\":\"", code);
    put_str(f, message);
    fputs("\"}", f);
    fclose(f);
    send_message(id, body, n);
    free(body);
}

/* ---- tools ---------------------------------------------------------------- */

/* A tool's description: its page's summary and usage, from the help. */
static void put_description(FILE *f, const char *name) {
    char page[64];
    snprintf(page, sizeof(page), "commands/%s", name);
    const char *const *lines = backmux_help_lines(page);
    const char *summary = NULL;
    char usage[2048] = "";
    size_t k = 0;
    bool in_usage = false, done = false;
    for (int i = 0; lines && lines[i] && !summary; i++) {
        const char *l = lines[i];
        if (!strncmp(l, "usage:", 6) || (in_usage && l[0] == ' ')) {
            in_usage = true;
            if (!done && k + strlen(l) < sizeof(usage)) k += (size_t)snprintf(usage + k, sizeof(usage) - k, "%s", l);
        } else if (l[0] == '\n' || l[0] == '[') {
            done = in_usage || done;
            in_usage = false;
        } else if (done) {
            summary = l;
        }
    }
    size_t sl = summary ? strcspn(summary, "\n") : 0;
    if (summary) put_text(f, summary, sl), fputs(sl && summary[sl - 1] == '.' ? "\\n\\n" : ".\\n\\n", f);
    if (!strcmp(name, "screenshot"))
        put_str(f, "Returns the annotated image and screen text. Use --text for text alone.\n");
    put_str(f, usage);
    fprintf(f, "\\nArguments go in argv, as typed after `backmux %s`. The whole page: the help tool with argv [\\\"%s\\\"].",
            name, name);
}

static void list_tools(const char *id) {
    char *body = NULL;
    size_t n = 0;
    FILE *f = open_memstream(&body, &n);
    if (!f) return;
    const char *names[128];
    size_t count = backmux_cli_verb_names(names, 128);
    fputs("\"result\":{\"tools\":[", f);
    bool first = true;
    for (size_t i = 0; i < count; i++) {
        if (!is_tool(names[i])) continue;
        fprintf(f, "%s{\"name\":\"%s\",\"description\":\"", first ? "" : ",", names[i]);
        put_description(f, names[i]);
        fputs("\",\"inputSchema\":{\"type\":\"object\",\"properties\":{"
              "\"argv\":{\"type\":\"array\",\"items\":{\"type\":\"string\"},"
              "\"description\":\"The command's arguments, as on the command line.\"},"
              "\"stdin\":{\"type\":\"string\",\"description\":\"Text for the command's standard input.\"},"
              "\"timeout_ms\":{\"type\":\"integer\",\"description\":\"How long the command may run before it is "
              "stopped: 30000 when not given, at most 600000.\"}}}}",
              f);
        first = false;
    }
    fputs("]}", f);
    fclose(f);
    send_message(id, body, n);
    free(body);
}

struct output {
    char *buf;
    size_t len;
    bool cut;
};

static void take(int fd, struct output *o, int *open) {
    char chunk[16384];
    for (;;) {
        ssize_t r = read(fd, chunk, sizeof(chunk));
        if (r < 0 && errno == EINTR) continue;
        if (r == 0 || (r < 0 && errno != EAGAIN && errno != EWOULDBLOCK)) {
            *open = 0;
            return;
        }
        if (r < 0) return;
        size_t keep = o->len + (size_t)r > OUTPUT_MAX ? OUTPUT_MAX - o->len : (size_t)r;
        if (keep < (size_t)r) o->cut = true;
        char *grown = keep ? realloc(o->buf, o->len + keep + 1) : o->buf;
        if (!grown) return;
        o->buf = grown;
        memcpy(o->buf + o->len, chunk, keep);
        o->len += keep;
        o->buf[o->len] = '\0';
    }
}

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

/* Waits up to ms for pid to exit: woken by exit_fd, or looking every 50 ms
 * when there is none (Linux before 5.3 has no pidfd). */
static bool wait_exit(pid_t pid, int *status, int exit_fd, int64_t ms) {
    for (int64_t until = mono_ms() + ms;;) {
        if (waitpid(pid, status, WNOHANG) == pid) return true;
        int64_t left = until - mono_ms();
        if (left <= 0) return false;
        struct pollfd p = {exit_fd, POLLIN, 0};
        (void)poll(&p, 1, exit_fd < 0 && left > 50 ? 50 : (int)left);
    }
}

/* Runs `self argv...` and collects its output. Returns the exit code
 * (128 + the signal for a signal), or -1 when it could not start. Output
 * read after the command exits is what was written by then: a process it
 * started may keep the pipes open. */
static int run(const char *self, char **argv, const char *in, size_t in_len, int64_t timeout_ms, struct output *out,
               struct output *err, bool *timed_out) {
    int po[2], pe[2], pi[2] = {-1, -1};
    if (pipe(po) != 0) return -1;
    if (pipe(pe) != 0) return close(po[0]), close(po[1]), -1;
    if (in && pipe(pi) != 0) return close(po[0]), close(po[1]), close(pe[0]), close(pe[1]), -1;
    /* Only the ends the child uses stay open in it: with the write end of
     * its stdin open in itself, the child would never read end-of-file. */
    int ends[] = {po[0], po[1], pe[0], pe[1], pi[0], pi[1]};
    for (int i = 0; i < 6; i++)
        if (ends[i] >= 0) (void)fcntl(ends[i], F_SETFD, FD_CLOEXEC);
    pid_t pid = fork();
    if (pid == 0) {
        int null = open("/dev/null", O_RDONLY);
        dup2(in ? pi[0] : null, STDIN_FILENO);
        dup2(po[1], STDOUT_FILENO);
        dup2(pe[1], STDERR_FILENO);
        if (!strcmp(argv[1], "todo") || !strcmp(argv[1], "issue") || !strcmp(argv[1], "api"))
            setenv("BACKMUX_MCP_COMMAND", "1", 1);
        if (!strcmp(argv[1], "screenshot")) setenv("BACKMUX_MCP_PEEK", "1", 1);
        if (!strcmp(argv[1], "remote") && argv[2] && !strcmp(argv[2], "agent-auth"))
            setenv("BACKMUX_MCP_AUTH", "1", 1);
        execv(self, argv);
        _exit(127);
    }
    close(po[1]), close(pe[1]);
    if (in) close(pi[0]);
    if (pid < 0) {
        close(po[0]), close(pe[0]);
        if (in) close(pi[1]);
        return -1;
    }
    fcntl(po[0], F_SETFL, O_NONBLOCK), fcntl(pe[0], F_SETFL, O_NONBLOCK);
    if (in) fcntl(pi[1], F_SETFL, O_NONBLOCK);
    int out_open = 1, err_open = 1, status = 0;
    size_t sent = 0;
    bool exited = false;
    int64_t until = mono_ms() + timeout_ms;
    /* The poll wakes on output, room for input, the child's exit (pidfd /
     * EVFILT_PROC) or the deadline. */
    struct backmux_event_watch ew;
    backmux_event_watch_init(&ew);
    int exit_fd = backmux_event_watch_add_pid(&ew, pid) ? (ew.pid_fd >= 0 ? ew.pid_fd : ew.watch_fd) : -1;
    while (!exited) {
        struct pollfd pf[4] = {{po[0], POLLIN, 0}, {pe[0], POLLIN, 0}, {in ? pi[1] : -1, POLLOUT, 0}, {exit_fd, POLLIN, 0}};
        if (!out_open) pf[0].fd = -1;
        if (!err_open) pf[1].fd = -1;
        if (in && sent == in_len) pf[2].fd = -1;
        int64_t left = until - mono_ms();
        /* With no exit_fd (no pidfd: Linux before 5.3), look every 50 ms. */
        (void)poll(pf, 4, left <= 0 ? 0 : exit_fd < 0 && left > 50 ? 50 : (int)left);
        if (out_open) take(po[0], out, &out_open);
        if (err_open) take(pe[0], err, &err_open);
        if (in && pi[1] >= 0 && sent < in_len && (pf[2].revents & (POLLOUT | POLLERR | POLLHUP))) {
            ssize_t w = write(pi[1], in + sent, in_len - sent);
            if (w > 0) sent += (size_t)w;
            else if (w < 0 && errno != EAGAIN && errno != EINTR) sent = in_len;
        }
        if (in && pi[1] >= 0 && sent == in_len) close(pi[1]), pi[1] = -1;
        exited = waitpid(pid, &status, WNOHANG) == pid;
        if (!exited && mono_ms() >= until) {
            *timed_out = true;
            kill(pid, SIGTERM);
            if (!wait_exit(pid, &status, exit_fd, 1000)) kill(pid, SIGKILL), waitpid(pid, &status, 0);
            exited = true;
        }
    }
    backmux_event_watch_close(&ew);
    if (out_open) take(po[0], out, &out_open);
    if (err_open) take(pe[0], err, &err_open);
    close(po[0]), close(pe[0]);
    if (in && pi[1] >= 0) close(pi[1]);
    return WIFEXITED(status) ? WEXITSTATUS(status) : WIFSIGNALED(status) ? 128 + WTERMSIG(status) : 1;
}

/* The JSON string at v, unescaped into a new buffer, or NULL. */
static char *string_at(const char *v) {
    size_t len = 0;
    if (*v != '"' || backmux_json_value_length(v, &len) != 0) return NULL;
    char *s = malloc(len + 1);
    if (s && backmux_parse_json_string(v, s, len + 1, NULL) != 0) {
        free(s);
        return NULL;
    }
    return s;
}

static void put_png(FILE *f, const unsigned char *bytes, size_t n) {
    static const char alphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    fputs("{\"type\":\"image\",\"mimeType\":\"image/png\",\"data\":\"", f);
    for (size_t i = 0; i < n; i += 3) {
        unsigned bits = (unsigned)bytes[i] << 16;
        if (i + 1 < n) bits |= (unsigned)bytes[i + 1] << 8;
        if (i + 2 < n) bits |= bytes[i + 2];
        for (size_t k = 0; k < 4; k++)
            fputc(i + k <= n ? alphabet[(bits >> (18 - k * 6)) & 63] : '=', f);
    }
    fputs("\"}", f);
}

static void call_tool(const char *id, const char *params, const char *self) {
    char name[64] = "";
    const char *args = NULL, *v = NULL;
    if (!params || backmux_json_get_str(params, "name", name, sizeof(name)) != 0 || !is_tool(name)) {
        send_error(id, -32602, !strcmp(name, "msg") ? message_help : "no such tool");
        return;
    }
    if (backmux_json_find_key(params, "arguments", &args) != 0) args = "{}";
    char **targv = NULL, *in = NULL;
    int targc = 0;
    int64_t timeout = TIMEOUT_DEFAULT_MS;
    if (backmux_json_find_key(args, "argv", &v) == 0) {
        const char *p = v + 1;
        while (*p == ' ' || *p == '\n' || *p == '\t' || *p == '\r') p++;
        if (!(*v == '[' && *p == ']') && backmux_json_get_argv_alloc(args, &targv, &targc) != 0) {
            send_error(id, -32602, "argv must be an array of strings");
            return;
        }
    }
    char reason[256] = "";
    if (bm_mcp_check_direct(name, (const char *const *)targv, (size_t)targc, reason, sizeof(reason)) != BM_OK) {
        backmux_free_argv_alloc(targv, targc);
        send_error(id, -32602, reason);
        return;
    }
    if (backmux_json_find_key(args, "stdin", &v) == 0 && !(in = string_at(v))) {
        backmux_free_argv_alloc(targv, targc);
        send_error(id, -32602, "stdin must be a string");
        return;
    }
    if (backmux_json_get_i64(args, "timeout_ms", &timeout) == 0 && (timeout < 1 || timeout > TIMEOUT_MAX_MS)) timeout = TIMEOUT_MAX_MS;
    char **argv = calloc((size_t)targc + 3, sizeof(*argv));
    struct output out = {0}, err = {0};
    bool timed_out = false;
    int code = -1;
    if (argv) {
        argv[0] = (char *)self, argv[1] = name;
        for (int i = 0; i < targc; i++) argv[i + 2] = targv[i];
        code = run(self, argv, in, in ? strlen(in) : 0, timeout, &out, &err, &timed_out);
    }
    char *body = NULL;
    size_t n = 0;
    FILE *f = open_memstream(&body, &n);
    if (f) {
        fputs("\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"", f);
        size_t start = 0;
        bool screen = !strcmp(name, "screenshot") && out.len;
        if (screen && (unsigned char)out.buf[0] != 0x89) {
            char *split = memchr(out.buf, 0, out.len);
            if (split) start = (size_t)(split - out.buf) + 1;
        }
        bool png = screen && out.len - start >= 8 && !memcmp(out.buf + start, "\x89PNG\r\n\x1a\n", 8);
        if (start) put_text(f, out.buf, start - 1);
        else if (out.len && !png) put_text(f, out.buf, out.len);
        if (out.cut) fputs("\\n[output cut at 1 MiB]", f);
        if (err.len) fputs(out.len ? "\\nstderr:\\n" : "stderr:\\n", f), put_text(f, err.buf, err.len);
        if (err.cut) fputs("\\n[stderr cut at 1 MiB]", f);
        if (timed_out) fprintf(f, "%sstopped after %lld ms (timeout_ms)", out.len || err.len ? "\\n" : "", (long long)timeout);
        else if (code < 0) fputs("the command could not start", f);
        else if (code) fprintf(f, "%sexit code %d", out.len || err.len ? "\\n" : "", code);
        fputs("\"}", f);
        if (png && !out.cut && !timed_out && !code) {
            fputc(',', f);
            put_png(f, (const unsigned char *)out.buf + start, out.len - start);
        }
        fprintf(f, "],\"isError\":%s}", timed_out || code != 0 || (png && out.cut) ? "true" : "false");
        fclose(f);
        send_message(id, body, n);
    }
    free(body), free(out.buf), free(err.buf), free(argv), free(in);
    backmux_free_argv_alloc(targv, targc);
}

/* ---- the server ----------------------------------------------------------- */

static void initialize(const char *id, const char *params, const char *version) {
    char proto[32] = MCP_PROTOCOL;
    if (params && backmux_json_get_str(params, "protocolVersion", proto, sizeof(proto)) != 0) snprintf(proto, sizeof(proto), MCP_PROTOCOL);
    char *body = NULL;
    size_t n = 0;
    FILE *f = open_memstream(&body, &n);
    if (!f) return;
    fprintf(f, "\"result\":{\"protocolVersion\":\"");
    put_str(f, proto);
    fprintf(f, "\",\"capabilities\":{\"tools\":{}},\"serverInfo\":{\"name\":\"backmux\",\"version\":\"");
    put_str(f, version);
    fputs("\"},\"instructions\":\"", f);
    put_str(f, bm_mcp_preference());
    fputs("\\n\\n", f);
    put_str(f, message_help);
    fputs("\\n\\nEach tool runs the backmux command of the same name and returns what it printed. "
          "Put the command's arguments in argv, as typed after `backmux NAME`. The help tool with no argv lists "
          "an agent's tasks.\"}",
          f);
    fclose(f);
    send_message(id, body, n);
    free(body);
}

int backmux_cli_mcp(const char *version, int argc, char **argv) {
    if (argc) {
        const char *names[128];
        size_t count = backmux_cli_verb_names(names, 128);
        char verbs[2048] = "";
        size_t used = 0;
        for (size_t i = 0; i < count; i++) {
            if (strcmp(names[i], backmux_cli_command_canon(names[i]))) continue;
            int n = snprintf(verbs + used, sizeof(verbs) - used, "%s%s", used ? "," : "", names[i]);
            if (n < 0 || (size_t)n >= sizeof(verbs) - used) return 1;
            used += (size_t)n;
        }
        return backmux_cmd_mcp_action(argc, argv, verbs);
    }
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) {
        fprintf(stderr, "backmux: error: cannot find the backmux executable\n");
        return 1;
    }
    signal(SIGPIPE, SIG_IGN);
    signal(SIGCHLD, SIG_DFL); /* an inherited ignore would reap each command before waitpid reads its status */
    char *line = NULL;
    size_t cap = 0;
    for (ssize_t len; (len = getline(&line, &cap, stdin)) >= 0;) {
        while (len && (line[len - 1] == '\n' || line[len - 1] == '\r')) line[--len] = '\0';
        if (!len) continue;
        const char *idv = NULL, *params = NULL;
        size_t idn = 0;
        char method[64] = "", id[128] = "";
        bool has_id = backmux_json_find_key(line, "id", &idv) == 0 && backmux_json_value_length(idv, &idn) == 0 &&
                      idn < sizeof(id);
        if (has_id) snprintf(id, sizeof(id), "%.*s", (int)idn, idv);
        if (backmux_json_get_str(line, "method", method, sizeof(method)) != 0) {
            if (has_id) send_error(id, -32600, "not a request");
            continue;
        }
        if (backmux_json_find_key(line, "params", &params) != 0) params = NULL;
        if (!has_id) continue; /* a notification: notifications/initialized needs no answer */
        if (!strcmp(method, "initialize")) initialize(id, params, version);
        else if (!strcmp(method, "ping")) send_message(id, "\"result\":{}", 11);
        else if (!strcmp(method, "tools/list")) list_tools(id);
        else if (!strcmp(method, "tools/call")) call_tool(id, params, self);
        else send_error(id, -32601, "no such method");
    }
    free(line);
    return 0;
}
