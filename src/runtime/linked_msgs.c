#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"

#include <dirent.h>
#include <sys/file.h>

/* runtime/linked_msgs.c - backmux msg NAME@MACHINE
 * (docs/linked-workspaces.md, section 12, rules 3 and 4).
 *
 * The message runs as backmux msg NAME on MACHINE, over the machine's
 * command or, for a machine that links this one, over the link
 * (linked_commands.c). The sender goes with it as BACKMUX_LINK_SENDER,
 * "LABEL HOST MACHINE-ID": the sender's name here, this machine's host
 * name, and this store's ID (linked_self_id). There, backmux msg names the
 * sender LABEL@NAME, where NAME is that machine's name for this one: the
 * name its link keeps this machine's list under (backmux_linked_sender).
 *
 * When the machine cannot be reached and it is linked, the message is
 * held in <store>/links/MACHINE.queue/, one file each, and the link sends
 * them in order once it is up again (backmux remote _flush MACHINE, which
 * the link starts). A message is held for at most an hour. While a message
 * is held for a machine, a new one waits behind it. */

#define HOLD_MS (60LL * 60 * 1000)

static int64_t wall_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

/* ---- the sender ----------------------------------------------------------- */

bool backmux_linked_sender(const struct backmux_store *store, char *out, size_t n) {
    const char *env = getenv("BACKMUX_LINK_SENDER");
    char label[ALIAS_MAX_LEN + 2], host[ALIAS_MAX_LEN + 2], id[LINKED_TOKEN_LEN + 2], extra[2];
    if (!env || sscanf(env, "%65s %65s %17s %1s", label, host, id, extra) != 3) return false;
    if (!(backmux_valid_alias(label) || backmux_valid_id_prefix(label)) || !backmux_valid_alias(host) ||
        !linked_valid_token(id))
        return false;
    /* That machine's name here: the list kept with its ID; a remote
     * machine's name before a name its link gave. */
    char dir[BACKMUX_PATH_MAX], name[ALIAS_MAX_LEN + 1] = "";
    bool remote_name = false;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    DIR *d = linked_path(store, "", "", dir, sizeof(dir)) == 0 ? opendir(dir) : NULL;
    for (struct dirent *e; d && (e = readdir(d));) {
        size_t len = strlen(e->d_name);
        if (len < 6 || len - 5 > ALIAS_MAX_LEN || strcmp(e->d_name + len - 5, ".list")) continue;
        char path[BACKMUX_PATH_MAX], *text = NULL, each[ALIAS_MAX_LEN + 1], want[LINKED_TOKEN_LEN + 12];
        snprintf(each, sizeof(each), "%.*s", (int)(len - 5), e->d_name);
        snprintf(want, sizeof(want), "\nmachine %s\n", id);
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0 ||
            backmux_read_owned_file_no_symlink(path, &text) != 0)
            continue;
        bool match = strstr(text, want) != NULL;
        free(text);
        struct backmux_remote m;
        bool is_remote = home && backmux_remote_find(home, each, &m) == 0;
        if (match && (!name[0] || (is_remote && !remote_name))) {
            snprintf(name, sizeof(name), "%s", each);
            remote_name = is_remote;
        }
    }
    if (d) closedir(d);
    snprintf(out, n, "%s@%s", label, name[0] ? name : host);
    return true;
}

/* The sender here, as BACKMUX_LINK_SENDER says it there; opname is the
 * inbox name of a sender outside any process (made when needed). The pane
 * is found as for a local message (runtime/msg_sender.c); -2 when that
 * refused, having said why. */
static int sender_here(const struct backmux_store *store, const char *as, char *line, size_t n, char *opname,
                       size_t on, bool *made, const char *chat_person) {
    char label[ALIAS_MAX_LEN + 1] = "", host[ALIAS_MAX_LEN + 1], self[LINKED_TOKEN_LEN + 1], pane[ID_STR_LEN];
    /* A person sending from the chat window already has an inbox. The
     * compositor may itself be nested inside a managed terminal. */
    if (chat_person) {
        if (!backmux_valid_alias(chat_person)) return -1;
        snprintf(label, sizeof(label), "%s", chat_person);
        goto address;
    }
    if (backmux_msg_sender(store, as, pane) != 0) return -2;
    const char *id = pane[0] ? pane : getenv("BACKMUX_ID"), *env_name = pane[0] ? NULL : getenv("BACKMUX_NAME");
    if (id && backmux_valid_id(id)) {
        struct backmux_run_record r;
        char path[BACKMUX_PATH_MAX], display[ID_DISPLAY_HEX_LEN + 1];
        if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) == 0) {
            if (r.has_name && r.name[0]) snprintf(label, sizeof(label), "%s", r.name);
            backmux_free_run_record(&r);
        }
        if (!label[0]) snprintf(label, sizeof(label), "%s", backmux_run_id_display(id, display));
    } else if (env_name && backmux_valid_alias(env_name)) {
        snprintf(label, sizeof(label), "%s", env_name);
    } else if (backmux_operator_name(store, true, opname, on, made) == 0) {
        snprintf(label, sizeof(label), "%s", opname);
    }
