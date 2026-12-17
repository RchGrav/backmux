#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/console.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "remote_internal.h"
#include "backmux_ffi.h"

#include <sys/wait.h>

/* runtime/remote_acp.c - backmux acp --host NAME [--cwd DIR] [--] COMMAND...
 * (docs/linked-workspaces.md, section 13, rule 6): an editor's ACP (Agent
 * Client Protocol) session with an agent harness on another machine.
 *
 * The editor starts backmux acp as its agent. COMMAND runs on machine NAME
 * through the machine's command (backmux remote add), in the home folder
 * there. The session's messages, one JSON-RPC message per line, pass
 * between the editor (standard input and output) and the harness. Its
 * standard error comes out on this process's, and its exit status, as the
 * machine's command reports it, is this process's.
 *
 * Two of the editor's messages change on the way, because the harness runs
 * on the other machine. initialize offers none of the editor's file reads,
 * file writes or terminals (clientCapabilities), so the harness uses the
 * files and shells of its own machine. With --cwd, session/new and
 * session/load name DIR, a folder there, as the session's cwd. A message
 * longer than PARSE_MAX passes as it came.
 *
 * The harness's output is copied by a child of its own, so a harness that
 * writes while the editor writes to it never waits on this process. */

#define PARSE_MAX (1024 * 1024)
/* Where Unix sockets are denied (BACKMUX_CONSOLE_TRANSPORT=fifo), no broker
 * starts: backmux acp runs the agent directly, as before the broker. */
#define NO_SOCKETS_NOTE "backmux: sockets are unavailable; this agent runs without sharing or replay\n"
#define NO_CAPABILITIES "{\"fs\":{\"readTextFile\":false,\"writeTextFile\":false},\"terminal\":false}"

static const char usage[] =
    "usage: backmux acp --attach <id>\n"
    "       backmux acp --serve [--name <name>] [--agent <harness>] [--policy <name>] [--host <name>] [--cwd <dir>] [--vault] [--system-prompt <text>] [--secret ENV=NAME]... [--] [<command> [<args>...]]\n"
    "       backmux acp --host <name> [--cwd <dir>] [--] <command> [<args>...]\n"
    "       backmux acp [--agent <harness>] [--session <id>] [--host <name>] [--cwd <dir>] [--vault] [--] [<command> [<args>...]]\n";

/* The editor's lines on their way to the harness. */
struct lines {
    char *buf;
    size_t len, cap;
    bool passing; /* a line longer than PARSE_MAX: the rest of it as it comes */
    const char *cwd;
    int to;
};

/* s as a JSON string, quotes and all, into out (6 * strlen(s) + 3 bytes). */
static void quoted(const char *s, char *out) {
    char *o = out;
    *o++ = '"';
    for (; *s; s++) {
        unsigned char c = (unsigned char)*s;
        if (c == '"' || c == '\\') *o++ = '\\', *o++ = (char)c;
        else if (c < 0x20) o += sprintf(o, "\\u%04x", c);
        else *o++ = (char)c;
    }
    *o++ = '"', *o = '\0';
}

/* The value of params.KEY in line, as an offset and a length; false when
 * there is none or it is not of the kind wanted ('{' or '"'). */
static bool param_at(const char *line, const char *key, char kind, size_t *off, size_t *len) {
    const char *params, *v;
    if (backmux_json_find_key(line, "params", &params) != 0 || *params != '{' ||
        backmux_json_find_key(params, key, &v) != 0 || *v != kind || backmux_json_value_length(v, len) != 0)
        return false;
    *off = (size_t)(v - line);
    return true;
}

/* One whole line (without its newline) to the harness, changed if it is
 * one of the messages above. */
static int pass_line(struct lines *l) {
    char method[32] = "", *with = NULL;
    size_t off = 0, len = 0;
    l->buf[l->len] = '\0';
    bool change = false;
    if (backmux_json_get_str(l->buf, "method", method, sizeof(method)) == 0) {
        if (!strcmp(method, "initialize")) {
            change = param_at(l->buf, "clientCapabilities", '{', &off, &len);
            with = change ? strdup(NO_CAPABILITIES) : NULL;
        } else if (l->cwd && (!strcmp(method, "session/new") || !strcmp(method, "session/load"))) {
            change = param_at(l->buf, "cwd", '"', &off, &len);
            with = change ? malloc(6 * strlen(l->cwd) + 3) : NULL;
            if (with) quoted(l->cwd, with);
        }
    }
    int rc;
    if (change && with)
        rc = backmux_write_all(l->to, l->buf, off) == 0 && backmux_write_all(l->to, with, strlen(with)) == 0 &&
                     backmux_write_all(l->to, l->buf + off + len, l->len - off - len) == 0
                 ? 0
                 : -1;
    else rc = backmux_write_all(l->to, l->buf, l->len);
    free(with);
    l->len = 0;
    return rc == 0 ? backmux_write_all(l->to, "\n", 1) : -1;
}

