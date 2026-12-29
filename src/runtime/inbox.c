#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "remote_internal.h"
#include "backmux/app.h"

/* Senders outside managed processes receive replies through named operator
 * inboxes (store/inbox.c). Recipients reply with the same backmux msg command
 * used for managed processes.
 *
 * The name belongs to the sender's harness: the first process above backmux
 * that is not a shell or a wrapper, identified by its name, pid, and start
 * time, when available. If no harness is found, the account UID identifies
 * the sender and "operator" is the preferred name if available. */

#define INBOX_POLL_MS 200

static bool is_wrapper(const char *comm) {
    static const char *const skip[] = {"sh",    "bash",  "zsh",    "dash",  "fish", "ksh",  "mksh",  "tcsh",
                                       "csh",   "env",   "timeout", "nohup", "nice", "stdbuf", "xargs", "time",
                                       "script", "sudo", "su", "runuser", "doas", "backmux", NULL};
    for (int i = 0; skip[i]; i++)
        if (!strcmp(comm, skip[i])) return true;
    return false;
}

/* The harness's identity, as "<comm> <pid> <start>"; false if it cannot be
 * told (the walk reaches init, or the process table is hidden). */
static bool harness_key(char *key, size_t n, char *comm_out, size_t comm_n) {
    pid_t pid = getppid();
    for (int depth = 0; depth < 16 && pid > 1; depth++) {
        pid_t ppid = 0;
        char comm[32];
        if (backmux_proc_parent_and_name(pid, &ppid, comm, sizeof(comm)) != 0) return false;
        if (!is_wrapper(comm)) {
            uint64_t start = 0;
            if (backmux_read_proc_stat_tokens(pid, NULL, &start) != 0) start = 0;
            snprintf(comm_out, comm_n, "%s", comm);
            return backmux_checked_snprintf(key, n, "%s %ld %llu", comm, (long)pid, (unsigned long long)start) == 0;
        }
        pid = ppid;
    }
    return false;
}

static int operator_name_for(const struct backmux_store *store, const char *key, const char *own, bool create,
                             char *name, size_t n, bool *made);

int backmux_operator_name(const struct backmux_store *store, bool create, char *name, size_t n, bool *made) {
    char key[128], comm[32] = "";
    if (!harness_key(key, sizeof(key), comm, sizeof(comm)))
        snprintf(key, sizeof(key), "operator uid %ld", (long)getuid());
    return operator_name_for(store, key, NULL, create, name, n, made);
}

/* A live inbox named by *word, also in its polite form ("Ada Chat" for
 * ada_chat, as help shows names); on a match *word is the inbox's name. */
bool backmux_inbox_target(const struct backmux_store *store, const char **word) {
    static _Thread_local char friendly[ALIAS_MAX_LEN + 1];
    if (backmux_valid_alias(*word) && backmux_inbox_live(store, *word)) return true;
    if (!backmux_friendly_name(*word, friendly, sizeof(friendly)) || !backmux_inbox_live(store, friendly)) return false;
    *word = friendly;
    return true;
}

/* The inbox this harness already answers to (or, with person, the
 * person's chat name), never making one: help names it, and help only
 * reads. 0: found; 1: none; -1: error. */
int backmux_operator_name_peek(const struct backmux_store *store, bool person, char *name, size_t n) {
    char dir[BACKMUX_PATH_MAX], key[128], comm[32] = "";
    struct stat st;
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/inbox", store->base) != 0 || stat(dir, &st) != 0) return 1;
    if (person) backmux_inbox_person_key(key, sizeof(key));
    else if (!harness_key(key, sizeof(key), comm, sizeof(comm)))
        snprintf(key, sizeof(key), "operator uid %ld", (long)getuid());
    return backmux_inbox_find(store, key, name, n);
}

/* The person's chat name: one per account, the same in every terminal (chat
 * follows them), their chosen chat-name when that is free, else generated.
 * It is an operator inbox like any sender's outside a process, so agents reply
 * to it with backmux msg. */
int backmux_person_chat_name(const struct backmux_store *store, const char *own, char *name, size_t n) {
    char key[64];
    backmux_inbox_person_key(key, sizeof(key));
    return operator_name_for(store, key, own && *own ? own : NULL, true, name, n, NULL);
}