address:
    if (!label[0] || linked_self_id(store, self) != 0) return -1;
    linked_host(host, sizeof(host));
    snprintf(line, n, "%s %s %s", label, host, self);
    return 0;
}

/* ---- sending ---------------------------------------------------------------- */

/* Whether messages to machine are held while it cannot be reached: a
 * remote machine here that is linked, or a machine that links this one
 * (<store>/links/MACHINE.from, which its link keeps). */
static bool holds_for(const struct backmux_store *store, const char *home, const char *machine) {
    struct backmux_remote m;
    char path[BACKMUX_PATH_MAX];
    if (backmux_remote_find(home, machine, &m) == 0) return m.linked;
    return linked_path(store, machine, ".from", path, sizeof(path)) == 0 && backmux_path_exists(path);
}

/* Runs backmux msg NAME [--no-enter] -- TEXT on machine. Its exit status,
 * or -1 when the machine cannot be reached and nothing ran. */
static int deliver(const struct backmux_store *store, const char *home, const char *machine, const char *name,
                   const char *sender, bool submit, const char *text, bool quiet) {
    char *w[5];
    int nw = 0;
    w[nw++] = "msg", w[nw++] = (char *)name;
    if (!submit) w[nw++] = "--no-enter";
    w[nw++] = "--", w[nw++] = (char *)text;
    struct backmux_remote m;
    if (backmux_remote_find(home, machine, &m) != 0) {
        char sock[BACKMUX_PATH_MAX];
        if (linked_path(store, machine, ".sock", sock, sizeof(sock)) != 0 || !backmux_path_exists(sock)) return -1;
        return linked_words_back(store, machine, w, nw, sender, quiet);
    }
    char script[16384], **cmd = NULL;
    size_t used = (size_t)snprintf(script, sizeof(script), REMOTE_FIND_BACKMUX "BACKMUX_LINK_SENDER=");
    int nc = 0;
    if (remote_put_quoted(script, sizeof(script), &used, sender) != 0) return BACKMUX_EXIT_USAGE;
    used += (size_t)snprintf(script + used, sizeof(script) - used, "; export BACKMUX_LINK_SENDER; exec \"$b\"");
    for (int i = 0; i < nw; i++) {
        if (used + 2 >= sizeof(script)) return BACKMUX_EXIT_USAGE;
        script[used++] = ' ';
        if (remote_put_quoted(script, sizeof(script), &used, w[i]) != 0) {
            fprintf(stderr, "backmux: error: the message is too long to send to %s\n", machine);
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (backmux_split_words(m.command, &cmd, &nc) != 0 || !nc) return 1;
    char **argv = calloc((size_t)nc + 2, sizeof(*argv));
    if (!argv) {
        backmux_free_argv_alloc(cmd, nc);
        return 1;
    }
    memcpy(argv, cmd, (size_t)nc * sizeof(*argv));
    argv[nc] = script;
    fflush(NULL);
    pid_t pid = fork();
    if (pid == 0) {
        int null = open("/dev/null", O_RDWR);
        if (null >= 0) dup2(null, STDIN_FILENO);
        if (null >= 0 && quiet) dup2(null, STDOUT_FILENO), dup2(null, STDERR_FILENO);
        execvp(argv[0], argv);
        _exit(127);
    }
    free(argv);
    backmux_free_argv_alloc(cmd, nc);
    int status = 0;
    while (pid > 0 && waitpid(pid, &status, 0) < 0 && errno == EINTR) continue;
    if (pid < 0 || !WIFEXITED(status)) return 1;
    /* ssh's own failure: the machine was not reached */
    return WEXITSTATUS(status) == 255 ? -1 : WEXITSTATUS(status);
}

/* ---- held messages: <store>/links/MACHINE.queue/TIME-PID.msg --------------
 * Each holds "NAME SUBMIT", the sender line, and then the text. */

static int queue_dir(const struct backmux_store *store, const char *machine, char *out, size_t n) {
    char base[BACKMUX_PATH_MAX];
    if (linked_path(store, machine, ".queue", base, sizeof(base)) != 0 || backmux_mkdir_p_mode(base, 0700) != 0) return -1;
    return backmux_checked_snprintf(out, n, "%s", base);
}

static int by_name(const void *a, const void *b) {
    return strcmp(*(char *const *)a, *(char *const *)b);
}

/* The held files, oldest first (their names start with the time); those
 * past the hour removed. The count, or -1. */
static int held_files(const char *dir, char ***out) {
    DIR *d = opendir(dir);
    int n = 0, cap = 0;
    char **names = NULL;
    for (struct dirent *e; d && (e = readdir(d));) {
        size_t len = strlen(e->d_name);
        if (len < 5 || strcmp(e->d_name + len - 4, ".msg")) continue;
        if (wall_ms() - atoll(e->d_name) > HOLD_MS) {
            char path[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) == 0) (void)unlink(path);
            continue;
        }
        if (n == cap) {
            char **more = realloc(names, (size_t)(cap = cap ? cap * 2 : 16) * sizeof(*names));
            if (!more) break;
            names = more;
        }
        if (!(names[n] = strdup(e->d_name))) break;
        n++;
    }
    if (d) closedir(d);
    if (n) qsort(names, (size_t)n, sizeof(*names), by_name);
    *out = names;
    return n;
}

static void free_names(char **names, int n) {
    for (int i = 0; i < n; i++) free(names[i]);
    free(names);
}

bool linked_queue_waiting(const struct backmux_store *store, const char *machine) {
    char dir[BACKMUX_PATH_MAX], **names = NULL;
    if (linked_path(store, machine, ".queue", dir, sizeof(dir)) != 0 || !backmux_path_exists(dir)) return false;
    int n = held_files(dir, &names);
    free_names(names, n);
    return n > 0;
}

static int hold(const struct backmux_store *store, const char *machine, const char *name, const char *sender, bool submit,
                const char *text) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX];
    if (queue_dir(store, machine, dir, sizeof(dir)) != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%s/%013lld-%d.msg", dir, (long long)wall_ms(), (int)getpid()) != 0 ||
        backmux_checked_snprintf(tmp, sizeof(tmp), "%s.tmp", path) != 0)
        return -1;
    FILE *f = fopen(tmp, "wx");
    if (!f) return -1;
    bool ok = fprintf(f, "%s %d\n%s\n%s", name, submit ? 1 : 0, sender, text) > 0;
    ok = fclose(f) == 0 && ok;
    if (!ok || rename(tmp, path) != 0) {
        (void)unlink(tmp);
        return -1;
    }
    return 0;
}