static int take(struct lines *l, const char *data, size_t n) {
    while (n) {
        const char *nl = memchr(data, '\n', n);
        size_t part = nl ? (size_t)(nl - data) : n;
        if (l->passing) {
            if (backmux_write_all(l->to, data, nl ? part + 1 : part) != 0) return -1;
            l->passing = !nl;
        } else if (l->len + part > PARSE_MAX) { /* too long to look at: as it came */
            if (backmux_write_all(l->to, l->buf, l->len) != 0 || backmux_write_all(l->to, data, nl ? part + 1 : part) != 0)
                return -1;
            l->len = 0, l->passing = !nl;
        } else {
            if (l->len + part + 1 > l->cap) {
                size_t cap = l->cap ? l->cap : 4096;
                while (cap < l->len + part + 1) cap *= 2;
                char *grown = realloc(l->buf, cap);
                if (!grown) return -1;
                l->buf = grown, l->cap = cap;
            }
            memcpy(l->buf + l->len, data, part);
            l->len += part;
            if (nl && pass_line(l) != 0) return -1;
        }
        data += nl ? part + 1 : part, n -= nl ? part + 1 : part;
    }
    return 0;
}

/* The child that copies the harness's output and standard error here. */
static void copy_output(int out, int err) {
    char buf[65536];
    struct pollfd p[2] = {{.fd = out, .events = POLLIN}, {.fd = err, .events = POLLIN}};
    while (p[0].fd >= 0 || p[1].fd >= 0) {
        if (poll(p, 2, -1) < 0) {
            if (errno == EINTR) continue;
            break;
        }
        for (int i = 0; i < 2; i++) {
            if (p[i].fd < 0 || !p[i].revents) continue;
            ssize_t r = read(p[i].fd, buf, sizeof(buf));
            if (r < 0 && errno == EINTR) continue;
            if (r <= 0) {
                p[i].fd = -1;
            } else if (backmux_write_all(i ? STDERR_FILENO : STDOUT_FILENO, buf, (size_t)r) != 0 && i == 0) {
                _exit(0); /* the editor is gone */
            }
        }
    }
    _exit(0);
}

/* The editor ends this process: the harness's connection ends with it. */
static volatile pid_t harness;
static void on_stop(int sig) {
    if (harness > 0) (void)kill(harness, SIGTERM);
    (void)signal(sig, SIG_DFL);
    (void)raise(sig);
}

static int no_machine(const struct backmux_store *store, const char *host) {
    char from[BACKMUX_PATH_MAX];
    if (linked_path(store, host, ".from", from, sizeof(from)) == 0 && backmux_path_exists(from))
        fprintf(stderr, "backmux: error: this machine has no command that reaches %s: add it with backmux remote add %s -- ssh HOST\n",
                host, host);
    else fprintf(stderr, "backmux: error: no remote machine is named %s\n", host);
    return 6;
}

