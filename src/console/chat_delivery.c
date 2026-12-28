#include "chat_impl.h"
#include "link_lists.h"

static struct chat_msg *find_msg(struct chat_thread *t, uint32_t serial) {
    for (int i = t->count - 1; i >= 0; i--)
        if (t->msgs[i].serial == serial && t->msgs[i].state != MSG_IN) return &t->msgs[i];
    return NULL;
}

/* ---- sending ------------------------------------------------------------------------ */

void chat_self_label(const struct chat *c, char *out, size_t n) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (c->host.person) {
        snprintf(out, n, "%s", c->host.person);
        return;
    }
    snprintf(out, n, "%.12s", c->host.run_id);
    if (c->host.store && backmux_load_record_by_id(c->host.store->record_dir, c->host.run_id, &r, path, sizeof(path)) == 0) {
        if (r.has_name && r.name[0]) snprintf(out, n, "%s", r.name);
        backmux_free_run_record(&r);
    }
}

/* The Assist request: what an agent needs to help with the app on screen -
 * how to look at it with backmux and how to answer. Why not the screen's
 * text (what the box sent before): a screen pasted into a prompt is stale
 * the moment it lands and loses its colors and cursor, while an agent told
 * which screen to capture can inspect the current state. */
static char *with_assist(const struct chat *c, const char *key, const char *text, size_t len, size_t *out_len) {
    char name[CHAT_LABEL_LEN], as[ALIAS_MAX_LEN + 2] = "@", session[sizeof(name) + sizeof(as)], me[sizeof(session)];
    const char *at = strchr(key, '@'); /* an agent there names this machine */
    if (!at || !link_lists_known_as(c->host.store, at + 1, as + 1, sizeof(as) - 1)) as[0] = '\0';
    if (c->screen_name[0]) snprintf(name, sizeof(name), "%s", c->screen_name);
    else chat_self_label(c, name, sizeof(name));
    snprintf(session, sizeof(session), "%s%s", name, as);
    chat_self_label(c, name, sizeof(name));
    snprintf(me, sizeof(me), "%s%s", name, as);
    static const char form[] =
        "The user is seeking assistance with the application running in Backmux\n"
        "session \"%s\".\n"
        "\n"
        "Inspect the application with the screenshot tool or run\n"
        "\n"
        "    backmux screenshot %s\n"
        "\n"
        "Use the Backmux interface to inspect and interact with the application\n"
        "as needed to assist the user.\n"
        "\n"
        "Reply to the user using:\n"
        "\n"
        "    backmux msg %s \"Your response\"";
    size_t cap = len + sizeof(form) + 2 * sizeof(session) + sizeof(me) + 8;
    char *out = malloc(cap);
    if (!out) return NULL;
    size_t n = 0;
    if (len) {
        memcpy(out, text, len);
        n = len;
        out[n++] = '\n';
        out[n++] = '\n';
    }
    n += (size_t)snprintf(out + n, cap - n, form, session, session, me);
    *out_len = n < cap ? n : cap - 1;
    return out;
}

static void fail_msg(struct chat *c, struct chat_msg *m, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(m->note, sizeof(m->note), fmt, ap);
    va_end(ap);
    m->state = MSG_FAILED;
    c->dirty = true;
}