int linked_flush(const struct backmux_store *store, const char *home, const char *machine) {
    char dir[BACKMUX_PATH_MAX], lock_path[BACKMUX_PATH_MAX], **names = NULL;
    if (queue_dir(store, machine, dir, sizeof(dir)) != 0 ||
        backmux_checked_snprintf(lock_path, sizeof(lock_path), "%s/lock", dir) != 0)
        return 1;
    int lock = open(lock_path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (lock < 0) return 1;
    if (flock(lock, LOCK_EX | LOCK_NB) != 0) {
        close(lock);
        return 1; /* another sender may still have a message in flight */
    }
    int n = held_files(dir, &names);
    int status = n < 0 ? 1 : 0;
    for (int i = 0; i < n; i++) {
        char path[BACKMUX_PATH_MAX], *text = NULL, name[BACKMUX_AT_MACHINE_MAX], sender[LINKED_SENDER_MAX] = "";
        int submit = 1;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, names[i]) != 0 ||
            backmux_read_owned_file_no_symlink(path, &text) != 0) {
            status = 1;
            continue;
        }
        char *line2 = strchr(text, '\n'), *body = line2 ? strchr(line2 + 1, '\n') : NULL;
        int rc = 0;
        if (line2 && body && sscanf(text, "%129s %d", name, &submit) == 2 && (size_t)(body - line2 - 1) < sizeof(sender)) {
            snprintf(sender, sizeof(sender), "%.*s", (int)(body - line2 - 1), line2 + 1);
            rc = deliver(store, home, machine, name, sender, submit != 0, body + 1, true);
        }
        if (rc != 0 && rc != -1) {
            /* refused there: a sender outside any process hears why */
            char label[ALIAS_MAX_LEN + 1] = "", note[400];
            if (sscanf(sender, "%64s", label) == 1 && backmux_inbox_live(store, label)) {
                int k = snprintf(note, sizeof(note), "the message held for %s@%s was not delivered (exit %d)", name,
                                 machine, rc);
                (void)backmux_inbox_deliver(store, label, "backmux", note, (size_t)k);
            }
        }
        free(text);
        if (rc == -1) {
            status = 1;
            break; /* down again: the rest wait */
        }
        if (unlink(path) != 0 && errno != ENOENT) status = 1;
    }
    free_names(names, n);
    close(lock);
    return status;
}

/* ---- backmux msg NAME@MACHINE -------------------------------------------- */

