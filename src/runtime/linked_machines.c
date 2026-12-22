#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"

#include <sys/file.h>

/* runtime/linked_machines.c - linked machines (docs/linked-workspaces.md,
 * section 8): the link, and what backmux serves to a machine linked to it.
 *
 * The link is a process of its own (backmux remote _link NAME), not part of
 * a terminal, because it belongs to the machine (section 9, rule 5). It
 * runs the machine's command with backmux remote serve --link HOST there,
 * which sends that machine's process records whenever they change:
 *   list
 *   p ID KIND SAVED NAME AGENT COMMAND
 *   y LAYOUT LINE      a line of a saved layout (linked_layouts.c)
 *   end
 * Each side sends its own list, with "machine ID" (the store's own ID,
 * linked_self_id) after "list", and keeps the other's in
 * <store>/links/NAME.list ("pid PID" of the process that keeps it, then the
 * list's lines), which the Record Manager reads (console/mux_links.c); NAME
 * is the remote machine's name here, or the host name the linking machine
 * gave. The served side also listens on <store>/links/NAME.sock, where its
 * terminals ask for a stream back from the linking machine
 * (linked_streams.c): their "open TOKEN ID" goes up the link. <store>/links/NAME.status says how the link
 * stands. A terminal attaches one of those processes through backmux
 * remote _console NAME ID, which runs backmux remote serve --console ID
 * there: its standard input and output are then that process's console.
 * The console protocol runs over it unchanged. */

#define LINK_NO_WATCH_MS 1000
#define INBOX_RENEW_MS (BACKMUX_INBOX_TTL_S * 500)
#define LINK_RETRY_MS 5000
#define LINK_BATCH (256 * 1024)

#define FIND_BACKMUX REMOTE_FIND_BACKMUX

static volatile sig_atomic_t stopping;
static volatile sig_atomic_t stop_wake = -1; /* wakes a link waiting for input or reconnecting */
static void on_stop(int sig) {
    (void)sig;
    stopping = 1;
    if (stop_wake >= 0) { int e = errno; (void)!write(stop_wake, "x", 1); errno = e; }
}

static int start_wake(int wake[2]) {
    if (backmux_cloexec_pipe(wake) < 0) return -1;
    if (fcntl(wake[0], F_SETFL, O_NONBLOCK) < 0 || fcntl(wake[1], F_SETFL, O_NONBLOCK) < 0) {
        close(wake[0]);
        close(wake[1]);
        return -1;
    }
    stop_wake = wake[1];
    return 0;
}

static void close_wake(int wake[2]) {
    stop_wake = -1;
    close(wake[0]);
    close(wake[1]);
}

static void drain_wake(int fd) {
    char buf[64];
    while (read(fd, buf, sizeof(buf)) > 0) continue;
}

int linked_path(const struct backmux_store *store, const char *name, const char *suffix, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/links", store->base) != 0 || backmux_mkdir_p_mode(dir, 0700) != 0)
        return -1;
    return backmux_checked_snprintf(out, n, "%s/%s%s", dir, name, suffix);
}

static void drop_file(const struct backmux_store *store, const char *name, const char *suffix) {
    char path[BACKMUX_PATH_MAX];
    if (linked_path(store, name, suffix, path, sizeof(path)) == 0) (void)unlink(path);
}

void linked_host(char *out, size_t n) {
    char host[256] = "";
    if (gethostname(host, sizeof(host) - 1) != 0) host[0] = '\0';
    host[strcspn(host, ".")] = '\0'; /* rich-desktop.local: rich-desktop */
    for (char *c = host; *c; c++)
        if (!isalnum((unsigned char)*c) && *c != '-' && *c != '_') *c = '-';
    const char *start = host;
    while (*start == '-') start++;
    snprintf(out, n, "%.*s", ALIAS_MAX_LEN, start);
    /* empty, or 12 hex digits as a container's is: read as a process ID */
    if (!backmux_valid_alias(out)) snprintf(out, n, "host");
}

/* One end of the link's connection. */
struct side {
    const struct backmux_store *store;
    const char *home; /* whose layouts the list sends */
    const char *keep_as;   /* the other machine's lists are kept as <keep_as>.list */
    const char *opens_for; /* the link: the machine's name, for its "open" lines; NULL: none taken */
    int in, out, err;
    int listener; /* serve --link: <keep_as>.sock, where a terminal here asks for a stream; -1: none */
    bool (*go_on)(void *);
    void *ctx;
    bool *ever; /* the link: whether a list came */
};

