#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux/remote.h"
#include "backmux/app.h"
#include "backmux/access.h"
#include "remote_internal.h"
#include "shim_relay.h"

#include <sys/file.h>

/* runtime/remote_cmd.c - backmux remote: the machines a process can be
 * started on with --host. add saves a machine by name with the command line
 * that reaches it; ls lists them; rm removes one; link and unlink join this
 * machine to one where backmux is installed (linked_machines.c). relay is the
 * program of the broker of a process on a machine (shim_relay.c); serve
 * --protocol tells a machine's check which protocol an installed backmux
 * speaks, and serve --link and --console serve a linked machine. */

static const char usage[] =
    "usage: backmux remote add <name> -- <command>...\n"
    "       backmux remote ls\n"
    "       backmux remote rm <name>\n"
    "       backmux remote check <name>\n"
    "       backmux remote link <name>\n"
    "       backmux remote unlink <name>\n"
    "       backmux remote color <name> [<color>]\n"
    "       backmux remote rename <name> <new-name>\n"
    "       backmux remote agent-install <name> <harness>\n"
    "       backmux remote agent-auth <name> <harness> [-- <command>...]\n";

#define LINK_WAIT_MS 15000

void remote_link_start(const char *name) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return;
    pid_t pid = fork();
    if (pid == 0) {
        (void)setsid();
        if (fork() != 0) _exit(0);
        int null = open("/dev/null", O_RDWR | O_CLOEXEC);
        if (null >= 0) dup2(null, 0), dup2(null, 1), dup2(null, 2);
        execl(self, "backmux", "remote", "_link", name, (char *)NULL);
        _exit(127);
    }
    if (pid > 0)
        while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) continue;
}

static int link_machine(const struct backmux_store *store, const char *home, const char *name) {
    struct backmux_remote m;
    int have = backmux_remote_find(home, name, &m);
    if (have != 0) {
        fprintf(stderr, "backmux: error: no remote machine is named %s\n", name);
        return 6;
    }
    char **words = NULL, why[300] = "";
    int nw = 0;
    struct remote_system sys;
    if (backmux_split_words(m.command, &words, &nw) != 0 || !nw) {
        fprintf(stderr, "backmux: error: cannot read the command of %s\n", name);
        return 1;
    }
    remote_forget(home, name); /* checked again: backmux there may have changed since the last check */
    int found = remote_identify(home, &m, words, true, &sys, why, sizeof(why));
    backmux_free_argv_alloc(words, nw);
    if (found == -2) { /* a link connects without a terminal: refused now, not retried in the background */
        fprintf(stderr, "backmux: error: not linked: %s\n", why);
        return 1;
    }
    if (found != 0) {
        fprintf(stderr, "backmux: error: %s\n", why); /* why names the machine */
        return 1;
    }
    if (sys.kind != REMOTE_KIND_INSTALLED) {
        fprintf(stderr, "backmux: error: %s has no backmux of this version installed; a link needs backmux on both machines\n", name);
        return 1;
    }
    if (backmux_remote_link_put(home, name, true) != 0) {
        fprintf(stderr, "backmux: error: cannot save the settings: %s\n", strerror(errno));
        return 1;
    }
    /* The link writes its status whole, renamed into place: a change in the
     * links folder wakes each look (set before the link starts). Where the
     * folder cannot be watched (out of inotify watches), look every 100 ms. */
    char links[BACKMUX_PATH_MAX], status[400] = "";
    struct backmux_event_watch w;
    backmux_event_watch_init(&w);
    bool watched = linked_path(store, name, ".status", links, sizeof(links)) == 0 && /* makes the folder */
                   backmux_checked_snprintf(links, sizeof(links), "%s/links", store->base) == 0 && backmux_event_watch_add_dir(&w, links);
    remote_link_start(name);
    for (int64_t until = backmux_monotonic_ms() + LINK_WAIT_MS, left;;) {
        backmux_link_status(store, name, status, sizeof(status));
        if (!strcmp(status, "linked") || !strncmp(status, "unreachable", 11) || !strncmp(status, "needs sign-in", 13)) break;
        if ((left = until - backmux_monotonic_ms()) <= 0) break;
        (void)backmux_event_watch_wait(&w, watched ? (int)left : (int)(left < 100 ? left : 100));
    }
    backmux_event_watch_close(&w);
    if (!strcmp(status, "linked")) printf("Linked %s: its processes are listed in the Record Manager.\n", name);
    else printf("Linked %s, not connected yet (%s): the link keeps trying.\n", name, status[0] ? status : "connecting");
    return 0;
}