int linked_msg(const struct backmux_store *store, const char *home, const char *machine, const char *name, int argc,
               char **argv, int target, const char *chat_person) {
    bool submit = true, wait_reply = false, from_stdin = false, literal = false;
    const char *as = NULL;
    long timeout_ms = 0;
    char *text = NULL;
    size_t len = 0;
    for (int i = 0; i < argc; i++) {
        const char *a = argv[i], *word = NULL;
        char *v = NULL;
        if (i == target) continue;
        if (literal || a[0] != '-' || !a[1]) word = a;
        else if (!strcmp(a, "--")) literal = true;
        else if (!strcmp(a, "--no-enter")) submit = false;
        else if (!strcmp(a, "--wait-reply")) wait_reply = true;
        else if (!strcmp(a, "--stdin")) from_stdin = true;
        else if (!strcmp(a, "--as") || !strncmp(a, "--as=", 5)) {
            as = a[4] == '=' ? a + 5 : i + 1 < argc ? argv[++i] : NULL;
            if (!as || !*as) {
                fprintf(stderr, "backmux: error: --as takes the name of the pane the message is sent from\n");
                free(text);
                return BACKMUX_EXIT_USAGE;
            }
        } else if (!strcmp(a, "--timeout") || !strncmp(a, "--timeout=", 10)) {
            const char *value = a[9] == '=' ? a + 10 : i + 1 < argc ? argv[++i] : NULL;
            if (backmux_parse_inbox_timeout_ms(value, &timeout_ms) != 0) {
                fprintf(stderr, "backmux: error: --timeout takes milliseconds (0 = never)\n");
                free(text);
                return BACKMUX_EXIT_USAGE;
            }
        } else {
            free(text);
            return -2; /* --received, --help, or an unknown option: the command there answers */
        }
        if (!word) continue;
        size_t wl = strlen(word);
        if (!(v = realloc(text, len + wl + 2))) goto oom;
        text = v;
        if (len) text[len++] = ' ';
        memcpy(text + len, word, wl + 1);
        len += wl;
    }
    if (from_stdin) { /* read here: the command there has no standard input */
        char buf[16384];
        bool first = true;
        for (ssize_t r; (r = read(STDIN_FILENO, buf, sizeof(buf))) != 0;) {
            if (r < 0 && errno == EINTR) continue;
            if (r < 0) break;
            char *v = realloc(text, len + (size_t)r + 2);
            if (!v) goto oom;
            text = v;
            if (first && len) text[len++] = ' ';
            first = false;
            memcpy(text + len, buf, (size_t)r);
            len += (size_t)r;
            text[len] = '\0';
        }
        if (!backmux_msg_stdin_size(text, &len)) {
            free(text);
            return 1;
        }
        if (text) text[len] = '\0';
    }
    if (!len) {
        free(text);
        return -2; /* nothing to send: the command there shows its usage */
    }
    char sender[LINKED_SENDER_MAX], opname[ALIAS_MAX_LEN + 1] = "";
    bool made = false;
    int named = sender_here(store, as, sender, sizeof(sender), opname, sizeof(opname), &made, chat_person);
    if (named != 0) {
        if (named == -1) fprintf(stderr, "backmux: error: cannot name the sender: %s\n", strerror(errno));
        free(text);
        return 1;
    }
    if (wait_reply && !opname[0]) {
        fprintf(stderr, "backmux: message not sent: --wait-reply is for senders outside backmux.\n"
                        "Replies arrive as input here: send without it (msg --received lists them).\n");
        free(text);
        return BACKMUX_EXIT_USAGE;
    }
    off_t reply_from = opname[0] ? backmux_inbox_size(store, opname) : 0;
    bool behind = linked_queue_waiting(store, machine);
    int rc = behind ? -1 : deliver(store, home, machine, name, sender, submit, text, false);
    if (rc == -1 && holds_for(store, home, machine)) {
        if (hold(store, machine, name, sender, submit, text) != 0) {
            fprintf(stderr, "backmux: error: cannot hold the message for %s: %s\n", machine, strerror(errno));
            rc = 1;
        } else {
            if (getenv("BACKMUX_API_MSG_SIZE")) puts("@msg queued - link_down");
            fprintf(stderr, "backmux: %s cannot be reached: the message to %s@%s is held, and sent when the link is up again "
                            "(for up to an hour)\n", machine, name, machine);
            rc = 0;
        }
    } else if (rc == -1) {
        fprintf(stderr, "backmux: error: %s cannot be reached, and it is not linked: the message was not sent\n", machine);
        rc = 1;
    }
    free(text);
    if (rc == 0 && made) backmux_operator_first_note(opname);
    if (rc == 0 && wait_reply) rc = backmux_inbox_wait(store, opname, reply_from, false, timeout_ms);
    return rc;
oom:
    free(text);
    fprintf(stderr, "backmux: error: out of memory\n");
    return 1;
}
