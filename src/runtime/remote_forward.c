#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* runtime/remote_forward.c - a command whose target is NAME@MACHINE runs on
 * that machine (docs/linked-workspaces.md, section 11, rule 2): backmux VERB
 * with NAME there, over the machine's command, as ssh HOST backmux VERB
 * NAME would. This process becomes that command, so standard input, output
 * and error pass through, and its exit status is the command's. It needs
 * backmux installed there. A machine that links this one and has no command
 * here runs it over the link (linked_commands.c). */

/* The commands that take a target. A terminal: ssh gets -t, so the command
 * there has one. */
static const struct {
    const char *verb;
    bool terminal;
} verbs[] = {
    {"attach", true},  {"top", true},     {"exec", false},  {"end", false},     {"stop", false},  {"kill", false},
    {"start", false},  {"restart", false}, {"recall", false}, {"info", false},  {"inspect", false}, {"logs", false},
    {"tail", false},   {"screenshot", false},   {"send", false},  {"wait", false},    {"ports", false}, {"stats", false},
    {"resize", false}, {"rename", false}, {"save", false},  {"set", false},     {"unset", false}, {"delete", false},
    {"msg", false},
};

/* Options of verb that take the next word as their value, before a target. */
static bool takes_value(const char *verb, const char *flag) {
    static const struct {
        const char *verb, *flag;
    } with_value[] = {
        {"inspect", "-f"}, {"inspect", "--format"}, {"logs", "-n"},       {"logs", "--tail"},   {"logs", "--since"},
        {"exec", "-e"},    {"exec", "--env"},       {"exec", "-w"},       {"exec", "--workdir"}, {"exec", "-u"},
        {"exec", "--user"}, {"attach", "--detach-keys"}, {"send", "--text"}, {"send", "-k"},     {"send", "--key"},
        {"wait", "--match"}, {"wait", "--timeout"}, {"msg", "--timeout"}, {"msg", "--as"},
    };
    for (size_t i = 0; i < sizeof(with_value) / sizeof(with_value[0]); i++)
        if (!strcmp(verb, with_value[i].verb) && !strcmp(flag, with_value[i].flag)) return true;
    return false;
}

/* The target: the first word that is not an option or an option's value. */
static int target_at(const char *verb, int argc, char **argv) {
    for (int i = 0; i < argc; i++) {
        if (!strcmp(argv[i], "--")) return i + 1 < argc ? i + 1 : -1;
        if (argv[i][0] != '-') return i;
        if (!strchr(argv[i], '=') && takes_value(verb, argv[i])) i++;
    }
    return -1;
}

bool linked_verb_forwarded(const char *verb, bool *terminal) {
    for (size_t i = 0; i < sizeof(verbs) / sizeof(verbs[0]); i++)
        if (!strcmp(verb, verbs[i].verb)) {
            *terminal = verbs[i].terminal;
            return true;
        }
    return false;
}

static int exec_machine(const struct backmux_remote *m, const char *machine, char *script, bool terminal) {
    char **words = NULL;
    int nw = 0;
    if (backmux_split_words(m->command, &words, &nw) != 0 || nw == 0) {
        fprintf(stderr, "backmux: error: cannot read the command of %s\n", machine);
        return 1;
    }
    char **exec_argv = calloc((size_t)nw + 3, sizeof(*exec_argv));
    if (!exec_argv) {
        return 1;
    }
    int k = 0;
    bool tty_added = !terminal || !isatty(STDIN_FILENO);
    for (int i = 0; i < nw; i++) {
        exec_argv[k++] = words[i];
        const char *base = strrchr(words[i], '/');
        if (!tty_added && !strcmp(base ? base + 1 : words[i], "ssh")) exec_argv[k++] = "-t", tty_added = true;
    }
    exec_argv[k++] = script;
    fflush(NULL);
    execvp(exec_argv[0], exec_argv);
    fprintf(stderr, "backmux: error: cannot run %s: %s\n", exec_argv[0], strerror(errno));
    free(exec_argv);
    backmux_free_argv_alloc(words, nw);
    return 127;
}