/* The person's chat name changed to TO at once (backmux config set
 * chat-name, or a right-click on it on the bar). The conversation log and
 * which terminal shows chat (chat/<name>.log, .active) go with it. A
 * terminal that answered to the old name moves to the new one and keeps
 * the old one until it restarts (console/mux_chat.c). 0: renamed, from the
 * old name (to itself when nothing changed); 1: no chat name yet; -1: errno
 * says why (EEXIST: a process or another inbox has the name). */
int backmux_person_chat_rename(const struct backmux_store *store, const char *to, char *from, size_t n) {
    char key[64];
    backmux_inbox_person_key(key, sizeof(key));
    int lock = backmux_store_lock(store->record_dir);
    if (lock < 0) return errno == ENOENT ? 1 : -1; /* no store yet (root's personal one): no inbox to rename */
    int rc = backmux_inbox_find(store, key, from, n);
    if (rc == 0 && strcmp(from, to) != 0) rc = backmux_inbox_rename(store, from, to, key);
    if (rc == 0 && strcmp(from, to) != 0) {
        linked_chat_rename(store, from, to);
        char a[BACKMUX_PATH_MAX], b[BACKMUX_PATH_MAX];
        if (backmux_chat_path(store, from, "active", a, sizeof(a)) == 0 &&
            backmux_chat_path(store, to, "active", b, sizeof(b)) == 0 && access(b, F_OK) != 0)
            (void)rename(a, b);
    }
    int saved = errno;
    backmux_store_unlock(lock);
    errno = saved;
    return rc;
}

static int operator_name_for(const struct backmux_store *store, const char *key, const char *own, bool create,
                             char *name, size_t n, bool *made) {
    if (made) *made = false;
    /* One namespace with processes: keep lookup and claim together, so parallel
     * first sends share an inbox and a launch cannot take its name. Root's
     * personal store may not exist yet; make it before taking its lock. */
    char dir[BACKMUX_PATH_MAX];
    if (backmux_inbox_dir(store, dir, sizeof(dir)) != 0) return -1;
    int lock_fd = backmux_store_lock(store->record_dir);
    int rc = backmux_inbox_find(store, key, name, n), saved;
    if (rc <= 0 || !create) goto out; /* 0: it has one; -1: error; 1: none */
    /* A generated name, as a process gets: from a hash of the key, stepping on
     * while the name is taken by a process or another inbox. */
    for (unsigned salt = 0; salt < 64; salt++) {
        struct sha256_ctx h;
        unsigned char digest[32];
        char hex[65];
        backmux_sha256_init(&h);
        backmux_sha256_update(&h, key, strlen(key));
        backmux_sha256_update(&h, &salt, sizeof(salt));
        backmux_sha256_final(&h, digest);
        backmux_hex_encode(digest, sizeof(digest), hex, sizeof(hex));
        char cand[ALIAS_MAX_LEN + 1];
        const char *want = salt == 0 && own ? own : salt == 0 && !strncmp(key, "operator uid ", 13) ? "operator" : NULL;
        if (backmux_pick_run_name_locked(store, hex, want, cand) != 0) continue;
        if (backmux_inbox_claim(store, cand, key) == 0) {
            if (made) *made = true;
            rc = backmux_checked_snprintf(name, n, "%s", cand) == 0 ? 0 : -1;
            goto out;
        }
        if (errno != EEXIST) {
            rc = -1;
            goto out;
        }
    }
    errno = EEXIST;
    rc = -1;
out:
    saved = errno;
    backmux_store_unlock(lock_fd);
    errno = saved;
    return rc;
}

void backmux_operator_first_note(const char *name) {
    fprintf(stderr,
            "backmux: sender %s is outside any managed process. Replies use an operator inbox\n"
            "that expires after 60 minutes of inactivity:\n"
            "  backmux inbox                    Read retained messages\n"
            "  backmux inbox --wait             Wait for an unread message\n"
            "  backmux monitor                  Follow incoming messages\n"
            "  backmux msg <target> TEXT --wait-reply   Send and wait for a new message\n",
            name);
}

/* ---- reading -------------------------------------------------------------- */

struct inbox_reader {
    bm_inbox_emit emit;
    void *context;
    int wake_fd;
    enum bm_inbox_status status;
};