/* The other side's lines: a whole list (between "list" and "end") is kept
 * in <store>/links/KEEP_AS.list. False when the connection ended. */
struct reader {
    char buf[LINK_BATCH], list[MAX_RECORD_BYTES];
    size_t len, list_len;
    int err, wake;
    bool in_list, heard, changed, eof;
    char peer_id[LINKED_TOKEN_LEN + 1]; /* the other machine's store ID, from its list */
};

/* A stream asked for by the other side: "open TOKEN ID GEN 0|1" (1: a
 * resume), "files TOKEN ID", or "run TOKEN". */
struct ask {
    char token[LINKED_TOKEN_LEN + 1], id[ID_STR_LEN], gen[LINKED_TOKEN_LEN + 1];
    bool resume, files;
};

/* backmux remote _reverse NAME TOKEN ID GEN [--resume] (GEN --files for
 * "files"), or for "run" _run NAME TOKEN, apart from this process. */
static void start_reverse(const char *name, const struct ask *a) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return;
    pid_t pid = fork();
    if (pid == 0) {
        (void)setsid();
        if (fork() != 0) _exit(0);
        int null = open("/dev/null", O_RDWR | O_CLOEXEC);
        if (null >= 0) dup2(null, 0), dup2(null, 1), dup2(null, 2);
        if (a->files)
            execl(self, "backmux", "remote", "_reverse", name, a->token, a->id, "--files", (char *)NULL);
        else if (a->id[0])
            execl(self, "backmux", "remote", "_reverse", name, a->token, a->id, a->gen, a->resume ? "--resume" : (char *)NULL,
                  (char *)NULL);
        else
            execl(self, "backmux", "remote", "_run", name, a->token, (char *)NULL);
        _exit(127);
    }
    if (pid > 0)
        while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) continue;
}

/* The words of an "open", "files" or "run" line, checked; id is "" for run. */
static bool open_line(const char *line, struct ask *a) {
    char t[LINKED_TOKEN_LEN + 2] = "", i[ID_STR_LEN + 2] = "", g[LINKED_TOKEN_LEN + 2] = "";
    int resume = 0;
    bool run = sscanf(line, "run %17s", t) == 1, files = !run && sscanf(line, "files %17s %13s", t, i) == 2;
    if (files && !backmux_valid_id(i)) return false;
    if (!run && !files && (sscanf(line, "open %17s %13s %17s %d", t, i, g, &resume) != 4 || !backmux_valid_id(i) ||
                           !linked_valid_token(g)))
        return false;
    if (!linked_valid_token(t)) return false;
    if (backmux_checked_snprintf(a->token, sizeof(a->token), "%s", t) != 0 ||
        backmux_checked_snprintf(a->id, sizeof(a->id), "%s", run ? "" : i) != 0 ||
        backmux_checked_snprintf(a->gen, sizeof(a->gen), "%s", run || files ? "" : g) != 0)
        return false;
    a->resume = resume == 1;
    a->files = files;
    return true;
}

static int put_ask(char *out, size_t n, const struct ask *a) {
    return a->files   ? snprintf(out, n, "files %s %s\n", a->token, a->id)
           : a->id[0] ? snprintf(out, n, "open %s %s %s %d\n", a->token, a->id, a->gen, a->resume ? 1 : 0)
                      : snprintf(out, n, "run %s\n", a->token);
}

static void set_status(const struct backmux_store *store, const char *name, const char *text) {
    char path[BACKMUX_PATH_MAX], line[400];
    int n = snprintf(line, sizeof(line), "%s\n", text);
    if (n > 0 && linked_path(store, name, ".status", path, sizeof(path)) == 0)
        remote_write_whole(path, line, (size_t)n < sizeof(line) ? (size_t)n : sizeof(line) - 1);
}

