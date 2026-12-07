#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* runtime/start_remote.c - a launch with --host NAME: the process runs on
 * that configured machine, and everything Backmux keeps for it is here. The
 * process record is written as for a terminal here; its process is the
 * relay (remote_relay.c), which stands where the broker would, so attach,
 * peek, send, wait, end and the workspace reach the process through the
 * console socket the record names. */

static int refuse(const char *fmt, const char *arg);

/* One word as POSIX sh reads it back: plain when it is only characters sh
 * leaves alone, else in single quotes. */
static int put_quoted(char *dst, size_t n, size_t *at, const char *word) {
    bool plain = *word != '\0';
    for (const char *c = word; *c && plain; c++)
        plain = isalnum((unsigned char)*c) || strchr("_./:=@%+,-", *c);
    for (const char *c = plain ? word : "'"; *c; c++) {
        if (*at + 1 >= n) return -1;
        dst[(*at)++] = *c;
    }
    if (!plain) {
        for (const char *c = word; *c; c++) {
            const char *piece = *c == '\'' ? "'\\''" : NULL;
            size_t len = piece ? 4 : 1;
            if (*at + len + 1 >= n) return -1;
            if (piece) memcpy(dst + *at, piece, len);
            else dst[*at] = *c;
            *at += len;
        }
        if (*at + 1 >= n) return -1;
        dst[(*at)++] = '\'';
    }
    dst[*at] = '\0';
    return 0;
}

/* A machine that is not identified: the process is a plain ssh session, a
 * terminal here whose program is the machine's command. With a program to
 * run there, it is one more word, and -t after ssh gives it a terminal there;
 * without one, the command alone opens a login shell. */
static int start_plain(const struct backmux_invocation *inv, const struct backmux_store *store,
                       const struct backmux_start_options *opts, char **transport, int tn) {
    bool login = opts->argc == 1 && !strcmp(opts->argv[0], "$SHELL");
    char line[8192];
    size_t at = 0;
    line[0] = '\0';
    for (int i = 0; !login && i < opts->argc; i++) {
        if (i && at + 2 < sizeof(line)) {
            line[at++] = ' ';
            line[at] = '\0';
        }
        if (put_quoted(line, sizeof(line), &at, opts->argv[i]) != 0) return refuse("the command for %s is too long", opts->host);
    }
    char **argv = calloc((size_t)tn + 3, sizeof(*argv));
    if (!argv) return 1;
    int n = 0;
    bool tty_added = login;
    for (int i = 0; i < tn; i++) {
        argv[n++] = transport[i];
        const char *base = strrchr(transport[i], '/');
        if (!tty_added && !strcmp(base ? base + 1 : transport[i], "ssh")) argv[n++] = "-t", tty_added = true;
    }
    if (!login) argv[n++] = line;
    struct backmux_start_options plain = *opts;
    plain.host = NULL;
    plain.shown_host = opts->host;
    plain.argc = n, plain.argv = argv;
    int rc = backmux_perform_start_options(inv, store, &plain);
    free(argv);
    return rc;
}

static int refuse(const char *fmt, const char *arg) {
    fprintf(stderr, "backmux: error: ");
    fprintf(stderr, fmt, arg);
    fputc('\n', stderr);
    return BACKMUX_EXIT_USAGE;
}