void remote_link_stop(const struct backmux_store *store, const char *name) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (linked_path(store, name, ".lock", path, sizeof(path)) != 0) return;
    int lock = open(path, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
    if (lock < 0) return;
    if (flock(lock, LOCK_EX | LOCK_NB) == 0) {
        close(lock);
        return; /* no link process holds the lock; do not signal a stale PID */
    }
    struct backmux_event_watch w;
    backmux_event_watch_init(&w);
    if (backmux_read_owned_file_no_symlink(path, &text) == 0) {
        int pid = atoi(text);
        free(text);
        if (pid > 1) (void)backmux_event_watch_add_pid(&w, pid), (void)kill(pid, SIGTERM); /* watched first */
    }
    /* The link's exit releases its lock. A child it forked may hold the lock
     * until that child calls exec, and no event reports a lock's release:
     * past the exit (or with no watch on it), look every 50 ms. */
    for (int64_t until = backmux_monotonic_ms() + 3000, left; flock(lock, LOCK_EX | LOCK_NB) != 0;) {
        if ((left = until - backmux_monotonic_ms()) <= 0) break;
        (void)backmux_event_watch_wait(&w, w.watching_pid ? (int)left : (int)(left < 50 ? left : 50));
    }
    backmux_event_watch_close(&w);
    close(lock);
}

/* What the system was found to be, as ls shows it. */
static void system_text(const struct remote_system *sys, char *out, size_t n) {
    if (sys->kind == REMOTE_KIND_SSH) snprintf(out, n, "plain ssh");
    else snprintf(out, n, "%s %s%s", sys->os, sys->arch, sys->kind == REMOTE_KIND_INSTALLED ? ", installed" : "");
}

/* backmux remote check NAME: asks the machine now what it is. */
static int check_machine(const char *home, const char *name) {
    struct backmux_remote m;
    char **words = NULL, why[300] = "", text[64];
    int nw = 0;
    struct remote_system sys;
    if (backmux_remote_find(home, name, &m) != 0) {
        fprintf(stderr, "backmux: error: no remote machine is named %s\n", name);
        return 6;
    }
    if (backmux_split_words(m.command, &words, &nw) != 0 || !nw) {
        fprintf(stderr, "backmux: error: cannot read the command of %s\n", name);
        return 1;
    }
    remote_forget(home, name);
    bool ssh = remote_is_ssh(words[0]);
    int found = remote_identify(home, &m, words, true, &sys, why, sizeof(why));
    backmux_free_argv_alloc(words, nw);
    if (found == -2) {
        fprintf(stderr, "backmux: error: %s\n", why);
        return 1;
    }
    if (found != 0) {
        fprintf(stderr, "backmux: error: %s\n", why); /* why names the machine */
        return 1;
    }
    if (getenv("BACKMUX_MCP_PROBE")) {
        printf("{\"machine\":\"%s\",\"system\":\"", name);
        backmux_json_escape(stdout, sys.os);
        fputs("\",\"arch\":\"", stdout);
        backmux_json_escape(stdout, sys.arch);
        printf("\",\"transport\":\"%s\",\"sign_in\":\"%s\",\"installed\":%s,\"protocol\":%u,\"linked\":%s}\n",
               ssh ? "ssh" : "command", ssh ? "passwordless" : "unknown",
               sys.kind == REMOTE_KIND_INSTALLED ? "true" : "false", sys.protocol, m.linked ? "true" : "false");
        return 0;
    }
    system_text(&sys, text, sizeof(text));
    printf("%s: %s%s\n", name, text, ssh ? "; signs in without a password" : "");
    return 0;
}

struct registry_call {
    FILE *out, *err;
    const char *error, *color;
    bm_record_admit admit;
    bm_machine_emit emit;
    void *context;
};