static void submit(struct chat *c, struct chat_thread *t, struct chat_msg *m, size_t index,
                   const struct bm_destination *dest, const char *body, size_t body_len) {
    /* On a linked machine: name@machine, sent by backmux msg (chat_send.c). */
    bool linked = dest->inbox && strchr(dest->key, '@');
    if (dest->inbox && !linked) {
        /* No broker to ask: the reply goes straight into its inbox. */
        char self[ALIAS_MAX_LEN + 1];
        chat_self_label(c, self, sizeof(self));
        int rc = c->host.store ? backmux_inbox_deliver(c->host.store, dest->key, self, body,
                                                     body_len)
                               : -1;
        if (rc != 0) fail_msg(c, m, "cannot deliver to inbox '%s'", dest->label);
        else {
            m->state = MSG_SENT;
            c->dirty = true;
        }
        return;
    }
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], sock[BACKMUX_PATH_MAX] = "";
    if (!linked && (!c->host.store || backmux_load_record_by_id(c->host.store->record_dir, dest->key, &r, path, sizeof(path)) != 0)) {
        fail_msg(c, m, "cannot read the process record for %s", dest->label);
        return;
    }
    bool reachable = linked;
    if (!linked) {
        if (!t->group && r.has_name && r.name[0]) {
            snprintf(t->label, sizeof(t->label), "%s", r.name);
        }
        if ((reachable = r.has_console && !r.has_exit_code && backmux_path_exists(r.console_sock))) {
            snprintf(sock, sizeof(sock), "%s", r.console_sock);
        }
        backmux_free_run_record(&r);
    }
    if (!reachable) {
        fail_msg(c, m, "%s has no active console", dest->label);
        return;
    }
    struct outbound *o = NULL;
    for (int i = 0; i < CHAT_MAX_OUTBOUND && !o; i++) {
        if (!c->out[i].pid) {
            o = &c->out[i];
        }
    }
    int fds[2] = {-1, -1};
    if (!o) {
        fail_msg(c, m, "outgoing message limit reached; retry after a send completes");
        return;
    }
    if (pipe(fds) != 0) {
        fail_msg(c, m, "cannot start message delivery: %s", strerror(errno));
        return;
    }
    pid_t pid = fork();
    if (pid == 0) {
        close(fds[0]);
        if (linked) {
            chat_send_linked(c->host.store, dest->key, c->host.person ? c->host.person : c->host.run_id, c->host.person != NULL,
                             body, body_len, fds[1]);
        }
        chat_send_helper(sock, c->host.person ? c->host.person : c->host.run_id, c->host.person != NULL,
                    body, body_len, fds[1]);
    }
    close(fds[1]);
    if (pid < 0) {
        close(fds[0]);
        fail_msg(c, m, "cannot start message delivery: %s", strerror(errno));
        return;
    }
    (void)fcntl(fds[0], F_SETFL, fcntl(fds[0], F_GETFL) | O_NONBLOCK);
    (void)fcntl(fds[0], F_SETFD, FD_CLOEXEC);
    memset(o, 0, sizeof(*o));
    o->pid = pid;
    o->fd = fds[0];
    o->thread = t;
    o->member = index;
    o->serial = m->serial;
    o->started_ms = c->now;
}

void chat_send_message(struct chat *c) {
    struct chat_thread *t = c->current;
    size_t len = c->in_len;
    while (len > 0 && (c->input[len - 1] == ' ' || c->input[len - 1] == '\n')) len--;
    if (len == 0 && !c->assist) return; /* the Assist request alone is a message */
    if (!t) {
        chat_start_picking(c);
        return;
    }
    if (t->kind == TH_OUTSIDE) {
        chat_set_notice(c, "cannot reply: sender has no reply address");
        return;
    }
    size_t count = t->group ? bm_chat_count(t->group) : 0;
    int available = CHAT_MAX_OUTBOUND;
    for (int i = 0; i < CHAT_MAX_OUTBOUND; i++) if (c->out[i].pid) available--;
    if (count > (size_t)available) {
        chat_set_notice(c, "Wait for pending deliveries before sending.");
        return;
    }
    const char *draft = len ? c->input : "Assist";
    char *addressed = count ? bm_chat_text(t->group, false, draft, len ? len : 6) : NULL;
    struct chat_msg *results = count ? calloc(count, sizeof(*results)) : NULL;
    if (count && (!addressed || !results)) {
        free(addressed);
        free(results);
        chat_set_notice(c, "Cannot prepare the message.");
        return;
    }
    const char *text = addressed ? addressed : draft;
    struct chat_msg *m = chat_add_msg(t, MSG_SENDING, text, addressed ? strlen(text) : len ? len : 6);
    free(addressed);
    if (!m) {
        free(results);
        chat_set_notice(c, "Cannot store the message.");
        return;
    }
    m->results = results;
    m->nresults = count;
    m->serial = ++c->serial;
    m->with_assist = c->assist;
    t->active_ms = c->now;
    t->scroll = 0;
    c->dirty = true;
    for (size_t i = 0; i < (count ? count : 1); i++) {
        struct bm_destination dest = {t->key, t->label, t->kind == TH_OPERATOR, false};
        struct chat_msg *result = m;
        if (count) {
            bm_chat_member(t->group, i, &dest);
            result = &results[i];
            result->state = MSG_SENDING;
            result->serial = m->serial;
            snprintf(result->recipient, sizeof(result->recipient), "%s", dest.label);
        }
        char *copy = dest.copy ? bm_chat_text(t->group, true, draft, len ? len : 6) : NULL;
        if (dest.copy && !copy) {
            fail_msg(c, result, "Cannot prepare the copy.");
            continue;
        }
        const char *body = copy ? copy : m->text;
        size_t size = copy ? strlen(copy) : m->len;
        if (c->on_sent) c->on_sent(c->host.app, dest.inbox && strchr(dest.key, '@') ? dest.key : dest.label, body, size);
        char *assist = NULL;
        if (m->with_assist && !dest.copy) {
            assist = with_assist(c, dest.key, body, count || len ? size : 0, &size);
            if (!assist) {
                fail_msg(c, result, "Cannot prepare the Assist request.");
                continue;
            }
            body = assist;
        }
        submit(c, t, result, i, &dest, body, size);
        free(copy);
        free(assist);
    }
    c->in_len = c->in_cur = 0;
    if (c->input) c->input[0] = 0;
    c->assist = false;
}