struct print_ctx {
    struct inbox_reader *reader;
    struct bm_chat_addresses *book;
    const char *name;
    const struct backmux_store *store;
    struct backmux_secret_masker *masker;
    bool initialized, failed, stop_after_one;
};

static int print_one(time_t at, const char *from, const char *text, size_t len, void *vctx) {
    struct print_ctx *p = vctx;
    struct tm tmv;
    char when[16] = "";
    if (localtime_r(&at, &tmv)) strftime(when, sizeof(when), "%H:%M", &tmv);
    if (!p->reader && !p->initialized) {
        p->masker = backmux_secret_masker_open(p->store, &p->failed);
        p->initialized = true;
        if (p->failed) return -1;
    }
    char *line = NULL;
    char key[BM_CHAT_ADDRESS_CAP], label[BM_CHAT_ADDRESS_CAP];
    if (strchr(from, '@') && !p->book) p->book = bm_chat_addresses_open(p->store->base);
    if (bm_chat_address(p->book, from, key, label)) from = label;
    int n = asprintf(&line, "[%s from %s] %.*s\n", when, from, (int)len, text);
    if (n < 0) p->failed = true;
    else if (p->reader) {
        struct inbox_reader *r = p->reader;
        bool accepted = r->emit(r->context, p->name, (int64_t)at, from, text, line);
        free(line);
        if (!accepted) {
            r->status = BM_INBOX_STOPPED;
            return -1;
        }
    } else {
        p->failed = backmux_secret_mask_write(p->masker, STDOUT_FILENO, line, (size_t)n) != 0;
        free(line);
    }
    return p->failed ? -1 : p->stop_after_one;
}

/* A monitor can outlive the vault it started with. Refresh the mask for
 * each batch of unread messages. Leave the read position alone on failure. */
static int print_messages(const struct backmux_store *store, const char *name, off_t off,
                          off_t *next, bool stop_after_one, struct inbox_reader *reader) {
    struct print_ctx p = {.store = store, .stop_after_one = stop_after_one, .reader = reader, .name = name};
    int got = backmux_inbox_read(store, name, off, next, print_one, &p);
    bm_chat_addresses_close(p.book);
    backmux_secret_masker_close(p.masker);
    if (p.failed) {
        errno = EIO;
        return -1;
    }
    return got;
}

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

int backmux_parse_inbox_timeout_ms(const char *text, long *value) {
    if (!text || !*text) return -1;
    char *end = NULL;
    errno = 0;
    long ms = strtol(text, &end, 10);
    if (end == text || *end || errno == ERANGE || ms < 0) return -1;
    *value = ms;
    return 0;
}

/* Wait for messages on events: the inbox folder reports a .msgs file made or
 * a name removed, and the name's .msgs reports an append (macOS reports
 * appends only on the file itself). Expiry is a time, so each wait is also
 * bounded by when the name would stop being live; every wake reads again. */