static bool read_lines(struct reader *rd, const struct side *s) {
    ssize_t r = read(s->in, rd->buf + rd->len, sizeof(rd->buf) - 1 - rd->len);
    if (r == 0 || (r < 0 && errno != EAGAIN && errno != EINTR)) return false;
    if (r < 0) return true;
    rd->len += (size_t)r;
    char *nl;
    struct ask a;
    while ((nl = memchr(rd->buf, '\n', rd->len))) {
        *nl = '\0';
        size_t used = (size_t)(nl - rd->buf) + 1;
        if (!strcmp(rd->buf, "list")) { /* kept with this process's ID: a list whose keeper is gone is not read */
            rd->in_list = true, rd->list_len = (size_t)snprintf(rd->list, sizeof(rd->list), "pid %d\n", (int)getpid());
        } else if (!strcmp(rd->buf, "end") && rd->in_list) {
            char path[BACKMUX_PATH_MAX];
            if (linked_path(s->store, s->keep_as, ".list", path, sizeof(path)) != 0 ||
                !remote_write_whole(path, rd->list, rd->list_len)) return false;
            rd->in_list = false;
            if (!rd->heard) {
                rd->heard = rd->changed = true;
                if (s->ever) {
                    set_status(s->store, s->keep_as, "linked");
                    *s->ever = true;
                }
            }
        } else if (rd->in_list && (!strncmp(rd->buf, "p ", 2) || !strncmp(rd->buf, "b ", 2) || !strncmp(rd->buf, "y ", 2) || !strncmp(rd->buf, "machine ", 8)) &&
                   rd->list_len + used < sizeof(rd->list)) {
            if (!strncmp(rd->buf, "machine ", 8) && linked_valid_token(rd->buf + 8))
                snprintf(rd->peer_id, sizeof(rd->peer_id), "%s", rd->buf + 8);
            memcpy(rd->list + rd->list_len, rd->buf, used - 1);
            rd->list[rd->list_len + used - 1] = '\n';
            rd->list_len += used;
        } else if (!rd->in_list && !strncmp(rd->buf, "you ", 4) && backmux_valid_alias(rd->buf + 4)) {
            char path[BACKMUX_PATH_MAX], line[ALIAS_MAX_LEN + 2];
            int k = snprintf(line, sizeof(line), "%s\n", rd->buf + 4); /* this machine's name there */
            if (linked_path(s->store, s->keep_as, ".as", path, sizeof(path)) == 0) remote_write_whole(path, line, (size_t)k);
        } else if (!rd->in_list && (!strncmp(rd->buf, "c ", 2) || !strncmp(rd->buf, "h ", 2))) {
            linked_chat_keep(s->store, s->keep_as, rd->peer_id, rd->buf); /* a line of its chat history */
        } else if (!rd->in_list && linked_person_line(s->store, s->home, s->keep_as, s->opens_for != NULL, rd->buf)) {
            if (!strncmp(rd->buf, "person ", 7)) rd->changed = true; /* one person: the name, chat, its draft */
        } else if (!rd->in_list && !strcmp(rd->buf, "unlinked")) {
            drop_file(s->store, s->keep_as, ".from"); /* messages to it are no longer held */
        } else if (!rd->in_list && s->opens_for && open_line(rd->buf, &a)) {
            start_reverse(s->opens_for, &a); /* a terminal there attaches a process here, or runs a command */
        }
        memmove(rd->buf, rd->buf + used, rd->len - used);
        rd->len -= used;
    }
    if (rd->len == sizeof(rd->buf) - 1) rd->len = 0; /* a line too long: dropped */
    return true;
}


static void read_error(struct reader *rd, const struct side *s) {
    char why[300], text[400];
    ssize_t r = read(rd->err, why, sizeof(why) - 1);
    if (r > 0) {
        why[r] = '\0';
        why[strcspn(why, "\r\n")] = '\0';
        if (why[0] && s->ever) {
            remote_failure_status(why, text, sizeof(text));
            set_status(s->store, s->keep_as, text);
        }
    } else if (r == 0 || (errno != EAGAIN && errno != EINTR)) rd->err = -1;
}

/* Both sides publish their lists first. When two lists exceed their pipe
 * buffers, each writer must keep reading while waiting for space. Keep a
 * frame together so a local request cannot split a list or a chat line. */
static bool send_frame(struct reader *rd, const struct side *s, const char *text, size_t left) {
    while (left && !stopping) {
        ssize_t n = write(s->out, text, left);
        if (n > 0) {
            text += n;
            left -= (size_t)n;
            continue;
        }
        if (n < 0 && errno == EINTR) continue;
        if (n == 0 || (errno != EAGAIN && errno != EWOULDBLOCK)) return false;
        struct pollfd p[] = {
            {.fd = s->out, .events = POLLOUT}, {.fd = rd->eof ? -1 : s->in, .events = POLLIN},
            {.fd = rd->err, .events = POLLIN}, {.fd = rd->wake, .events = POLLIN},
        };
        int ready = poll(p, 4, LINK_RETRY_MS);
        if (ready < 0 && errno == EINTR) continue;
        if (ready <= 0 || (p[0].revents & (POLLHUP | POLLERR | POLLNVAL))) return false;
        if (p[3].revents) drain_wake(rd->wake);
        if (p[1].revents && !read_lines(rd, s)) rd->eof = true;
        if (p[2].revents) read_error(rd, s);
    }
    return !left;
}

