/* runtime/help_reader.c - who is reading help, so help can be for them.
 *
 * Why: an agent pays for every token it reads, and a page written for
 * someone else's case reads to it as a missing feature. Everything here is
 * read, never made: help changes nothing (no inbox, no record, no
 * directory).
 *
 * - A verified broker supplies its ID even in a shell with a clean
 *   environment. Other readers use their launch context.
 * - Agent or person: a known harness among help's ancestors (the list chat
 *   uses, plus the config's "agents"), up to the backmux broker, the
 *   process's edge. A harness is told by its name, its argv, or a
 *   directory of its executable's path: Claude Code's installed binary is
 *   named for its version (~/.local/share/claude/versions/2.1.332).
 * - Facts a page can name: the process's name and who started it, who
 *   last wrote to it, an outside agent's inbox. Names show in their polite
 *   form ("Sleek Carbon"); the _raw keys hold the name commands take. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/help_text.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"

/* A word, or any directory of a path, that names a harness. */
static bool names_harness(const char *word) {
    char part[BACKMUX_PATH_MAX], who[AGENT_NAME_MAX];
    if (!word || !*word) return false;
    if (backmux_agent_name(word, who, sizeof(who))) return true;
    for (const char *p = word; *p;) {
        size_t len = strcspn(p, "/");
        if (len > 0 && len < sizeof(part)) {
            memcpy(part, p, len);
            part[len] = '\0';
            if (backmux_agent_name(part, who, sizeof(who))) return true;
        }
        p += len;
        while (*p == '/') p++;
    }
    return false;
}

/* Scripts consume command output even when an agent launches the script.
 * A shell executing a command string still belongs to its caller. */
static bool runs_script(const char *comm, int argc, char **argv) {
    bool shell = !strcmp(comm, "sh") || !strcmp(comm, "bash") || !strcmp(comm, "dash") ||
                 !strcmp(comm, "zsh") || !strcmp(comm, "ksh");
    if (!shell && strncmp(comm, "python", 6)) return false;
    for (int i = 1; i < argc; i++) {
        if (argv[i][0] != '-') return true;
        if (!strcmp(argv[i], "-") || !strcmp(argv[i], "--")) return i + 1 < argc;
        if (argv[i][1] != '-' && strchr(argv[i] + 1, 'c')) return false;
    }
    return false;
}

static pid_t agent_ancestor(bool capture) {
    pid_t pid = getppid();
    for (int depth = 0; depth < 16 && pid > 1; depth++) {
        pid_t ppid = 0;
        char comm[64], cmd[4096], who[AGENT_NAME_MAX];
        if (backmux_proc_parent_and_name(pid, &ppid, comm, sizeof(comm)) != 0) return 0;
        size_t len = 0;
        char *argv[64];
        int argc = 0;
        if (backmux_proc_cmdline(pid, cmd, sizeof(cmd), &len) == 0 && len > 0) {
            for (size_t i = 0; i < len && argc < 63; i += strlen(cmd + i) + 1) argv[argc++] = cmd + i;
            argv[argc] = NULL;
        }
        if (!strcmp(comm, "backmux")) {
            /* Walk past `backmux mcp`, which spawns `backmux help` for its
             * parent harness; stop at any other backmux process (a broker). */
            if (argc >= 2 && !strcmp(argv[1], "mcp")) {
                pid = ppid;
                continue;
            }
            return 0;
        }
        if (names_harness(comm)) return pid;
        if (argc > 0 && (backmux_agent_of_argv(argv, argc, who, sizeof(who)) || names_harness(argv[0]))) return pid;
        if (capture && runs_script(comm, argc, argv)) return 0;
        pid = ppid;
    }
    return 0;
}