const char *bm_machine_peer_script(const char *name) {
    return name && backmux_valid_alias(name) ? REMOTE_FIND_BACKMUX "exec \"$b\" mcp --control" : NULL;
}

/* Pass the JSON-RPC request on stdin. The shell command contains no request data. */
int backmux_mcp_peer(const char *machine) {
    struct backmux_remote m;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    const char *script = bm_machine_peer_script(machine);
    if (!home || !script || backmux_remote_find(home, machine, &m) != 0) {
        fputs("A registered machine command is required for remote MCP.\n", stderr);
        return 1;
    }
    return exec_machine(&m, machine, (char *)script, false);
}

static bool forward(const struct backmux_store *store, const char *verb, int argc, char **argv, int *rc,
                    const char *chat_person) {
    bool terminal = false, known = linked_verb_forwarded(verb, &terminal);
    int t = known ? target_at(verb, argc, argv) : -1;
    const char *at = t >= 0 ? strchr(argv[t], '@') : NULL;
    if (!at) return false;
    char name[ALIAS_MAX_LEN + 1], machine[ALIAS_MAX_LEN + 1];
    if ((size_t)(at - argv[t]) >= sizeof(name)) return false;
    snprintf(name, sizeof(name), "%.*s", (int)(at - argv[t]), argv[t]);
    snprintf(machine, sizeof(machine), "%s", at + 1);
    struct backmux_remote m;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    if (!backmux_valid_alias(machine) || !(backmux_valid_alias(name) || backmux_valid_id(name)) || !home) return false;
    bool remote = backmux_remote_find(home, machine, &m) == 0;
    char now[ALIAS_MAX_LEN + 1];
    if (!remote && backmux_link_renamed(store, machine, now, sizeof(now))) /* backmux remote rename: the old name */
        snprintf(machine, sizeof(machine), "%s", now);
    char back[BACKMUX_PATH_MAX], from[BACKMUX_PATH_MAX];
    bool linked_back = linked_path(store, machine, ".sock", back, sizeof(back)) == 0 && backmux_path_exists(back);
    if (!strcmp(verb, "msg") && (remote || linked_back ||
                                 (linked_path(store, machine, ".from", from, sizeof(from)) == 0 && backmux_path_exists(from)))) {
        *rc = linked_msg(store, home, machine, name, argc, argv, t, chat_person); /* with its sender, and held while the link is down */
        if (*rc != -2) return true;
    }
    if (chat_person) return false;
    if (!remote) {
        if (!linked_back) return false;
        *rc = linked_command_back(store, machine, verb, argc, argv, t, name);
        return true;
    }
    /* backmux VERB ARGS..., NAME in place of NAME@MACHINE, as sh reads it there */
    char script[16384];
    size_t used = 0;
    int n = snprintf(script, sizeof(script), REMOTE_FIND_BACKMUX "exec \"$b\" %s", verb);
    if (n < 0 || (size_t)n >= sizeof(script)) return false;
    used = (size_t)n;
    for (int i = 0; i < argc; i++) {
        if (used + 2 >= sizeof(script)) goto too_long;
        script[used++] = ' ';
        if (remote_put_quoted(script, sizeof(script), &used, i == t ? name : argv[i]) != 0) goto too_long;
    }
    *rc = exec_machine(&m, machine, script, terminal);
    return true;
too_long:
    fprintf(stderr, "backmux: error: the command for %s is too long\n", machine);
    *rc = BACKMUX_EXIT_USAGE;
    return true;
}

bool backmux_remote_forward(const struct backmux_store *store, const char *verb, int argc, char **argv, int *rc) {
    return forward(store, verb, argc, argv, rc, NULL);
}

int backmux_remote_chat(const struct backmux_store *store, const char *person, const char *target, char *body) {
    char *args[] = {(char *)target, "--", body, NULL};
    int rc = 1;
    return store && person && forward(store, "msg", 3, args, &rc, person) ? rc : 1;
}