static int list(struct registry_call *c, const struct backmux_store *store, const char *home) {
    struct backmux_remote machines[BACKMUX_REMOTE_MAX];
    int n = backmux_remotes_read(home, machines, BACKMUX_REMOTE_MAX);
    if (n < 0) {
        c->error = "read_failed";
        fprintf(c->err, "backmux: error: cannot read the remote machines: %s\n", strerror(errno));
        return 1;
    }
    if (n == 0) {
        fprintf(c->out, "No remote machines. Add one with: backmux remote add NAME -- ssh HOST\n");
        return 0;
    }
    int width = 4;
    for (int i = 0; i < n; i++)
        if ((int)strlen(machines[i].name) > width) width = (int)strlen(machines[i].name);
    /* SYSTEM is what the machine said at the last launch there; none is asked here. */
    char systems[BACKMUX_REMOTE_MAX][128];
    int sw = 6;
    for (int i = 0; i < n; i++) {
        struct remote_system sys = {0};
        char status[400] = "";
        bool cached = remote_remembered(home, &machines[i], &sys) == 0;
        if (!cached) snprintf(systems[i], sizeof(systems[i]), "not checked");
        else system_text(&sys, systems[i], sizeof(systems[i]));
        if (machines[i].linked) { /* and how its link stands */
            backmux_link_status(store, machines[i].name, status, sizeof(status));
            status[strcspn(status, ":")] = '\0';
            size_t at = strlen(systems[i]);
            snprintf(systems[i] + at, sizeof(systems[i]) - at, ", %.48s", status[0] ? status : "link status unknown");
        }
        if (c->emit) {
            struct bm_machine_row row = {
                machines[i].name, machines[i].command, backmux_remote_color_name(machines[i].color),
                cached ? sys.os : NULL, cached ? sys.arch : NULL, status[0] ? status : NULL,
                sys.protocol, cached && sys.kind == REMOTE_KIND_INSTALLED, machines[i].linked
            };
            c->emit(c->context, &row);
        }
        if ((int)strlen(systems[i]) > sw) sw = (int)strlen(systems[i]);
    }
    fprintf(c->out, "%-*s  %-*s  %s\n", width, "NAME", sw, "SYSTEM", "COMMAND");
    for (int i = 0; i < n; i++) fprintf(c->out, "%-*s  %-*s  %s\n", width, machines[i].name, sw, systems[i], machines[i].command);
    return 0;
}

