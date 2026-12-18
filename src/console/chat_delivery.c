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
 * how to peek sees it live, as an image, and can drive it. */
static char *with_assist(const struct chat *c, const char *text, size_t len, size_t *out_len) {
    char name[CHAT_LABEL_LEN], as[ALIAS_MAX_LEN + 2] = "@", session[sizeof(name) + sizeof(as)], me[sizeof(session)];
    const char *at = c->current ? strchr(c->current->key, '@') : NULL; /* an agent there names this machine */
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
        "Immediately run `backmux help assist` to familiarize yourself with the\n"
        "terminal inspection and control interface.\n"
        "\n"
        "Capture and examine a screenshot of the application using:\n"
        "\n"
        "    backmux peek %s --image /tmp/backmux-%s.png --cursor-ring\n"
        "\n"
        "Use the Backmux interface to inspect and interact with the application\n"
        "as needed to assist the user.\n"
        "\n"
        "Reply to the user using:\n"
        "\n"
        "    backmux msg %s \"Your response\"";
    size_t cap = len + sizeof(form) + 3 * sizeof(session) + sizeof(me) + 8;
    char *out = malloc(cap);
    if (!out) return NULL;
    size_t n = 0;
    if (len) {
        memcpy(out, text, len);
        n = len;
        out[n++] = '\n';
        out[n++] = '\n';
    }
    n += (size_t)snprintf(out + n, cap - n, form, session, session, session, me);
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
    struct chat_msg *m = chat_add_msg(t, MSG_SENDING, len ? c->input : "Assist", len ? len : 6);
    if (!m) {
        chat_set_notice(c, "out of memory");
        return;
    }
    if (c->on_sent) c->on_sent(c->host.app, t->label, m->text, m->len);
    m->serial = ++c->serial;
    m->with_assist = c->assist;
    t->active_ms = c->now;
    t->scroll = 0;
    c->dirty = true;

    /* The body before the draft is cleared; a failure from here on is shown
     * on the message itself, never as delivered. */
    size_t body_len = len;
    char *body = m->with_assist ? with_assist(c, c->input, len, &body_len) : NULL;
    bool assist_failed = m->with_assist && !body;
    c->in_len = c->in_cur = 0;
    if (c->input) c->input[0] = '\0';
    c->assist = false;
    if (assist_failed) {
        fail_msg(c, m, "out of memory");
        return;
    }

    /* On a linked machine: name@machine, sent by backmux msg (chat_send.c). */
    bool linked = t->kind == TH_OPERATOR && strchr(t->key, '@');
    if (t->kind == TH_OPERATOR && !linked) {
        /* No broker to ask: the reply goes straight into its inbox. */
        char self[ALIAS_MAX_LEN + 1];
        chat_self_label(c, self, sizeof(self));
        int rc = c->host.store ? backmux_inbox_deliver(c->host.store, t->key, self, body ? body : m->text,
                                                     body ? body_len : m->len)
                               : -1;
        free(body);
        if (rc != 0) fail_msg(c, m, "cannot deliver to inbox '%s'", t->label);
        else {
            m->state = MSG_SENT;
            c->dirty = true;
        }
        return;
    }
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], sock[BACKMUX_PATH_MAX] = "";
    if (!linked && (!c->host.store || backmux_load_record_by_id(c->host.store->record_dir, t->key, &r, path, sizeof(path)) != 0)) {
        fail_msg(c, m, "cannot read the process record for %s", t->label);
        free(body);
        return;
    }
    bool reachable = linked, acp = false;
    if (!linked) {
        if (r.has_name && r.name[0]) snprintf(t->label, sizeof(t->label), "%s", r.name);
        if ((acp = backmux_record_is_acp_broker(&r))) reachable = chat_record_live(&r);
        else if ((reachable = r.has_console && !r.has_exit_code && backmux_path_exists(r.console_sock)))
            snprintf(sock, sizeof(sock), "%s", r.console_sock);
        backmux_free_run_record(&r);
    }
    if (!reachable) {
        fail_msg(c, m, acp ? "%s is no longer running" : "%s has no active console", t->label);
        free(body);
        return;
    }
    struct outbound *o = NULL;
    for (int i = 0; i < CHAT_MAX_OUTBOUND && !o; i++)
        if (!c->out[i].pid) o = &c->out[i];
    int fds[2] = {-1, -1};
    if (!o) {
        fail_msg(c, m, "outgoing message limit reached; retry after a send completes");
        free(body);
        return;
    }
    if (pipe(fds) != 0) {
        fail_msg(c, m, "cannot start message delivery: %s", strerror(errno));
        free(body);
        return;
    }
    pid_t pid = fork();
    if (pid == 0) {
        close(fds[0]);
        if (acp)
            chat_send_acp(c->host.store->base, t->key, c->host.person, c->host.run_id,
                          body ? body : m->text, body_len, fds[1]);
        if (linked)
            chat_send_linked(t->key, c->host.person ? c->host.person : c->host.run_id, c->host.person != NULL,
                             body ? body : m->text, body_len, fds[1]);
        chat_send_helper(sock, c->host.person ? c->host.person : c->host.run_id, c->host.person != NULL,
                    body ? body : m->text, body_len, fds[1]);
    }
    close(fds[1]);
    free(body);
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
    o->serial = m->serial;
    o->started_ms = c->now;
}

/* The helper's one line: "ok delivered ..." or "error <why>". Anything else,
 * or nothing, is a failure too. */
static void finish_send(struct chat *c, struct outbound *o, const char *forced) {
    struct chat_msg *m = find_msg(o->thread, o->serial);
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
    return n;
}

void chat_poll_done(struct chat *c, const struct pollfd *pfds, int n, int64_t now) {
    c->now = now;
    for (int k = 0; k < n; k++) {
        if (!(pfds[k].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL))) continue;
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