static int run_rust_acp_connect(const struct backmux_invocation *inv,
                                const struct backmux_store *store,
                                const char *target) {
    if (!store || !store->base[0] || !target || !*target) {
        fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    char resolved[ID_STR_LEN] = "";
    const char *broker_id = target;
    if (inv && store->record_dir[0]) {
        struct backmux_resolved_target *targets = NULL;
        int count = 0;
        int rc = backmux_resolve_quiet(inv, store, NULL, "console", target, &targets, &count);
        if (rc == 0 && count == 1) {
            backmux_checked_snprintf(resolved, sizeof(resolved), "%s", targets[0].id);
            broker_id = resolved;
            free(targets);
        } else {
            free(targets);
            if (rc == 6) {
                fprintf(stderr, "backmux: error: ambiguous ACP broker target '%s'\n", target);
                return 1;
            }
        }
    } else if (store->record_dir[0]) {
        int r = backmux_resolve_record_id(store->record_dir, target, resolved, sizeof(resolved));
        if (r == 0) {
            broker_id = resolved;
        } else if (r == -2) {
            fprintf(stderr, "backmux: error: ambiguous ACP broker target '%s'\n", target);
            return 1;
        }
    }
    (void)signal(SIGPIPE, SIG_IGN);
    char err[256] = {0};
    int rc = bm_acp_connect(store->base, broker_id, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to connect to ACP broker");
        return 1;
    }
    return 0;
}

int backmux_cmd_acp_action(const struct backmux_invocation *inv, const struct backmux_store *store, int argc, char **argv,
                           backmux_broker_start start) {
    if (argc >= 1 && !strcmp(argv[0], "_serve")) {
        return remote_acp_serve(store, argc - 1, argv + 1);
    }
    const char *host = NULL, *cwd = NULL, *agent = NULL, *session_id = NULL, *attach_id = NULL, *name = NULL, *policy = NULL, *role = NULL;
    const char *system_prompt = NULL;
    const char *add_dirs[ACP_MAX_ADD_DIRS];
    int add_dir_count = 0;
    const char *refs[ACP_MAX_SECRET_REFS];
    int ref_count = 0;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    bool use_vault = false, serve = false;
    int at = 0;
    for (; at < argc && argv[at][0] == '-'; at++) {
        if (!strcmp(argv[at], "-h") || !strcmp(argv[at], "--help")) return BACKMUX_RC_SHOW_HELP;
        if (!strcmp(argv[at], "--")) {
            at++;
            break;
        }
        if (!strcmp(argv[at], "--system-prompt")) {
            if (system_prompt || at + 1 >= argc || !*argv[at + 1]) {
                fputs("Provide one nonempty --system-prompt value.\n", stderr);
                return BACKMUX_EXIT_USAGE;
            }
            system_prompt = argv[++at];
            continue;
        }
        if (!strcmp(argv[at], "--secret")) {
            if (++at == argc || !strchr(argv[at], '=') || ref_count == ACP_MAX_SECRET_REFS) {
                fputs("Use up to 64 --secret ENV=NAME mappings.\n", stderr);
                return BACKMUX_EXIT_USAGE;
            }
            refs[ref_count++] = argv[at];
            continue;
        }
        if (!strcmp(argv[at], "--vault") || !strcmp(argv[at], "--serve")) {
            if (!strcmp(argv[at], "--vault")) use_vault = true;
            else serve = true;
            continue;
        }
        if (!strncmp(argv[at], "--policy=", 9)) {
            policy = argv[at] + 9;
            if (!policy[0]) {
                fprintf(stderr, "backmux: error: --policy requires a non-empty policy name\n");
                return BACKMUX_EXIT_USAGE;
            }
            continue;
        }
        if (!strncmp(argv[at], "--role=", 7)) {
            role = argv[at] + 7;
            if (strcmp(role, "operator") != 0) {
                fprintf(stderr, "backmux: error: unknown role '%s' (supported: operator)\n", role);
                return BACKMUX_EXIT_USAGE;
            }
            continue;
        }
        if (!strcmp(argv[at], "--role") && at + 1 >= argc) {
            fprintf(stderr, "backmux: error: --role requires a value (supported: operator)\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (!strcmp(argv[at], "--add-dir") && at + 1 < argc) {
            if (add_dir_count >= ACP_MAX_ADD_DIRS) {
                fprintf(stderr, "backmux: error: too many --add-dir entries\n");
                return BACKMUX_EXIT_USAGE;
            }
            add_dirs[add_dir_count++] = argv[++at];
            continue;
        }
        if (!strncmp(argv[at], "--add-dir=", 10)) {
            if (add_dir_count >= ACP_MAX_ADD_DIRS) {
                fprintf(stderr, "backmux: error: too many --add-dir entries\n");
                return BACKMUX_EXIT_USAGE;
            }
            add_dirs[add_dir_count++] = argv[at] + 10;
            continue;
        }
        if ((!strcmp(argv[at], "--host") || !strcmp(argv[at], "--cwd") || !strcmp(argv[at], "--agent") ||
             !strcmp(argv[at], "--session") || !strcmp(argv[at], "--attach") || !strcmp(argv[at], "--name") ||
             !strcmp(argv[at], "--policy") || !strcmp(argv[at], "--role")) &&
            at + 1 < argc) {
            const char *flag = argv[at++];
            if (!strcmp(flag, "--host")) host = argv[at];
            else if (!strcmp(flag, "--name")) name = argv[at];
            else if (!strcmp(flag, "--cwd")) cwd = argv[at];
            else if (!strcmp(flag, "--agent")) agent = argv[at];
            else if (!strcmp(flag, "--session")) session_id = argv[at];
            else if (!strcmp(flag, "--policy")) {
                policy = argv[at];
                if (!policy[0]) {
                    fprintf(stderr, "backmux: error: --policy requires a non-empty policy name\n");
                    return BACKMUX_EXIT_USAGE;
                }
            } else if (!strcmp(flag, "--role")) {
                role = argv[at];
                if (strcmp(role, "operator") != 0) {
                    fprintf(stderr, "backmux: error: unknown role '%s' (supported: operator)\n", role);
                    return BACKMUX_EXIT_USAGE;
                }
            } else attach_id = argv[at];
        } else {
            fputs(usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (serve) {
        if (attach_id || session_id || (!agent && at >= argc)) {
            fputs(usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        const struct bm_broker_request request = {
            .name = name, .host = host, .cwd = cwd, .agent = agent, .policy = policy, .role = role,
            .system_prompt = system_prompt, .vault = use_vault,
            .refs = refs, .ref_count = ref_count, .dirs = add_dirs, .dir_count = add_dir_count,
            .argc = argc - at, .argv = argv + at,
        };
        return backmux_prepare_broker(inv, store, &request, start, NULL);
    }
    if (system_prompt || ref_count || name || policy || add_dir_count > 0) {
        fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    if (attach_id) {
        if (host || cwd || agent || session_id || role || use_vault || at < argc) {
            fputs(usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        if (backmux_console_fallback_selected()) {
            fputs("backmux: error: sockets are unavailable, so no ACP broker runs to attach to\n", stderr);
            return 1;
        }
        return run_rust_acp_connect(inv, store, attach_id);
    }
    if (agent || session_id || role || use_vault || (!host && at < argc)) {
        if (!agent && at >= argc) {
            fputs(usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        if (host && cwd && cwd[0] != '/') {
            fprintf(stderr, "backmux: error: --cwd needs an absolute path, as ACP does\n");
            return BACKMUX_EXIT_USAGE;
        }
        return remote_acp_run_broker(store, host, cwd, agent, session_id, role, use_vault, argc - at, argv + at);
    }
    if (!host || at >= argc || (cwd && cwd[0] != '/')) {
        if (cwd && cwd[0] != '/') fprintf(stderr, "backmux: error: --cwd needs an absolute path, as ACP does\n");
        else fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    struct backmux_remote m;
    char **words = NULL;
    int nw = 0;
    if (!home || !backmux_valid_alias(host) || backmux_remote_find(home, host, &m) != 0) return no_machine(store, host);
    char *script = malloc(65536);
    size_t used = 0;
    int k = script ? snprintf(script, 65536, "cd && exec") : -1;
    used = k > 0 ? (size_t)k : 0;
    for (int i = at; k > 0 && i < argc; i++) {
        if (used + 2 >= 65536) {
            k = -1;
            break;
        }
        script[used++] = ' ';
        if (remote_put_quoted(script, 65536, &used, argv[i]) != 0) k = -1;
    }
    if (k <= 0 || backmux_split_words(m.command, &words, &nw) != 0 || !nw) {
        fprintf(stderr, "backmux: error: the command is too long, or %s's command cannot be read\n", host);
        free(script);
        return 1;
    }
    (void)signal(SIGPIPE, SIG_IGN);
    if (backmux_console_fallback_selected()) fputs(NO_SOCKETS_NOTE, stderr);
    struct transport t;
    int started = transport_start(&t, words, script, false);
    backmux_free_argv_alloc(words, nw);
    free(script);
    if (started != 0) {
        fprintf(stderr, "backmux: error: cannot run %s's command: %s\n", host, strerror(errno));
        return 1;
    }
    harness = t.pid;
    (void)signal(SIGTERM, on_stop), (void)signal(SIGHUP, on_stop), (void)signal(SIGINT, on_stop);
    for (int fd = 0; fd < 3; fd++) { /* this side waits on poll: plain blocking reads and writes */
        int e = fd == 0 ? t.in : fd == 1 ? t.out : t.err;
        (void)fcntl(e, F_SETFL, fcntl(e, F_GETFL) & ~O_NONBLOCK);
    }
    int done[2];
    pid_t copier = pipe(done) == 0 ? fork() : -1;
    if (copier == 0) {
        close(done[0]), close(t.in);
        copy_output(t.out, t.err);
    }
    close(t.out), close(t.err);
    if (copier > 0) close(done[1]);
    else fprintf(stderr, "backmux: error: cannot copy the harness's output: %s\n", strerror(errno));
    struct lines l = {.cwd = cwd, .to = t.in};
    struct pollfd p[2] = {{.fd = STDIN_FILENO, .events = POLLIN}, {.fd = copier > 0 ? done[0] : -1, .events = POLLIN}};
    char buf[65536];
    while (copier > 0) {
        if (poll(p, 2, -1) < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (p[1].revents) break; /* the harness's output ended */
        if (!p[0].revents) continue;
        ssize_t r = read(STDIN_FILENO, buf, sizeof(buf));
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0 || take(&l, buf, (size_t)r) != 0) break; /* the editor ended the session */
    }
    if (l.len && !l.passing) (void)backmux_write_all(t.in, l.buf, l.len); /* a last line without its newline */
    free(l.buf);
    close(t.in);
    if (copier > 0) {
        while (waitpid(copier, NULL, 0) < 0 && errno == EINTR) continue;
        close(done[0]);
    }
    int st = 0;
    while (waitpid(t.pid, &st, 0) < 0 && errno == EINTR) continue;
    return WIFEXITED(st) ? WEXITSTATUS(st) : WIFSIGNALED(st) ? 128 + WTERMSIG(st) : 1;
}