pid_t backmux_reader_agent(const char *home, bool capture) {
#ifdef BACKMUX_TESTING
    /* The suite's results must not depend on who runs it (an agent's shell
     * would make every help test read the agent's pages). */
    const char *as = getenv("BACKMUX_TEST_HELP_READER");
    if (as && !strcmp(as, "agent")) return getppid();
    if (as && !strcmp(as, "person")) return 0;
#endif
    char list[BACKMUX_CONFIG_VALUE_MAX] = "";
    if (home && *home && backmux_settings_get(home, "agents", list, sizeof(list)) == 0) backmux_agents_set_extra(list);
    return agent_ancestor(capture);
}

int bm_agent_origin(void) {
    char home[BACKMUX_PATH_MAX];
    return getenv("BACKMUX_MCP_COMMAND") != NULL ||
           backmux_reader_agent(backmux_home_dir(home, sizeof(home)), false) > 0;
}

/* A process's current name by id (a rename since its launch shows), or the
 * word as it is. */
static void current_name(const struct backmux_store *s, const char *word, char *out, size_t n) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    snprintf(out, n, "%s", word ? word : "");
    if (!word || !backmux_valid_id(word) || backmux_load_record_by_id(s->record_dir, word, &r, path, sizeof(path)) != 0) return;
    if (r.has_name && r.name[0]) snprintf(out, n, "%s", r.name);
    backmux_free_run_record(&r);
}

/* Who last wrote to the process: the newest line of its .msgs log. */
static void last_message(const struct backmux_store *s, const char *id, char *from, size_t fn, char *at, size_t an) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    from[0] = at[0] = '\0';
    if (!id || !backmux_valid_id(id) || backmux_load_record_by_id(s->record_dir, id, &r, path, sizeof(path)) != 0) return;
    size_t ll = r.has_log ? strlen(r.log_path) : 0;
    FILE *f = NULL;
    if (ll > 4 && !strcmp(r.log_path + ll - 4, ".log") &&
        backmux_checked_snprintf(path, sizeof(path), "%.*s.msgs", (int)(ll - 4), r.log_path) == 0) {
        int fd = backmux_open_owned_file_no_symlink(path, NULL);
        if (fd >= 0 && !(f = fdopen(fd, "r"))) close(fd);
    }
    backmux_free_run_record(&r);
    if (!f) return;
    char *line = NULL;
    size_t cap = 0;
    while (getline(&line, &cap, f) >= 0) {
        char mid[8], who[ALIAS_MAX_LEN + ID_STR_LEN + 1];
        long long when;
        int flag;
        _Static_assert(sizeof(who) == 78, "the %77s width below is sizeof(who) - 1");
        if (sscanf(line, "%7s %lld %d %77s", mid, &when, &flag, who) != 4 || !strcmp(who, "-")) continue;
        time_t tt = (time_t)when;
        struct tm tmv;
        if (strlen(who) >= fn) continue; /* an id, not a name: nothing to show */
        memcpy(from, who, strlen(who) + 1);
        if (localtime_r(&tt, &tmv)) strftime(at, an, "%H:%M", &tmv);
    }
    free(line);
    fclose(f);
}