static int wait_messages(const struct backmux_store *store, const char *name, off_t from_off, bool forever_each,
                         long timeout_ms, struct inbox_reader *reader) {
    int64_t started = mono_ms();
    off_t off = from_off;
    char dir[BACKMUX_PATH_MAX], msgs[BACKMUX_PATH_MAX];
    bool paths = backmux_inbox_dir(store, dir, sizeof(dir)) == 0 &&
                 backmux_inbox_msgs_path(store, name, msgs, sizeof(msgs)) == 0;
    bool dir_armed = false, msgs_armed = false;
    struct backmux_event_watch w;
    backmux_event_watch_init(&w);
    int rc;
    if (reader && backmux_event_watch_add_fd(&w, reader->wake_fd) < 0) {
        backmux_event_watch_close(&w);
        return 1;
    }
    for (;;) {
        /* Armed before reading, so a message written in between still wakes the wait. */
        if (paths && !dir_armed) dir_armed = backmux_event_watch_add_dir(&w, dir);
        if (paths && !msgs_armed && access(msgs, F_OK) == 0) msgs_armed = backmux_event_watch_add_file(&w, -1, msgs);
        off_t next = off;
        int got = print_messages(store, name, off, &next, !forever_each, reader);
        if (got < 0) {
            if (!reader) fprintf(stderr, "backmux: cannot read the inbox of %s: %s\n", name, strerror(errno));
            rc = 1;
            break;
        }
        /* Only new messages move the mark: writing .seen changes the folder,
         * which would wake this wait again. */
        if (next > off && backmux_inbox_mark_seen(store, name, next) != 0) {
            if (reader) reader->status = BM_INBOX_MARK_FAILED;
            else fprintf(stderr, "backmux: cannot mark replies read for %s: %s\n", name, strerror(errno));
            rc = 1;
            break;
        }
        if (reader && reader->status == BM_INBOX_STOPPED) {
            rc = 0;
            break;
        }
        off = next;
        if (got > 0 && !forever_each) {
            rc = 0;
            break;
        }
        long live_s = backmux_inbox_live_left_s(store, name);
        if (live_s <= 0) {
            if (!reader) fprintf(stderr, "backmux: the inbox of %s has expired\n", name);
            rc = 8;
            break;
        }
        int64_t wait_ms = (int64_t)live_s * 1000;
        if (timeout_ms > 0) {
            int64_t left = timeout_ms - (mono_ms() - started);
            if (left <= 0) {
                if (forever_each)
                    fprintf(stderr, "backmux: monitoring %s ended after %ld ms\n", name, timeout_ms);
                else
                    fprintf(stderr, "backmux: no reply for %s within %ld ms\n", name, timeout_ms);
                rc = 7;
                break;
            }
            if (left < wait_ms) wait_ms = left;
        }
        /* An inbox folder the system cannot watch: look again every 200 ms. */
        if ((!dir_armed || (!msgs_armed && access(msgs, F_OK) == 0)) && wait_ms > INBOX_POLL_MS)
            wait_ms = INBOX_POLL_MS;
        unsigned events = backmux_event_watch_wait(&w, wait_ms > INT_MAX ? INT_MAX : (int)wait_ms);
        if (reader && (events & BACKMUX_EVENT_FD)) {
            reader->status = BM_INBOX_STOPPED;
            rc = 0;
            break;
        }
        if (events & BACKMUX_EVENT_ERROR) {
            if (!reader) fputs("backmux: cannot wait for inbox updates\n", stderr);
            rc = 1;
            break;
        }
    }
    backmux_event_watch_close(&w);
    return rc;
}

int backmux_inbox_wait(const struct backmux_store *store, const char *name, off_t from_off, bool forever_each,
                       long timeout_ms) {
    return wait_messages(store, name, from_off, forever_each, timeout_ms, NULL);
}

static enum bm_inbox_status retained(const struct backmux_store *store, const char *name, struct inbox_reader *reader) {
    off_t end = 0;
    if (print_messages(store, name, 0, &end, false, reader) < 0) return BM_INBOX_READ_FAILED;
    if (reader && reader->status == BM_INBOX_STOPPED) return BM_INBOX_STOPPED;
    return backmux_inbox_mark_seen(store, name, end) == 0 ? BM_INBOX_OK : BM_INBOX_MARK_FAILED;
}

static enum bm_inbox_status own_inbox(const struct backmux_store *store, char *name, size_t n) {
    const char *id = getenv("BACKMUX_ID");
    if (id && *id) return BM_INBOX_MANAGED;
    int found = backmux_operator_name(store, false, name, n, NULL);
    return found < 0 ? BM_INBOX_READ_FAILED : found ? BM_INBOX_MISSING : BM_INBOX_OK;
}

int bm_inbox_read(const char *directory, int wake_fd, bm_inbox_emit emit, void *context) {
    struct backmux_store store;
    char name[ALIAS_MAX_LEN + 1];
    if (!directory || !emit || backmux_init_user_store_dir(directory, &store)) return BM_INBOX_READ_FAILED;
    enum bm_inbox_status status = own_inbox(&store, name, sizeof(name));
    if (status) return status;
    if (!emit(context, name, 0, NULL, NULL, NULL)) return BM_INBOX_STOPPED;
    struct inbox_reader reader = {.emit = emit, .context = context, .wake_fd = wake_fd};
    if (wake_fd < 0) return retained(&store, name, &reader);
    int rc = wait_messages(&store, name, backmux_inbox_seen(&store, name), true, 0, &reader);
    if (reader.status) return reader.status;
    return rc == 8 ? BM_INBOX_EXPIRED : BM_INBOX_READ_FAILED;
}