/* The helper's one line: "ok delivered ..." or "error <why>". Anything else,
 * or nothing, is a failure too. */
static void finish_send(struct chat *c, struct outbound *o, const char *forced) {
    struct chat_msg *m = find_msg(o->thread, o->serial);
    if (m && m->results) m = &m->results[o->member];
    if (o->fd >= 0) close(o->fd);
    o->fd = -1;
    o->result[o->len] = '\0';
    if (m && m->state == MSG_SENDING) {
        char *nl = strchr(o->result, '\n');
        if (nl) *nl = '\0';
        if (forced) fail_msg(c, m, "%s", forced);
        else if (!strcmp(o->result, "ok queued")) m->state = MSG_QUEUED;
        else if (!strncmp(o->result, "ok", 2)) m->state = MSG_SENT;
        else if (!strncmp(o->result, "error ", 6)) fail_msg(c, m, "%s", o->result + 6);
        else fail_msg(c, m, "%s", o->result[0] ? o->result : "message delivery interrupted");
        c->dirty = true;
    }
}

void chat_reap_sends(struct chat *c) {
    for (int i = 0; i < CHAT_MAX_OUTBOUND; i++) {
        struct outbound *o = &c->out[i];
        if (!o->pid) continue;
        if (o->fd >= 0 && c->now - o->started_ms > CHAT_SEND_LIMIT_MS) {
            kill(o->pid, SIGKILL);
            finish_send(c, o, "message delivery timed out");
        }
        if (o->fd >= 0) continue;
        int st;
        pid_t got = waitpid(o->pid, &st, WNOHANG);
        if (got == o->pid || (got < 0 && errno == ECHILD)) o->pid = 0;
    }
}

int chat_poll_fds(const struct chat *c, struct pollfd *pfds, int max) {
    int n = 0;
    for (int i = 0; i < CHAT_MAX_OUTBOUND && n < max; i++)
        if (c->out[i].pid && c->out[i].fd >= 0) pfds[n++] = (struct pollfd){.fd = c->out[i].fd, .events = POLLIN};
    if (c->record_watch.watching_path && c->record_watch.watch_fd >= 0 && n < max)
        pfds[n++] = (struct pollfd){.fd = c->record_watch.watch_fd, .events = POLLIN};
    return n;
}

void chat_poll_done(struct chat *c, const struct pollfd *pfds, int n, int64_t now) {
    c->now = now;
    for (int k = 0; k < n; k++) {
        if (!(pfds[k].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL))) continue;
        if (c->record_watch.watching_path && pfds[k].fd == c->record_watch.watch_fd) {
            (void)backmux_event_watch_drain(&c->record_watch);
            c->prune_ms = now;
            chat_prune_threads(c);
            if (c->visible && c->picking) {
                chat_refresh_picks(c);
                int cnt = chat_pick_count(c);
                if (c->pick_sel >= cnt) c->pick_sel = cnt > 0 ? cnt - 1 : 0;
                c->dirty = true;
            }
            continue;
        }
        for (int i = 0; i < CHAT_MAX_OUTBOUND; i++) {
            struct outbound *o = &c->out[i];
            if (!o->pid || o->fd != pfds[k].fd) continue;
            ssize_t got = read(o->fd, o->result + o->len, sizeof(o->result) - 1 - o->len);
            if (got > 0) o->len += (size_t)got;
            if (got == 0 || (got < 0 && errno != EAGAIN && errno != EINTR) || o->len == sizeof(o->result) - 1)
                finish_send(c, o, NULL);
        }
    }
    chat_reap_sends(c);
}