void backmux_help_reader_view(struct backmux_help_view *view, bool full) {
    static char name[ALIAS_MAX_LEN + 1], name_d[ALIAS_MAX_LEN + 1], parent[ALIAS_MAX_LEN + 1],
        parent_d[ALIAS_MAX_LEN + 1], from[ALIAS_MAX_LEN + 1], from_d[ALIAS_MAX_LEN + 1], at[8],
        inbox[ALIAS_MAX_LEN + 1], inbox_d[ALIAS_MAX_LEN + 1], chat[ALIAS_MAX_LEN + 1],
        run_id_buf[ID_STR_LEN], persona_buf[64];
    static struct backmux_help_var vars[18];
    static char broker[ID_STR_LEN], store_path[BACKMUX_PATH_MAX];
    memset(view, 0, sizeof(*view));
    view->full = full;
    if (full) return;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    const char *id = getenv("BACKMUX_ID"), *env_name = getenv("BACKMUX_NAME");
    const char *role = getenv("BACKMUX_ROLE");
    view->inside = (id && *id) || (env_name && *env_name);
    view->operator_role = role && !strcmp(role, "operator");
    /* Operator agents read full command and pane help, never worker stubs. */
    bool managed = backmux_managed_agent_id(broker);
    if (managed) {
        view->inside = true;
        id = broker;
    }
    view->agent = !view->operator_role && (managed || backmux_reader_agent(home, false) > 0);
    name[0] = parent[0] = from[0] = at[0] = inbox[0] = chat[0] = '\0';
    struct backmux_store s;
    bool have_store = home && *home && backmux_init_current_user_store(home, &s) == 0;
    if (view->inside) {
        if (have_store && id && *id) current_name(&s, id, name, sizeof(name));
        if (!name[0] || backmux_valid_id(name)) snprintf(name, sizeof(name), "%s", env_name ? env_name : "");
        const char *p = getenv("BACKMUX_PARENT");
        if (p && *p && have_store) current_name(&s, p, parent, sizeof(parent));
        if (have_store) last_message(&s, id, from, sizeof(from), at, sizeof(at));
    } else if (have_store && backmux_operator_name_peek(&s, false, inbox, sizeof(inbox)) != 0) {
        inbox[0] = '\0';
    }
    bool from_person = from[0] && have_store && backmux_operator_name_peek(&s, true, chat, sizeof(chat)) == 0 &&
                       !strcmp(chat, from);
    backmux_friendly_display(name, name_d, sizeof(name_d));
    backmux_friendly_display(parent, parent_d, sizeof(parent_d));
    backmux_friendly_display(from, from_d, sizeof(from_d));
    backmux_friendly_display(inbox, inbox_d, sizeof(inbox_d));
    size_t k = 0;
    vars[k++] = (struct backmux_help_var){"name", name_d};
    vars[k++] = (struct backmux_help_var){"name_raw", name};
    vars[k++] = (struct backmux_help_var){"parent", parent_d};
    vars[k++] = (struct backmux_help_var){"parent_raw", parent};
    vars[k++] = (struct backmux_help_var){"last_from", from_d};
    vars[k++] = (struct backmux_help_var){"last_from_raw", from};
    vars[k++] = (struct backmux_help_var){"last_at", at};
    vars[k++] = (struct backmux_help_var){"inbox", inbox_d};
    vars[k++] = (struct backmux_help_var){"inbox_raw", inbox};
    const char *todo_id = getenv("BACKMUX_TODO_ID");
    vars[k++] = (struct backmux_help_var){"next", from_person ? "assist" : ((todo_id && *todo_id) ? "todo" : "")}; /* only a real next step */
    /* A person inside backmux: the chat name agents reach them by. */
    bool is_person = !view->agent && !view->operator_role;
    if (is_person && view->inside && have_store && backmux_operator_name_peek(&s, true, chat, sizeof(chat)) != 0) chat[0] = '\0';
    vars[k++] = (struct backmux_help_var){"chat", is_person ? chat : ""};
    vars[k++] = (struct backmux_help_var){"vault", managed ? "--secret ENV=NAME" : ""};
    vars[k++] = (struct backmux_help_var){"vault_help", managed ? "backmux help vault" : ""};
    run_id_buf[0] = persona_buf[0] = '\0';
    if (view->inside && id && *id) {
        snprintf(run_id_buf, sizeof(run_id_buf), "%s", id);
    }
    const char *env_persona = getenv("BACKMUX_PERSONA_ID");
    if (env_persona && *env_persona) {
        snprintf(persona_buf, sizeof(persona_buf), "%s", env_persona);
    }
    vars[k++] = (struct backmux_help_var){"id", run_id_buf};
    vars[k++] = (struct backmux_help_var){"persona_id", persona_buf};
    if (have_store && (managed || view->inside)) {
        snprintf(store_path, sizeof(store_path), "%s", s.base);
        vars[k++] = (struct backmux_help_var){"broker_id", managed ? broker : run_id_buf};
        vars[k++] = (struct backmux_help_var){"broker_store", store_path};
    }
    view->vars = vars;
    view->nvars = k;
}
