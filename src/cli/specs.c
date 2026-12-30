/* cli/specs.c - command metadata, shared option parsing, and help lookup.
 *
 * Each accepted command has a row; aliases name their canonical dispatch
 * command. The table defines arity, shared options, and error usage.
 * Commands with value options parse their own arguments. Help prose lives
 * in src/cli/help; this table selects each command's page and assembles the
 * complete reference so aliases and less-common commands stay discoverable. */
#include "backmux/config.h"
#include <stddef.h>
#include "backmux/types.h"
#include "backmux/cli.h"
#include "backmux/app.h"
#include <strings.h>
#include "backmux/runtime.h"
#include "backmux/core.h"
#include "backmux/help_text.h"

/* Shared options accepted by each command. */
enum {
    SPEC_ALL       = 1 << 0, /* --all; -a is accepted wherever --all is */
    SPEC_LIVE      = 1 << 1, /* -l/--live: running and Unknown list records */
    SPEC_SCOPE     = 1 << 2, /* -s/--system and -u/--user store scope */
    SPEC_FORCE     = 1 << 3, /* -f/--force (rm: Docker's forced removal) */
    SPEC_PRINT     = 1 << 4, /* --print (end/stop/kill) */
    SPEC_NOSTREAM  = 1 << 5, /* --no-stream (stats) */
    SPEC_STRICT    = 1 << 6, /* reject any unconsumed flag: a target or a name never starts with - */
    SPEC_PS_DOCKER = 1 << 7, /* ps and rm do not accept --system: Docker's commands have no store option */
    SPEC_OWN_HELP  = 1 << 8, /* parses its own arguments, -h among them (send --text -h is text) */
    SPEC_KEYS      = 1 << 9, /* takes --detach-keys KEYS after its target too */
    SPEC_JSON      = 1 << 10,
    SPEC_NOSTDIN   = 1 << 11
};

struct backmux_cli_command_spec {
    const char *name;
    const char *canon;      /* canonical dispatch command; NULL = itself */
    int min_args;
    int max_args;           /* -1 means unbounded. */
    unsigned flags;
    const char *usage;      /* for errors; a command's help page is commands/<canon>.txt */
};

static const char usage_end[] = "usage: backmux end [--print] <target>...";
static const char usage_attach[] = "usage: backmux attach <target> [--detach-keys KEYS] [--no-stdin]";

/* purge takes no process names and no --force: it is the native sweep (remove
 * what has ended and is not saved; purge all also ends what runs unsaved).
 * Removing one named process is delete, or the Docker-style rm. */
#define SPEC_PURGE_FLAGS (SPEC_ALL | SPEC_SCOPE | SPEC_STRICT)
static const char usage_purge[] = "usage: backmux purge [all|lost] [-a|--all] [-s|--system] [-u|--user]";
/* rm is Docker's: the form of its usage line is docker rm's. */
static const char usage_rm[] = "usage: backmux rm [OPTIONS] TARGET [TARGET...]";