/* A terminal or command here asks for a stream: its line goes up the link. */
static bool pass_request(struct reader *rd, const struct side *s) {
    int c = accept(s->listener, NULL, NULL);
    if (c < 0) return true;
    char line[96] = "";
    struct ask a;
    struct pollfd p = {.fd = c, .events = POLLIN};
    ssize_t n = poll(&p, 1, 500) > 0 ? read(c, line, sizeof(line) - 1) : 0;
    close(c);
    if (n <= 0) return true;
    line[n] = '\0';
    if (!strcmp(line, LINKED_RENAMED)) return false; /* backmux remote rename: the link connects again under the new name */
    if (!open_line(line, &a)) return true;
    char out[96];
    int k = put_ask(out, sizeof(out), &a);
    return k > 0 && (size_t)k < sizeof(out) && send_frame(rd, s, out, (size_t)k);
}

/* backmux remote _flush NAME, which sends the messages held for NAME
 * (linked_msgs.c): a child of this process, so a line it waits on here is
 * still read. */
static pid_t start_flush(const char *name) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return -1;
    pid_t pid = fork();
    if (pid == 0) {
        int null = open("/dev/null", O_RDWR | O_CLOEXEC);
        if (null >= 0) dup2(null, 0), dup2(null, 1), dup2(null, 2);
        execl(self, "backmux", "remote", "_flush", name, (char *)NULL);
        _exit(127);
    }
    return pid;
}

/* Sends this machine's list whenever it changes and keeps the other's,
 * until the connection ends or stopping. Once a list has come, the
 * messages held for the other machine are sent. */