static int registry(struct registry_call *c, const struct backmux_store *store, const char *home,
                    enum bm_machine_action action, const char *name, int argc, char **argv) {
    if (action == BM_MACHINE_LIST) return list(c, store, home);
    struct backmux_remote m;
    int have = action == BM_MACHINE_ADD ? 1 : backmux_remote_find(home, name, &m);
    if (have < 0) {
        c->error = "read_failed";
        fprintf(c->err, "backmux: error: cannot read the remote machines: %s\n", strerror(errno));
        return 1;
    }
    int color = -1;
    if (action == BM_MACHINE_COLOR) {
        char from[BACKMUX_PATH_MAX];
        if (have && !(backmux_valid_alias(name) && linked_path(store, name, ".from", from, sizeof(from)) == 0 &&
                      backmux_path_exists(from))) {
            c->error = "not_found";
            fprintf(c->err, "backmux: error: no remote machine is named %s, and no machine of that name links this one\n", name);
            return 6;
        }
        if (!argc) {
            color = have ? backmux_remote_color_get(home, name) : m.color;
            c->color = backmux_remote_color_name(color < 0 ? 0 : color);
            fprintf(c->out, "%s\n", c->color);
            return 0;
        }
        color = backmux_remote_color_parse(argv[0]);
        if (color < 0) {
            c->error = "invalid_color";
            fprintf(c->err, "backmux: error: %s is not a color: use blue, orange, purple, teal, red, green, pink, or brown\n", argv[0]);
            return BACKMUX_EXIT_USAGE;
        }
    } else if (action == BM_MACHINE_UNLINK && (have || !m.linked)) {
        c->error = "not_linked";
        fprintf(c->err, "backmux: error: %s is not linked\n", name);
        return 1;
    } else if (action == BM_MACHINE_REMOVE && have) {
        c->error = "not_found";
        fprintf(c->err, "backmux: error: no remote machine is named %s\n", name);
        return 6;
    }
    if (c->admit && !c->admit(c->context)) {
        c->error = "cancelled";
        return 10;
    }
    if (action == BM_MACHINE_ADD) {
        if (backmux_remote_put(home, name, argc, argv) != 0) {
            int err = errno;
            c->error = err == EINVAL ? "invalid_name" : err == ENOEXEC || err == EILSEQ || err == E2BIG
                       ? "invalid_command" : err == ENOSPC ? "capacity" : "write_failed";
            if (!backmux_valid_alias(name))
                fprintf(c->err, "backmux: error: use 1 to %d letters, digits, hyphens or underscores for the machine name. "
                                "Avoid a leading hyphen or a %d-digit lowercase hexadecimal process ID.\n",
                        ALIAS_MAX_LEN, ID_HEX_LEN);
            else if (err == ENOEXEC)
                fputs("backmux: error: specify a program for the remote command.\n", c->err);
            else if (err == EILSEQ)
                fputs("backmux: error: remove control characters from the remote command or use a script file.\n", c->err);
            else if (err == E2BIG)
                fprintf(c->err, "backmux: error: the quoted remote command exceeds %d bytes. Use a shorter command or a script file.\n",
                        BACKMUX_PATH_MAX - 1);
            else if (err == ENOSPC)
                fprintf(c->err, "backmux: error: %d remote machines are configured, the most there can be\n", BACKMUX_REMOTE_MAX);
            else fprintf(c->err, "backmux: error: cannot save the settings: %s\n", strerror(err));
            return err == EINVAL || err == ENOEXEC || err == EILSEQ || err == E2BIG ? BACKMUX_EXIT_USAGE : 1;
        }
        remote_forget(home, name);
        remote_claim_name(store, name);
        fprintf(c->out, "Saved remote machine %s. Start a terminal there with: backmux -dt --host %s\n", name, name);
        return 0;
    }
    int rc;
    if (action == BM_MACHINE_COLOR) rc = backmux_remote_color_put(home, name, color);
    else if (action == BM_MACHINE_UNLINK) rc = backmux_remote_link_put(home, name, false);
    else if (action == BM_MACHINE_REMOVE) rc = backmux_remote_put(home, name, 0, NULL);
    else return BACKMUX_EXIT_USAGE;
    if (rc) {
        c->error = "write_failed";
        fprintf(c->err, "backmux: error: cannot save the settings: %s\n", strerror(errno));
        return 1;
    }
    if (action == BM_MACHINE_COLOR) c->color = backmux_remote_color_name(color);
    else {
        remote_link_stop(store, name);
        if (action == BM_MACHINE_REMOVE) {
            remote_forget(home, name);
            linked_files_forget(store, name);
            fprintf(c->out, "Removed remote machine %s.\n", name);
        } else fprintf(c->out, "Unlinked %s.\n", name);
    }
    return 0;
}

int bm_machine_apply(const struct backmux_store *store, enum bm_machine_action action,
                     const char *name, int argc, char **argv,
                     bm_record_admit admit, bm_machine_emit emit, bm_machine_finish finish, void *context) {
    struct backmux_invocation inv;
    struct backmux_store personal = {0};
    char buf[BACKMUX_PATH_MAX], *out = NULL, *err = NULL;
    size_t no = 0, ne = 0;
    const char *home = backmux_home_dir(buf, sizeof(buf));
    if (!home || !*home) return 1;
    if (!store) {
        if (backmux_detect_invocation(&inv, false) || backmux_init_personal_store(&inv, &personal)) return 1;
        store = &personal;
    }
    if ((action == BM_MACHINE_ADD && argc <= 0) || (action != BM_MACHINE_LIST && !name)) return BACKMUX_EXIT_USAGE;
    struct registry_call c = {.out = open_memstream(&out, &no), .err = open_memstream(&err, &ne),
                              .admit = admit, .emit = emit, .context = context};
    int rc = 1;
    bool ready = c.out && c.err;
    if (ready) rc = registry(&c, store, home, action, name, argc, argv);
    if (c.out) fclose(c.out);
    if (c.err) fclose(c.err);
    if (ready) finish(context, c.error, c.color, out ? out : "", err ? err : "");
    free(out);
    free(err);
    return rc;
}

