#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/term.h"
#include "backmux/runtime.h"
#include "backmux/remote.h"
#include "backmux/app.h"
#include "backmux/access.h"
#include "remote_internal.h"
#include "shim_relay.h"
#include "machine_registry.h"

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

bool remote_link_start(const char *name) {
    char self[BACKMUX_PATH_MAX];
    int result[2];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0 ||
        backmux_cloexec_pipe(result) != 0) return false;
    pid_t pid = fork();
    if (pid == 0) {
        close(result[0]);
        pid_t worker = setsid() < 0 ? -1 : fork();
        if (worker > 0) _exit(0);
        if (worker == 0) {
            int null = open("/dev/null", O_RDWR | O_CLOEXEC);
            if (null >= 0 && dup2(null, 0) >= 0 && dup2(null, 1) >= 0 && dup2(null, 2) >= 0)
                execl(self, "backmux", "remote", "_link", name, (char *)NULL);
        }
        (void)!write(result[1], "!", 1);
        _exit(127);
    }
    close(result[1]);
    int status = 0;
    pid_t waited = -1;
    if (pid > 0) {
        do waited = waitpid(pid, &status, 0); while (waited < 0 && errno == EINTR);
    }
    char failed;
    ssize_t n;
    do n = read(result[0], &failed, 1); while (n < 0 && errno == EINTR);
    close(result[0]);
    return waited > 0 && WIFEXITED(status) && WEXITSTATUS(status) == 0 && n == 0;
}

/* Only the lock owner can publish link status. A previous worker may have
 * exited without clearing its final snapshot. */
static bool ensure_worker(const struct backmux_store *store, const char *name) {
    char path[BACKMUX_PATH_MAX];
    if (linked_path(store, name, ".lock", path, sizeof(path))) return false;
    int lock = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (lock < 0) return false;
    if (flock(lock, LOCK_EX | LOCK_NB)) {
        bool running = errno == EWOULDBLOCK;
        close(lock);
        return running;
    }
    bool cleared = !linked_path(store, name, ".status", path, sizeof(path)) &&
                   (!unlink(path) || errno == ENOENT);
    close(lock);
    return cleared && remote_link_start(name);
}