/* ---- backmux inbox ---------------------------------------------------------- */

static const char inbox_usage[] = "usage: backmux inbox [<name>] [--wait | --monitor] [--timeout <ms>]\n";
static const char monitor_usage[] = "usage: backmux monitor [<name>] [--timeout <ms>]\n";

static int inbox_action_impl(const struct backmux_store *user_store, int argc, char **argv, bool monitor_mode) {
    const char *usage = monitor_mode ? monitor_usage : inbox_usage;
    const char *name_arg = NULL;
    bool wait = false, monitor = monitor_mode;
    long timeout_ms = 0;
    for (int i = 0; i < argc; i++) {
        const char *a = argv[i];
        if (!strcmp(a, "-h") || !strcmp(a, "--help")) return BACKMUX_RC_SHOW_HELP;
        if (!monitor_mode && !strcmp(a, "--wait")) wait = true;
        else if (!monitor_mode && !strcmp(a, "--monitor")) monitor = true;
        else if (!strcmp(a, "--timeout") || !strncmp(a, "--timeout=", 10)) {
            const char *v = a[9] == '=' ? a + 10 : (i + 1 < argc ? argv[++i] : NULL);
            if (backmux_parse_inbox_timeout_ms(v, &timeout_ms) != 0) {
                fprintf(stderr, "backmux: error: --timeout takes milliseconds (0..%ld; 0 = never)\n%s",
                        LONG_MAX, usage);
                return BACKMUX_EXIT_USAGE;
            }
        } else if (a[0] == '-') {
            fprintf(stderr, "backmux: error: unknown flag '%s'\n%s", a, usage);
            return BACKMUX_EXIT_USAGE;
        } else if (!name_arg) name_arg = a;
        else {
            fputs(usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (wait && monitor) {
        fprintf(stderr, "backmux: error: --wait and --monitor cannot be combined\n%s", usage);
        return BACKMUX_EXIT_USAGE;
    }
    char name[ALIAS_MAX_LEN + 1];
    if (name_arg) {
        if (!backmux_valid_alias(name_arg) || !backmux_inbox_live(user_store, name_arg)) {
            fprintf(stderr, "backmux: %s has no inbox (inboxes expire an hour after their last use)\n", name_arg);
            return BACKMUX_EXIT_NO_TARGET;
        }
        snprintf(name, sizeof(name), "%s", name_arg);
    } else {
        enum bm_inbox_status status = own_inbox(user_store, name, sizeof(name));
        if (status == BM_INBOX_MANAGED) {
            fprintf(stderr, "backmux: this command runs inside a managed process; use backmux msg --received\n"
                            "to read its received-message history\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (status == BM_INBOX_READ_FAILED) {
            fprintf(stderr, "backmux: cannot resolve the outside sender's inbox: %s\n", strerror(errno));
            return 1;
        }
        if (status == BM_INBOX_MISSING) {
            fprintf(stderr, "backmux: no operator inbox exists for this sender; send with backmux msg "
                            "from outside a managed process to create one\n");
            return BACKMUX_EXIT_NO_TARGET;
        }
    }
    /* --wait and --monitor start at the first unread message, so one that
     * came while nobody was waiting is not missed. A plain listing shows
     * every message still kept, and marks them read. */
    if (wait || monitor) return backmux_inbox_wait(user_store, name, backmux_inbox_seen(user_store, name), monitor, timeout_ms);
    enum bm_inbox_status result = retained(user_store, name, NULL);
    if (result != BM_INBOX_OK) {
        fprintf(stderr, "backmux: cannot %s for %s: %s\n",
                result == BM_INBOX_MARK_FAILED ? "mark replies read" : "print the inbox", name, strerror(errno));
        return 1;
    }
    return 0;
}

int backmux_cmd_inbox_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc,
                          char **argv) {
    (void)inv;
    return inbox_action_impl(user_store, argc, argv, false);
}

int backmux_cmd_monitor_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc,
                            char **argv) {
    (void)inv;
    return inbox_action_impl(user_store, argc, argv, true);
}