static void exchange(const struct side *s, int wake) {
    struct reader *rd = calloc(1, sizeof(*rd));
    char *mine = malloc(LINKED_LIST_MAX), *sent = malloc(LINKED_LIST_MAX);
    int flags = fcntl(s->out, F_GETFL);
    if (!rd || !mine || !sent || flags < 0 || fcntl(s->out, F_SETFL, flags | O_NONBLOCK) < 0) {
        free(rd), free(mine), free(sent);
        return;
    }
    rd->err = s->err;
    rd->wake = wake;
    rd->changed = true;
    size_t sent_len = 0;
    struct backmux_event_watch w;
    backmux_event_watch_init(&w);
    int input = -1, errors = -1, requests = -1, stop = -1;
    int64_t renew = 0, retry = 0;
    bool watching = false;
    pid_t flusher = -1;
    struct linked_chat_feed feed = {0};
    struct linked_person person = {0};
    struct linked_terminals terms = {0};
    char you[ALIAS_MAX_LEN + 8]; /* the other machine's name here */
    int yn = snprintf(you, sizeof(you), "you %s\n", s->keep_as);
    if (!send_frame(rd, s, you, (size_t)yn)) rd->eof = true;
    while (!rd->eof && !stopping) {
        int64_t now = backmux_monotonic_ms();
        if (rd->changed) {
            rd->changed = false;
            if (!watching || w.paths_changed) {
                backmux_event_watch_close(&w);
                input = backmux_event_watch_add_fd(&w, s->in);
                errors = backmux_event_watch_add_fd(&w, rd->err);
                requests = backmux_event_watch_add_fd(&w, s->listener);
                stop = backmux_event_watch_add_fd(&w, wake);
                watching = linked_watch_paths(&w, s->store, s->home, s->keep_as, &person, &terms);
            }
            if (s->go_on && !s->go_on(s->ctx)) break;
            if (flusher > 0) {
                bool armed = w.watching_pid || backmux_event_watch_add_pid(&w, flusher);
                int status = 0;
                pid_t done;
                do done = waitpid(flusher, &status, WNOHANG); while (done < 0 && errno == EINTR);
                if (done != 0) {
                    flusher = -1;
                    if (done < 0 || !WIFEXITED(status) || WEXITSTATUS(status) != 0) retry = now + LINK_RETRY_MS;
                } else if (!armed) watching = false;
            }
            if (rd->heard && flusher < 0 && now >= retry) {
                retry = 0;
                if (linked_queue_waiting(s->store, s->keep_as)) {
                    flusher = start_flush(s->keep_as);
                    if (flusher < 0) retry = now + LINK_RETRY_MS;
                    else if (!backmux_event_watch_add_pid(&w, flusher)) watching = false;
                }
            }
            size_t n = linked_list_build(s->store, s->home, mine, &terms);
            if (!n) break;
            if ((n != sent_len || memcmp(mine, sent, n)) && !send_frame(rd, s, mine, n)) break;
            memcpy(sent, mine, n), sent_len = n;
            size_t cn = linked_chat_collect(s->store, &feed, mine, LINK_BATCH);
            if (cn && !send_frame(rd, s, mine, cn)) break;
            size_t pn = linked_person_collect(s->store, s->home, s->keep_as, &person, mine, LINK_BATCH);
            if (pn && !send_frame(rd, s, mine, pn)) break;
            renew = now + INBOX_RENEW_MS;
            /* The new name may already have messages. Watch its files before
             * reading them and drain chat batches without starving input. */
            if (feed.pending) rd->changed = true;
#ifdef __APPLE__
            if (pn >= 7 && !memcmp(mine, "person ", 7)) rd->changed = w.paths_changed = true;
#endif
        }
        now = backmux_monotonic_ms();
        if (now >= renew) {
            if (person.me[0]) backmux_inbox_touch(s->store, person.me);
            renew = now + INBOX_RENEW_MS;
        }
        int64_t until = retry && retry < renew ? retry : renew;
        /* No change event on filesystems without watches, or on kernels
         * without an exit event for the sender. Remote failure has no
         * recovery signal, so a failed delivery has a reconnect deadline. */
        if (!watching && until - now > LINK_NO_WATCH_MS) until = now + LINK_NO_WATCH_MS;
        if (stopping || rd->eof) break;
        if (errors >= 0 && rd->err < 0) {
            backmux_event_watch_remove_fd(&w, errors);
            errors = -1;
        }
        unsigned events = backmux_event_watch_wait(&w, rd->changed || now >= until ? 0 : (int)(until - now));
        if (events & BACKMUX_EVENT_ERROR) break;
        if (events & (BACKMUX_EVENT_PATH | BACKMUX_EVENT_PID)) rd->changed = true;
        if ((events & BACKMUX_EVENT_TIMEOUT) && (!watching || (retry && until >= retry))) rd->changed = true;
        if (stop >= 0 && w.extra_revents[stop]) drain_wake(wake);
        if (input >= 0 && w.extra_revents[input] && !read_lines(rd, s)) break;
        if (errors >= 0 && w.extra_revents[errors]) read_error(rd, s);
        if (requests >= 0 && w.extra_revents[requests] && !pass_request(rd, s)) break;
    }
    if (!(flags & O_NONBLOCK)) (void)fcntl(s->out, F_SETFL, flags);
    backmux_event_watch_close(&w);
    if (flusher > 0) {
        (void)kill(flusher, SIGTERM);
        while (waitpid(flusher, NULL, 0) < 0 && errno == EINTR) continue;
    }
    free(rd), free(mine), free(sent);
}

/* ---- the link here: backmux remote _link NAME ----------------------------- */

struct link_ctx {
    const char *home, *name;
};

static bool still_linked(void *ctx) {
    struct link_ctx *c = ctx;
    struct backmux_remote m;
    return backmux_remote_find(c->home, c->name, &m) == 0 && m.linked;
}