int backmux_start_remote(const struct backmux_invocation *inv, const struct backmux_store *store,
                         const struct backmux_start_options *opts) {
    const char *home = getenv("HOME");
    struct backmux_remote machine;
    int found = home ? backmux_remote_find(home, opts->host, &machine) : -1;
    if (found != 0)
        return refuse(found > 0 ? "no remote machine is named %s (backmux remote ls lists them)" : "cannot read the remote machines (%s)",
                      found > 0 ? opts->host : strerror(errno));
    if (!opts->console_mode || opts->restart_policy || opts->wait || opts->auto_remove || opts->shell)
        return refuse("%s runs a terminal: use -dt, or -t to attach (no --restart, -w, --rm or backmux shell)", "--host");
    char **transport = NULL;
    int tn = 0;
    if (backmux_split_words(machine.command, &transport, &tn) != 0 || tn == 0)
        return refuse("the command for %s cannot be read: check it with backmux remote ls", opts->host);
    struct remote_system sys;
    char why[400];
    if (remote_identify(home, &machine, transport, &sys, why, sizeof(why)) != 0) {
        backmux_free_argv_alloc(transport, tn);
        fprintf(stderr, "backmux: error: %s\n", why);
        return 1;
    }
    if (sys.kind == REMOTE_KIND_SSH) {
        int rc = start_plain(inv, store, opts, transport, tn);
        backmux_free_argv_alloc(transport, tn);
        return rc;
    }

    unsigned short cols = opts->size_cols ? (unsigned short)opts->size_cols : BACKMUX_TERM_DEFAULT_COLS;
    unsigned short rows = opts->size_rows ? (unsigned short)opts->size_rows : BACKMUX_TERM_DEFAULT_ROWS;
    struct winsize ws;
    if (!opts->size_cols && ioctl(STDOUT_FILENO, TIOCGWINSZ, &ws) == 0 && backmux_term_size_valid(ws.ws_col, ws.ws_row))
        cols = ws.ws_col, rows = ws.ws_row;

    char id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1], log_path[BACKMUX_PATH_MAX], sock[BACKMUX_PATH_MAX], cwd[BACKMUX_PATH_MAX];
    char material[ALIAS_MAX_LEN + 16];
    snprintf(material, sizeof(material), "remote:%s", opts->host);
    if (!getcwd(cwd, sizeof(cwd))) cwd[0] = '\0';
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    int64_t start_ns = (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec;
    if (backmux_reserve_run_id(store, material, opts->argc, opts->argv, cwd[0] ? cwd : NULL, start_ns, id) != 0) {
        backmux_free_argv_alloc(transport, tn);
        perror("backmux: failed to generate id");
        return 1;
    }
    int rc = backmux_generate_run_name_for_id(store, id, opts->run_name, name);
    if (rc != 0 || backmux_checked_snprintf(log_path, sizeof(log_path), "%s/%s.log", store->log_dir, id) != 0 ||
        backmux_format_console_sock_path(store, id, sock, sizeof(sock)) != 0) {
        backmux_abort_run_reservation(store, id);
        backmux_free_argv_alloc(transport, tn);
        return rc ? rc : 1;
    }
    int logfd = backmux_open_append_no_symlink(log_path);
    if (logfd >= 0) close(logfd);

    int ready[2];
    if (pipe(ready) != 0) {
        backmux_abort_run_reservation(store, id);
        backmux_free_argv_alloc(transport, tn);
        return 1;
    }
    struct remote_launch launch = {.store = store, .id = id, .log_path = log_path, .sock_path = sock, .host = opts->host,
                                   .name = name, .transport = transport, .argc = opts->argc, .argv = opts->argv,
                                   .cols = cols, .rows = rows};
    fflush(stdout);
    fflush(stderr);
    pid_t pid = fork();
    if (pid == 0) {
        close(ready[0]);
        (void)setsid();
        backmux_close_stdio_to_devnull();
        backmux_remote_relay(&launch, ready[1]);
    }
    close(ready[1]);
    char ok = 0;
    while (pid > 0 && read(ready[0], &ok, 1) < 0 && errno == EINTR) continue;
    close(ready[0]);
    backmux_free_argv_alloc(transport, tn);
    if (pid < 0 || ok != 'R') {
        if (pid > 0) (void)waitpid(pid, NULL, 0);
        backmux_abort_run_reservation(store, id);
        unlink(log_path);
        fprintf(stderr, "backmux: error: cannot open the console socket for the process on %s\n", opts->host);
        return 1;
    }

    struct backmux_run_record r;
    backmux_record_init_running(&r, id, log_path, pid, pid, pid, start_ns, start_ns);
    r.has_name = true;
    snprintf(r.name, sizeof(r.name), "%s", name);
    char boot[128];
    r.has_boot = backmux_current_boot_id(boot, sizeof(boot));
    if (r.has_boot) snprintf(r.boot_id, sizeof(r.boot_id), "%s", boot);
    backmux_read_proc_stat_tokens(pid, NULL, &r.proc_starttime_ticks);
    backmux_read_proc_exe(pid, &r.exe_dev, &r.exe_ino);
    r.pid_ns = backmux_current_pid_ns();
    r.has_console = true;
    snprintf(r.console_sock, sizeof(r.console_sock), "%s", sock);
    r.has_broker = true, r.broker_pid = pid;
    r.recipe.mode_tty = true;
    r.recipe.mode_detach = !opts->tail;
    r.recipe.compressed_output = true;
    r.recipe.has_size = opts->size_cols > 0;
    r.recipe.size_cols = opts->size_cols, r.recipe.size_rows = opts->size_rows;
    r.recipe.has_host = true;
    snprintf(r.recipe.host, sizeof(r.recipe.host), "%s", opts->host);
    if (backmux_format_argv_human(r.cmdline, sizeof(r.cmdline), opts->argc, opts->argv) != 0) snprintf(r.cmdline, sizeof(r.cmdline), "?");
    if (home && *home == '/') snprintf(r.effective_home, sizeof(r.effective_home), "%s", home);
    backmux_record_initial_launch(&r, opts->argc, opts->argv, cwd);
    char record_path[BACKMUX_PATH_MAX];
    if (backmux_write_record_atomic(store->record_dir, &r, opts->argc, opts->argv, record_path, sizeof(record_path)) != 0) {
        (void)kill(pid, SIGTERM);
        backmux_abort_run_reservation(store, id);
        perror("backmux: failed to write record");
        return 1;
    }
    struct backmux_history fresh = {.created_ns = r.created_unix_ns};
    (void)backmux_history_write(store, id, &fresh);
    backmux_abort_run_reservation(store, id);

    char display[ID_DISPLAY_HEX_LEN + 1];
    backmux_run_id_display(id, display);
    if (!opts->tail) {
        if (!opts->suppress_launch_id) printf("%s\n", id);
        fflush(stdout);
        backmux_sig_note(inv, "Started terminal %s (%s) on %s, PID %ld.\n", name, display, opts->host, (long)pid);
        return 0;
    }
    backmux_console_set_forward_term(true);
    backmux_prepare_mux(inv, store);
    int tail_rc = backmux_run_native_console(sock);
    if (tail_rc == 0 && backmux_after_attach(inv, store, &r, name, false)) tail_rc = 0;
    return tail_rc;
}