static const struct backmux_cli_command_spec command_specs[] = {
    /* cli/main.c parses launch commands and forwards arguments after PROGRAM.
     * These rows provide help and reserve command names from process naming. */
    {"call", NULL, 1, -1, 0, "usage: backmux call [--name <name>] [options] <program> [<args>...]"},
    {"server", NULL, 1, -1, 0, "usage: backmux server [--name <name>] [-w] [options] <program> [<args>...]"},
    {"detach", NULL, 1, -1, 0, "usage: backmux detach [--name <name>] [options] <program> [<args>...]"},
    {"create", NULL, 1, -1, 0, "usage: backmux create [OPTIONS] <program> [<args>...]"},
    {"run", NULL, 1, -1, 0, "usage: backmux run [OPTIONS] <program> [<args>...]"},
    {"list", NULL, 0, 2, SPEC_ALL | SPEC_LIVE | SPEC_SCOPE | SPEC_STRICT | SPEC_JSON,
     "usage: backmux list [all] [-s|--system] [-u|--user] [-a|--all] [name]"},
    {"info", NULL, 1, 1, SPEC_STRICT | SPEC_JSON, "usage: backmux info [--json] <target>"},
    {"recall", NULL, 1, 1, SPEC_STRICT, "usage: backmux recall <target>"},
    {"start", NULL, 1, -1, SPEC_KEYS | SPEC_OWN_HELP, "usage: backmux start [OPTIONS] <target>..."},
    {"restart", NULL, 1, -1, SPEC_OWN_HELP, "usage: backmux restart [OPTIONS] <target>..."},
    {"delete", NULL, 1, 1, SPEC_STRICT, "usage: backmux delete <target>"},
    {"set", NULL, 2, -1, SPEC_OWN_HELP, "usage: backmux set <target> <setting>[=<value>]"},
    {"unset", NULL, 2, 2, SPEC_OWN_HELP, "usage: backmux unset <target> <setting>"},
    {"swap", NULL, 1, 2, SPEC_STRICT, "usage: backmux swap <target>,<target>"},
    {"open", NULL, 1, -1, SPEC_OWN_HELP, "usage: backmux open [--name <name>] [--cwd <dir>] [--] <cmd...> | <target>"},
    {"layout", NULL, 1, 3, SPEC_STRICT, "usage: backmux layout list | save <name> | load <name>[@<machine>]\n"
      "       backmux layout default <name> <1-9|off> | rm <name> | rename <name> <new-name>"},
    {"manager", NULL, 0, -1, SPEC_JSON, "usage: backmux manager [<operation> [<arguments>...]]"},
    {"connect", NULL, 1, -1, SPEC_OWN_HELP, "usage: backmux connect [<user>@]<address> [-u <user>] [-k] [-p <password>]"},
    {"remote", NULL, 1, -1, 0, "usage: backmux remote add <name> -- <command>... | ls | rm <name> | check <name> | link <name> | unlink <name> | color <name> [<color>] | rename <name> <new-name> | agent-auth <name> <harness> [-- <command>...]"},
    {"mcp", NULL, 0, -1, SPEC_OWN_HELP,
     "usage: backmux mcp [--session <id>] [--expose <csv>] [--broker] [--control] | add <name> ... -- <cmd>... | ls | mode <name> <mode> | rm <name>"},
    {"provider", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux provider [list | add <id> --base-url <url> [options]]"},
    {"todo", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux todo [<action> [<args>...]]"},
    {"agents", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux agents <leaderboard|dossier|note-self|rename|workspace|resurrect|set-role|retire|consolidate|whammy> [options]"},
    {"issue", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux issue [<action> [<args>...]]"},
    {"web", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux web [options]"},
    {"peer", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux peer [<subcommand> [options]]"},
    {"holder", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux holder <run|attach|inspect> [options]"},
    {"export", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux export [<target>] [<format>] <output> [--format FMT] [--stdout] [--overwrite]"},
    {"models", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux models [--provider <id>] [options]"},
    {"api", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux api [<operation> [<json>]]"},
    {"ps", NULL, 0, -1, SPEC_OWN_HELP | SPEC_PS_DOCKER,
     "usage: backmux ps [OPTIONS]"},
    {"end", NULL, 1, -1, SPEC_PRINT | SPEC_STRICT, usage_end},
    {"stop", NULL, 1, -1, SPEC_PRINT | SPEC_OWN_HELP,
     "usage: backmux stop [OPTIONS] <target>..."},
    {"kill", NULL, 1, -1, SPEC_PRINT | SPEC_OWN_HELP,
     "usage: backmux kill [--print] <target>..."},
    {"tail", NULL, 1, 1, SPEC_STRICT, "usage: backmux tail <target>"},
    {"logs", NULL, 1, -1, SPEC_OWN_HELP,
     "usage: backmux logs [OPTIONS] <target>"},
    {"inspect", NULL, 1, -1, SPEC_OWN_HELP, "usage: backmux inspect [--format FORMAT] <target>..."},
    {"top", NULL, 1, -1, 0, "usage: backmux top <target> [ps options]"},
    {"exec", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux exec [OPTIONS] <target> PROGRAM [ARG...]"},
    {"ports", NULL, 1, 1, SPEC_STRICT, "usage: backmux ports <target>"},
    {"stats", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux stats [OPTIONS] [<target>...]"},
    {"screenshot", NULL, 1, -1, SPEC_OWN_HELP, BACKMUX_SCREENSHOT_USAGE},
    {"send", NULL, 1, -1, SPEC_OWN_HELP,
     "usage: backmux send --mux [TEXT]... [--text TEXT] [-k KEY]...\n"
     "                 [--keys \"K1 K2\"] [--enter] [--paste TEXT|-] [--stdin]\n"
     "                 [--mouse ACTION,COL,ROW[,END_COL,END_ROW]]\n"
     "       backmux send --mux --share BROKER_ID|off\n"
     "       backmux send <target> [TEXT]... [--text TEXT] [-k KEY]...\n"
     "                 [--keys \"K1 K2\"] [--enter] [--paste TEXT|-] [--stdin] [--seq]\n"
     "                 [--mouse ACTION,COL,ROW[,BUTTON]] [--wait MS [--timeout MS]]"},
    {"wait", NULL, 1, -1, SPEC_OWN_HELP,
     "usage: backmux wait <target> [--idle [MS]] [--match TEXT | --regex RE]\n"
     "                 [--since SEQ] [--exit] [--timeout MS]"},
    {"msg", NULL, 1, -1, SPEC_OWN_HELP,
     "usage: backmux msg <target> TEXT... [--stdin] [--no-enter] [-- TEXT...]\n"
     "                   [--wait-reply [--timeout MS]]\n"
     "       backmux msg [--as PANE] --to NAME,NAME [--cc NAME,...] [--channel NAME] [--stdin] [-- TEXT...]\n"
     "       backmux msg [<target>] --received [ID]"},
    {"inbox", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux inbox [<name>] [--wait | --monitor] [--timeout <ms>]"},
    {"monitor", NULL, 0, -1, SPEC_OWN_HELP, "usage: backmux monitor [NAME] [--timeout MS]"},
    {"resize", NULL, 1, 3, SPEC_OWN_HELP, "usage: backmux resize <target> <cols> <rows>   (or <cols>x<rows>)"},
    {"config", NULL, 0, 4, SPEC_OWN_HELP,
     "usage: backmux config get <setting>\n"
     "       backmux config set <setting> <value>\n"
     "       backmux config unset <setting>\n"
     "settings: detach-size COLS ROWS, chat-name NAME, agents NAME...,\n"
     "          slide on|off, autokey on|off, agent-features on|off,\n"
     "          default-agent ID|profile:NAME, default-policy NAME, editor CMD,\n"
     "          start shell|interface, wizard done|skipped,\n"
     "          export-crt on|off, export-dest DIR, export-speed N,\n"
     "          export-font-size fit|8..128, export-autoplay on|off,\n"
     "          export-loop on|off, export-controls 0..127,\n"
     "          fx on|off, fx-speed 20..500, fx-attach on|off,\n"
     "          fx-detach on|off, fx-tui on|off,\n"
     "          fx-weather on|off, fx-flow zone|pane|porous,\n"
     "          fx-rain bands|report|drizzle|light|moderate|heavy|torrent,\n"
     "          fx-drain manual|overflow|open|soil, fx-life on|off,\n"
     "          fx-location auto|off|CITY|ZIP|LAT,LON, fx-bg #RRGGBB,\n"
     "          record-compositor on|off, prefix-key KEY, todo-key CHAR"},
    {"vault", NULL, 1, -1, SPEC_OWN_HELP,
     "usage: backmux vault create <name> | update <name> | list | delete <name>"},
    /* cli/main.c parses shell launches; this row provides help. */
    {"shell", NULL, 0, -1, 0,
     "usage: backmux shell [--name <name>] [--size <cols> <rows>] [-e <key>=<value>]... [--rm]\n"
     "                     [<shell> [<args>...]]"},
    {"attach", NULL, 1, 1, SPEC_STRICT | SPEC_KEYS | SPEC_NOSTDIN, usage_attach},
    {"console", "attach", 1, 1, SPEC_STRICT | SPEC_KEYS, "usage: backmux console <target> [--detach-keys KEYS]"},
    {"purge", NULL, 0, 1, SPEC_PURGE_FLAGS, usage_purge},
    {"prune", "purge", 0, 1, SPEC_PURGE_FLAGS, usage_purge},
    {"drop", "purge", 0, 1, SPEC_PURGE_FLAGS, usage_purge},
    /* min 0: with no operand rm prints docker rm's own "requires at least 1
     * argument" message (runtime/remove.c), not the generic usage line. */
    {"rm", NULL, 0, -1, SPEC_FORCE | SPEC_STRICT | SPEC_PS_DOCKER, usage_rm},
    {"save", NULL, 1, 1, SPEC_STRICT, "usage: backmux save <target>"},
    {"rename", NULL, 2, 2, SPEC_STRICT, "usage: backmux rename <target> <name> | backmux rename --self <name>"},
    {"help", NULL, 0, -1, 0, "usage: backmux help [--full] [--page N] [topic | search words...]"},
};

static const struct backmux_cli_command_spec *find_public_command_spec(const char *s) {
    if (!s) {
        return NULL;
    }
    for (size_t i = 0; i < sizeof(command_specs) / sizeof(command_specs[0]); i++) {
        if (!strcmp(command_specs[i].name, s)) {
            return &command_specs[i];
        }
    }
    return NULL;
}

/* Shared option spellings. Each command's mask selects the applicable rows;
 * -a and --all are equivalent wherever SPEC_ALL is enabled. */
static const struct owned_flag {
    const char *shortf; /* NULL when the flag has no short spelling */
    const char *longf;
    unsigned bit;
    size_t out; /* offsetof the bool it sets in backmux_cli_owned_opts */
} owned_flags[] = {
    {"-a", "--all", SPEC_ALL, offsetof(struct backmux_cli_owned_opts, all)},
    {"-l", "--live", SPEC_LIVE, offsetof(struct backmux_cli_owned_opts, live_only)},
    {"-s", "--system", SPEC_SCOPE, offsetof(struct backmux_cli_owned_opts, system_scope)},
    {"-u", "--user", SPEC_SCOPE, offsetof(struct backmux_cli_owned_opts, user_scope)},
    {"-f", "--force", SPEC_FORCE, offsetof(struct backmux_cli_owned_opts, force)},
    {NULL, "--no-stdin", SPEC_NOSTDIN, offsetof(struct backmux_cli_owned_opts, no_stdin)},
    {NULL, "--json", SPEC_JSON, offsetof(struct backmux_cli_owned_opts, json)},
    {NULL, "--print", SPEC_PRINT, offsetof(struct backmux_cli_owned_opts, print_cmd)},
    {NULL, "--no-stream", SPEC_NOSTREAM, offsetof(struct backmux_cli_owned_opts, no_stream)},
};

/* Sweep an owned command's argv: consume the flags its spec allows (plus the
 * global --system/--quiet), collect everything else into cmd_argv. A literal
 * `--` passes the rest through untouched. SPEC_STRICT commands reject any
 * flag they did not consume rather than misreading it as a name filter.
 * Returns 0, or BACKMUX_EXIT_USAGE after printing the unknown-flag error and usage. */
int backmux_cli_collect_owned_args(const char *command, int argc, char **argv,
                                char **cmd_argv, int *cmd_argc,
                                struct backmux_cli_owned_opts *opts) {
    if (command && (!strcmp(command, "exec") || !strcmp(command, "open"))) {
        memcpy(cmd_argv + *cmd_argc, argv, (size_t)argc * sizeof(*argv));
        *cmd_argc += argc;
        return 0;
    }
    const struct backmux_cli_command_spec *spec = find_public_command_spec(command);
    unsigned allowed = spec ? spec->flags : 0;
    bool literal = false;
    /* send and msg need the delimiter to distinguish text from options. */
    bool keep_delimiter = command && (!strcmp(command, "send") || !strcmp(command, "msg"));
    for (int i = 0; i < argc; i++) {
        char *arg = argv[i];
        if (!literal) {
            if (!strcmp(arg, "--")) {
                literal = true;
                opts->saw_delimiter = true;
                if (keep_delimiter) cmd_argv[(*cmd_argc)++] = arg;
                continue;
            }
            /* --system selects the root-managed store except for ps, which
             * does not accept store-selection options. */
            if (!(allowed & SPEC_PS_DOCKER) && !strcmp(arg, "--system")) {
                opts->requested_system = true;
                continue;
            }
            if ((!command || strcmp(command, "ps")) && !strcmp(arg, "--quiet")) {
                opts->quiet = true;
                continue;
            }
            /* Command-specific parsers decide whether -h is help or data. */
            if (!(allowed & SPEC_OWN_HELP) && (!strcmp(arg, "-h") || !strcmp(arg, "--help"))) {
                opts->want_help = true;
                continue;
            }
            const struct owned_flag *f = NULL;
            for (size_t j = 0; j < sizeof(owned_flags) / sizeof(owned_flags[0]); j++) {
                if ((owned_flags[j].shortf && !strcmp(arg, owned_flags[j].shortf)) ||
                    !strcmp(arg, owned_flags[j].longf)) {
                    f = &owned_flags[j];
                    break;
                }
            }
            if (f && (allowed & f->bit)) {
                *(bool *)((char *)opts + f->out) = true;
                continue;
            }
            if ((allowed & SPEC_KEYS) && !strncmp(arg, "--detach-keys", 13) && (!arg[13] || arg[13] == '=')) {
                cmd_argv[(*cmd_argc)++] = arg; /* its caller reads it, and the value after it */
                if (!arg[13] && i + 1 < argc) cmd_argv[(*cmd_argc)++] = argv[++i];
                continue;
            }
            if (command && !strcmp(command, "rename") && !strcmp(arg, "--self")) {
                cmd_argv[(*cmd_argc)++] = arg;
                continue;
            }
            if ((allowed & SPEC_STRICT) && arg[0] == '-') {
                fprintf(stderr, "backmux: error: unknown flag '%s'\n", arg);
                if (spec) {
                    fprintf(stderr, "%s\n", spec->usage);
                }
                return BACKMUX_EXIT_USAGE;
            }
        }
        cmd_argv[(*cmd_argc)++] = arg;
    }
    return 0;
}

/* Retained and intuitive topic aliases resolve to the canonical help page. */
static const char *const help_renamed[][2] = {
    {"users", "share"},
    {"comms", "messaging"},
    {"services", "service"},
    {"key", "vault"},
    {"apikey", "vault"},
    {"api-key", "vault"},
    {"api-keys", "vault"},
    {"secret", "vault"},
    {"secrets", "vault"},
    {"token", "vault"},
    {"credential", "vault"},
    {"credentials", "vault"},
    {"providers", "provider"},
    {"venice", "connection"},
    {"openrouter", "connection"},
    {"proxy", "provider"},
    {"endpoint", "provider"},
    {"auth", "connection"},
    {"authentication", "connection"},
    {"sandbox", "launch"},
    {"policy", "launch"},
    {"policies", "launch"},
    {"agent", "agents"},
    {"shortcuts", "keyboard"},
    {"hotkeys", "keyboard"},
    {"harness", "harnesses"},
    {"copy", "scrollback"},
    {"paste", "scrollback"},
    {"select", "scrollback"},
    {"clipboard", "scrollback"},
};

static int search_help(const char *query, const struct backmux_help_view *view, bool tasks_only) {
    if (bm_search_help(backmux_help_pages, query, view->agent || view->operator_role, tasks_only))
        return 0;
    fputs(tasks_only ? "No matching task. Run backmux help agents for the task menu.\n"
                     : "No matching topic. Try backmux help search <words> or backmux help.\n", stderr);
    return BACKMUX_EXIT_USAGE;
}

static int show_page(const char *topic, bool full, size_t page) {
    struct backmux_help_view view;
    backmux_help_reader_view(&view, full);
    view.page = page;
    if (!topic || !*topic) {
        if (view.operator_role) {
            return backmux_help_print_view("operator", &view) == 0 ? 0 : BACKMUX_EXIT_USAGE;
        }
        if (!view.agent && page > 1)
            return backmux_help_print_view("overview", &view) == 0 ? 0 : BACKMUX_EXIT_USAGE;
        if (!view.agent) {
            backmux_usage();
            return 0;
        }
        topic = "agents";
    }
    for (size_t i = 0; i < sizeof(help_renamed) / sizeof(help_renamed[0]); i++)
        if (!strcasecmp(topic, help_renamed[i][0])) {
            topic = help_renamed[i][1];
            break;
        }
    if (!strcasecmp(topic, "all") || !strcasecmp(topic, "index"))
        return backmux_help_print_view(full ? "index" : "topics", &view) == 0 ? 0 : BACKMUX_EXIT_USAGE;
    if (!strcasecmp(topic, "personas"))
        return backmux_help_print_view("commands/agents", &view) == 0 ? 0 : BACKMUX_EXIT_USAGE;
    if (!strcasecmp(topic, "agents")) topic = "tasks/index";
    if (!strcmp(topic, "tasks/index") || !strcmp(topic, "operator"))
        return backmux_help_print_view(topic, &view) == 0 ? 0 : BACKMUX_EXIT_USAGE;
    if (!strcasecmp(topic, "keys") && !full)
        return backmux_help_print_view("menus/keyboard", &view) == 0 ? 0 : BACKMUX_EXIT_USAGE;
    if (!strcmp(topic, "zones")) topic = "terminal";
    if (!strcasecmp(topic, "keys") || (full && !strcmp(topic, "keyboard"))) { /* the keys pages, one source with the Ctrl-Space ? panel */
        static const char *const keys[] = {"keys/about", "keys/prefix", "keys/playback", "keys/scrollback", "keys/windows", "keys/terminal", "keys/more", "keys/mouse"};
        return bm_print_help(keys, sizeof(keys) / sizeof(keys[0]), &view) ? 0 : BACKMUX_EXIT_USAGE;
    }
    static const char *const sections[] = {"guides/", "reference/", "extra/", "tasks/", "menus/", "keys/"};
    char name[96];
    for (size_t i = 0; i < sizeof(sections) / sizeof(sections[0]); i++)
        if (backmux_checked_snprintf(name, sizeof(name), "%s%s", sections[i], topic) == 0 &&
            backmux_help_exists(name))
            return backmux_help_print_view(name, &view) == 0 ? 0 : BACKMUX_EXIT_USAGE;
    const struct backmux_cli_command_spec *spec = find_public_command_spec(topic);
    if (spec && backmux_checked_snprintf(name, sizeof(name), "commands/%s", spec->canon ? spec->canon : spec->name) == 0 &&
        backmux_help_exists(name))
        return backmux_help_print_view(name, &view) == 0 ? 0 : BACKMUX_EXIT_USAGE;
    return search_help(topic, &view, false);
}

int backmux_show_help_for(const char *topic, bool full) {
    return show_page(topic, full, 1);
}

int backmux_show_help(const char *topic) {
    return backmux_show_help_for(topic && !strcmp(topic, "agents") ? "personas" : topic, false);
}

/* Forward the query as data. Searching never executes a suggested command. */
int backmux_help_command(int argc, char **argv) {
    bool full = false, search = false, tasks = false;
    size_t page = 1;
    char query[256] = "";
    for (int i = 0; i < argc; i++) {
        const char *arg = argv[i];
        if (!strcmp(arg, "--full")) full = true;
        else if (!strcmp(arg, "--page")) {
            if (++i >= argc || !*argv[i] || strlen(argv[i]) > 6 ||
                strspn(argv[i], "0123456789") != strlen(argv[i]) || !(page = strtoul(argv[i], NULL, 10))) {
                fputs("Use --page with a positive page number.\n", stderr);
                return BACKMUX_EXIT_USAGE;
            }
        }
        else if (!strcmp(arg, "--help") || !strcmp(arg, "-h")) continue;
        else if (!*query && !search && (!strcmp(arg, "search") || !strcmp(arg, "--search"))) search = true;
        else if (!*query && !search && !tasks && (!strcmp(arg, "agent") || !strcmp(arg, "agents"))) tasks = true;
        else {
            size_t used = strlen(query);
            if (backmux_checked_snprintf(query + used, sizeof(query) - used, "%s%s", used ? " " : "", arg) != 0) {
                fputs("Use a shorter help search (up to 255 bytes).\n", stderr);
                return BACKMUX_EXIT_USAGE;
            }
        }
    }
    if (!*query) return show_page(tasks ? "agents" : search ? "help" : NULL, full, page);
    bool phrase = strpbrk(query, " \t") != NULL;
    if (!search && !phrase) {
        char task[96];
        if (!tasks || (backmux_checked_snprintf(task, sizeof(task), "tasks/%s", query) == 0 &&
                       backmux_help_exists(task)))
            return show_page(query, full, page);
    }
    struct backmux_help_view view;
    backmux_help_reader_view(&view, false);
    return search_help(query, &view, tasks);
}

size_t backmux_cli_verb_names(const char **out, size_t max) {
    size_t n = 0;
    for (size_t i = 0; i < sizeof(command_specs) / sizeof(command_specs[0]) && n < max; i++)
        out[n++] = command_specs[i].name;
    return n;
}

bool backmux_cli_command_is_parser_owned(const char *s) {
    return find_public_command_spec(s) != NULL;
}

const char *backmux_cli_command_usage(const char *s) {
    const struct backmux_cli_command_spec *spec = find_public_command_spec(s);
    return spec ? spec->usage : NULL;
}

const char *backmux_cli_command_canon(const char *s) {
    const struct backmux_cli_command_spec *spec = find_public_command_spec(s);
    if (!spec) return s;
    return spec->canon ? spec->canon : spec->name;
}

int backmux_validate_owned_command_arity(const char *command, int argc) {
    const struct backmux_cli_command_spec *spec = find_public_command_spec(command);
    if (!spec) {
        return 0;
    }
    if (argc < spec->min_args || (spec->max_args >= 0 && argc > spec->max_args)) {
        fprintf(stderr, "%s\n", spec->usage);
        return BACKMUX_EXIT_USAGE;
    }
    return 0;
}