int linked_run(const struct backmux_store *store, const char *home, const char *name) {
    char path[BACKMUX_PATH_MAX], host[ALIAS_MAX_LEN + 1], script[512];
    if (linked_path(store, name, ".lock", path, sizeof(path)) != 0) return 1;
    int lock = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (lock < 0 || flock(lock, LOCK_EX | LOCK_NB) != 0) return 0; /* one link to a machine at a time */
    char pid[32];
    int pn = snprintf(pid, sizeof(pid), "%d\n", (int)getpid());
    if (ftruncate(lock, 0) == 0) (void)!pwrite(lock, pid, (size_t)pn, 0);
    int wake[2];
    if (start_wake(wake) != 0) {
        close(lock);
        return 1;
    }
    struct sigaction sa = {.sa_handler = on_stop};
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGTERM, &sa, NULL);
    (void)sigaction(SIGINT, &sa, NULL);
    (void)signal(SIGPIPE, SIG_IGN);
    (void)signal(SIGHUP, SIG_IGN);
    linked_host(host, sizeof(host));
    snprintf(script, sizeof(script), FIND_BACKMUX "exec \"$b\" remote serve --link %s", host);
    struct link_ctx ctx = {home, name};
    set_status(store, name, "connecting");
    while (!stopping && still_linked(&ctx)) {
        struct backmux_remote m;
        char **words = NULL;
        int nw = 0;
        struct transport t;
        bool ever = false;
        if (backmux_remote_find(home, name, &m) == 0 && backmux_split_words(m.command, &words, &nw) == 0 && nw &&
            transport_start(&t, words, script, true) == 0) {
            struct side s = {store, home, name, name, t.out, t.in, t.err, -1, still_linked, &ctx, &ever};
            exchange(&s, wake[0]);
            char said[300], text[400];
            if (!ever && remote_last_error(t.err, said, sizeof(said))) /* ssh's reason, when it ended first */
                remote_failure_status(said, text, sizeof(text)), set_status(store, name, text);
            if (!still_linked(&ctx)) (void)!write(t.in, "unlinked\n", 9); /* the other side stops holding */
            transport_stop(&t);
        }
        if (words) backmux_free_argv_alloc(words, nw);
        drop_file(store, name, ".list");
        if (stopping || !still_linked(&ctx)) break;
        if (ever) set_status(store, name, "unreachable: the connection ended");
        /* No event says a machine is reachable again: wait LINK_RETRY_MS, or less on a stop or a settings change. */
        struct backmux_event_watch w;
        backmux_event_watch_init(&w);
        (void)backmux_event_watch_add_fd(&w, wake[0]);
        char *slash = backmux_settings_path(home, path, sizeof(path)) == 0 ? strrchr(path, '/') : NULL;
        if (slash) *slash = '\0', (void)backmux_event_watch_add_dir(&w, path);
        for (int64_t until = backmux_monotonic_ms() + LINK_RETRY_MS, left; !stopping && still_linked(&ctx);) {
            if ((left = until - backmux_monotonic_ms()) <= 0) break;
            (void)backmux_event_watch_wait(&w, (int)left);
            drain_wake(wake[0]);
        }
        backmux_event_watch_close(&w);
    }
    drop_file(store, name, ".list");
    drop_file(store, name, ".status");
    close_wake(wake);
    close(lock);
    return 0;
}

/* ---- served to a linked machine ------------------------------------------- */

/* A signal (the connection's end: SIGHUP from sshd, SIGTERM) stops the
 * loop, so what it leaves is removed. */
static void stop_on_signals(void) {
    struct sigaction sa = {.sa_handler = on_stop};
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGTERM, &sa, NULL);
    (void)sigaction(SIGINT, &sa, NULL);
    (void)sigaction(SIGHUP, &sa, NULL);
    (void)signal(SIGPIPE, SIG_IGN);
}

int linked_serve(const struct backmux_store *store, const char *from) {
    if (!backmux_valid_alias(from)) return BACKMUX_EXIT_USAGE;
    int wake[2];
    if (start_wake(wake) != 0) return 1;
    stop_on_signals();
    char keep[ALIAS_MAX_LEN + 1], sock[ALIAS_MAX_LEN + 8], home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    int reservation = linked_reserve_name(store, home, from, keep);
    if (reservation < 0) {
        fprintf(stderr, "backmux: cannot reserve a link name for %s: %s\n", from, strerror(errno));
        close_wake(wake);
        return 1;
    }
    snprintf(sock, sizeof(sock), "%s.sock", keep);
    int listener = linked_socket(store, sock, true); /* -1 where sockets are denied: no stream comes back */
    char from_path[BACKMUX_PATH_MAX];
    if (linked_path(store, keep, ".from", from_path, sizeof(from_path)) == 0) remote_write_whole(from_path, from, strlen(from));
    drop_file(store, keep, ".renamed"); /* the name is a linked machine's again */
    struct side s = {store, home, keep, NULL, STDIN_FILENO, STDOUT_FILENO, -1, listener, NULL, NULL, NULL};
    exchange(&s, wake[0]);
    if (listener >= 0) close(listener), drop_file(store, keep, ".sock");
    drop_file(store, keep, ".list");
    close(reservation);
    close_wake(wake);
    return 0;
}