int backmux_cmd_remote_action(const struct backmux_invocation *inv, const struct backmux_store *store, int argc,
                              char **argv) {
    (void)inv;
    if (argc == 2 && !strcmp(argv[0], "serve") && !strcmp(argv[1], "--protocol")) {
        printf("%d\n", REMOTE_PROTOCOL);
        return 0;
    }
    if (argc >= 1 && !strcmp(argv[0], "relay")) return backmux_remote_relay(store, argc - 1, argv + 1);
    if (argc == 3 && !strcmp(argv[0], "serve") && !strcmp(argv[1], "--link")) return linked_serve(store, argv[2]);
    if (argc == 3 && !strcmp(argv[0], "serve") && !strcmp(argv[1], "--accept")) return linked_serve_accept(store, argv[2]);
    if (argc == 3 && !strcmp(argv[0], "serve") && !strcmp(argv[1], "--files"))
        return linked_files_serve(store, argv[2], STDIN_FILENO, STDOUT_FILENO);
    if (argc >= 3 && !strcmp(argv[0], "serve") && !strcmp(argv[1], "--console"))
        return linked_serve_console(store, argc - 2, argv + 2);
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    if (!home || !*home) {
        fprintf(stderr, "backmux: error: HOME is not set\n");
        return 1;
    }
    struct registry_call call = {.out = stdout, .err = stderr};
    if (argc == 1 && (!strcmp(argv[0], "ls") || !strcmp(argv[0], "list"))) return list(&call, store, home);
    if (argc == 2 && !strcmp(argv[0], "link")) return link_machine(store, home, argv[1]);
    if (argc == 2 && !strcmp(argv[0], "check")) return check_machine(home, argv[1]);
    if (argc == 3 && !strcmp(argv[0], "agent-install")) return remote_agent_install(home, argv[1], argv[2]);
    if (argc >= 3 && !strcmp(argv[0], "agent-auth")) {
        int extra_at = (argc >= 4 && !strcmp(argv[3], "--")) ? 4 : 3;
        return remote_agent_auth(store, home, argv[1], argv[2], argc - extra_at, argv + extra_at);
    }
    if ((argc == 2 || argc == 3) && !strcmp(argv[0], "color"))
        return registry(&call, store, home, BM_MACHINE_COLOR, argv[1], argc - 2, argv + 2);
    if (argc == 2 && !strcmp(argv[0], "unlink")) return registry(&call, store, home, BM_MACHINE_UNLINK, argv[1], 0, NULL);
    if (argc == 3 && !strcmp(argv[0], "rename")) {
        struct backmux_remote m;
        return backmux_remote_find(home, argv[1], &m) == 0 ? remote_rename(store, home, argv[1], argv[2])
                                                           : linked_rename(store, home, argv[1], argv[2]);
    }
    if (argc == 2 && !strcmp(argv[0], "_link")) return linked_run(store, home, argv[1]);
    if (argc == 4 && !strcmp(argv[0], "_console")) return linked_console_exec(store, home, argv[1], argv[2], argv[3]);
    if (argc == 3 && !strcmp(argv[0], "_files")) return linked_files_exec(store, home, argv[1], argv[2]);
    if (argc >= 5 && !strcmp(argv[0], "_reverse")) return linked_reverse(store, home, argc - 1, argv + 1);
    if (argc == 3 && !strcmp(argv[0], "_run")) return linked_run_back(home, argv[1], argv[2]);
    if (argc == 5 && !strcmp(argv[0], "_open")) return linked_open_pane(store, argc - 1, argv + 1);
    if (argc == 2 && !strcmp(argv[0], "_flush") && backmux_valid_alias(argv[1])) return linked_flush(store, home, argv[1]);
    if (argc == 2 && !strcmp(argv[0], "rm"))
        return registry(&call, store, home, BM_MACHINE_REMOVE, argv[1], 0, NULL);
    if (argc >= 3 && !strcmp(argv[0], "add"))
        return registry(&call, store, home, BM_MACHINE_ADD, argv[1], argc - 2, argv + 2);
    fputs(usage, stderr);
    return BACKMUX_EXIT_USAGE;
}