static int enable_link(struct registry_call *c, const struct backmux_store *store, const char *home,
                       const struct backmux_remote *m, struct bm_machine_row *row, char *status, size_t n) {
    const char *name = m->name;
    if (!row->installed) {
        c->error = "incompatible";
        fprintf(c->err, "backmux: error: %s has no backmux of this version installed; a link needs backmux on both machines\n", name);
        return 1;
    }
    if (c->admit && !c->admit(c->context)) {
        c->error = "cancelled";
        fprintf(c->err, "backmux: cancelled linking %s\n", name);
        return 10;
    }
    if (backmux_remote_enable(home, m) != 0) {
        if (errno == ESTALE) {
            c->error = "machine_changed";
            fprintf(c->err, "backmux: error: %s changed during the connection check. Check its settings again.\n", name);
        } else {
            c->error = "write_failed";
            fprintf(c->err, "backmux: error: cannot save the settings: %s\n", strerror(errno));
        }
        return 1;
    }
    row->link_enabled = true;
    struct backmux_event_watch w;
    char links[BACKMUX_PATH_MAX];
    backmux_event_watch_init(&w);
    bool watched = !linked_path(store, name, ".status", links, sizeof(links)) &&
                   !backmux_checked_snprintf(links, sizeof(links), "%s/links", store->base) && backmux_event_watch_add_dir(&w, links);
    bool ready = c->wake_fd < 0 || backmux_event_watch_add_fd(&w, c->wake_fd) >= 0;
    if (!ensure_worker(store, name)) {
        backmux_event_watch_close(&w);
        c->error = "worker_failed";
        fprintf(c->err, "backmux: error: saved the link to %s but could not start its worker. Run backmux remote link %s again.\n", name, name);
        return 1;
    }
    for (int64_t until = backmux_monotonic_ms() + LINK_WAIT_MS, left;;) {
        backmux_link_status(store, name, status, n);
        if (!ready || !strcmp(status, "linked") || !strncmp(status, "unreachable", 11) || !strncmp(status, "needs sign-in", 13)) break;
        if ((left = until - backmux_monotonic_ms()) <= 0) break;
        /* Filesystems without directory notifications require status checks. */
        int events = backmux_event_watch_wait(&w, watched || left < 100 ? (int)left : 100);
        if (events & (BACKMUX_EVENT_FD | BACKMUX_EVENT_ERROR)) break;
    }
    backmux_event_watch_close(&w);
    if (!strcmp(status, "linked")) fprintf(c->out, "Linked %s: its processes are listed in the Record Manager.\n", name);
    else fprintf(c->out, "Linked %s, not connected yet (%s): the link keeps trying.\n", name, status[0] ? status : "connecting");
    status[strcspn(status, ":")] = '\0';
    row->link_status = status[0] ? status : NULL;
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

static int probe_machine(struct registry_call *c, const struct backmux_store *store, const char *home,
                         const struct backmux_remote *m, bool link) {
    const char *name = m->name;
    char **words = NULL, why[300] = "", text[64], status[400] = "";
    int nw = 0;
    struct remote_system sys;
    if (backmux_split_words(m->command, &words, &nw) != 0 || !nw) {
        c->error = "invalid_command";
        fprintf(c->err, "backmux: error: cannot read the command of %s\n", name);
        return 1;
    }
    bool ssh = remote_is_ssh(words[0]);
    int found = remote_identify(home, m, words, true, c->wake_fd, &sys, why, sizeof(why));
    backmux_free_argv_alloc(words, nw);
    if (found != 0) {
        c->error = found == -2 ? "sign_in_required" : found == -3 ? "timeout" : found == -4 ? "cancelled" : "probe_failed";
        fprintf(c->err, "backmux: error: %s%s\n", link && found == -2 ? "not linked: " : "", why);
        return 1;
    }
    struct bm_machine_row row = {.machine = name, .system = sys.os, .arch = sys.arch,
        .protocol = sys.protocol, .installed = sys.kind == REMOTE_KIND_INSTALLED,
        .link_enabled = m->linked, .transport = ssh ? "ssh" : "command"};
    int rc = 0;
    if (link) rc = enable_link(c, store, home, m, &row, status, sizeof(status));
    else {
        system_text(&sys, text, sizeof(text));
        fprintf(c->out, "%s: %s%s\n", name, text, ssh ? "; signs in without a password" : "");
    }
    if (c->emit) c->emit(c->context, &row);
    return rc;
}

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
                sys.protocol, cached && sys.kind == REMOTE_KIND_INSTALLED, machines[i].linked, NULL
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
    if (action == BM_MACHINE_CHECK || action == BM_MACHINE_LINK) {
        if (have) {
            c->error = "not_found";
            fprintf(c->err, "backmux: error: no remote machine is named %s\n", name);
            return 6;
        }
        return probe_machine(c, store, home, &m, action == BM_MACHINE_LINK);
    }
    if (action == BM_MACHINE_RENAME) {
        if (argc != 1 || !argv || !argv[0]) return BACKMUX_EXIT_USAGE;
        return remote_rename(c, store, home, have ? NULL : &m, name, argv[0]);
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
                     int wake_fd, bm_record_admit admit, bm_machine_emit emit, bm_machine_finish finish, void *context) {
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
                              .wake_fd = wake_fd, .admit = admit, .emit = emit, .context = context};
    int rc = 1;
    bool ready = c.out && c.err;
    if (ready) rc = registry(&c, store, home, action, name, argc, argv);
    if (c.out) fclose(c.out);
    if (c.err) fclose(c.err);
    if (ready) finish(context, c.error, c.color, out ? out : "", err ? err : "",
                      action == BM_MACHINE_RENAME ? &c.rename : NULL);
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
    struct registry_call call = {.out = stdout, .err = stderr, .wake_fd = -1};
    if (argc == 1 && (!strcmp(argv[0], "ls") || !strcmp(argv[0], "list"))) return list(&call, store, home);
    if (argc == 2 && !strcmp(argv[0], "link")) return registry(&call, store, home, BM_MACHINE_LINK, argv[1], 0, NULL);
    if (argc == 2 && !strcmp(argv[0], "check")) return registry(&call, store, home, BM_MACHINE_CHECK, argv[1], 0, NULL);
    if (argc == 3 && !strcmp(argv[0], "agent-install")) return remote_agent_install(home, argv[1], argv[2]);
    if (argc >= 3 && !strcmp(argv[0], "agent-auth")) {
        int extra_at = (argc >= 4 && !strcmp(argv[3], "--")) ? 4 : 3;
        return remote_agent_auth(store, home, argv[1], argv[2], argc - extra_at, argv + extra_at);
    }
    if ((argc == 2 || argc == 3) && !strcmp(argv[0], "color"))
        return registry(&call, store, home, BM_MACHINE_COLOR, argv[1], argc - 2, argv + 2);
    if (argc == 2 && !strcmp(argv[0], "unlink")) return registry(&call, store, home, BM_MACHINE_UNLINK, argv[1], 0, NULL);
    if (argc == 3 && !strcmp(argv[0], "rename"))
        return registry(&call, store, home, BM_MACHINE_RENAME, argv[1], 1, argv + 2);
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
