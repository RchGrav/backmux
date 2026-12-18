#include "chat_impl.h"
#include "link_lists.h"

/* ---- who to talk to --------------------------------------------------------------- */

struct pick_scan {
    struct chat *c;
};

static int pick_record(const char *id, const char *path, struct backmux_run_record *r, void *vctx) {
    (void)path;
    struct chat *c = ((struct pick_scan *)vctx)->c;
    if (!r || c->npicks >= CHAT_MAX_PICK || (c->host.run_id && !strcmp(id, c->host.run_id))) return 0;
    char agent[AGENT_NAME_MAX];
    if (!chat_record_live(r) || !backmux_agent_of_record(r, agent, sizeof(agent))) return 0;
    struct pick_entry *e = &c->picks[c->npicks++];
    memset(e, 0, sizeof(*e));
    snprintf(e->agent, sizeof(e->agent), "%s", agent);
    e->kind = TH_CALL;
    snprintf(e->key, sizeof(e->key), "%s", id);
    if (r->has_name && r->name[0]) snprintf(e->label, sizeof(e->label), "%s", r->name);
    else snprintf(e->label, sizeof(e->label), "%.12s", id);
    e->running = true;
    return 0;
}

/* An agent on a linked machine (link_lists.c): a conversation with
 * name@machine, the address backmux msg sends to there. */
static bool pick_linked(const struct link_row *row, void *vctx) {
    struct chat *c = ((struct pick_scan *)vctx)->c;
    if (c->npicks >= CHAT_MAX_PICK) return true;
    if ((row->kind != LINK_TERMINAL && row->kind != LINK_ACP) || !row->agent[0]) return false;
    struct pick_entry *e = &c->picks[c->npicks++];
    memset(e, 0, sizeof(*e));
    e->kind = TH_OPERATOR;
    char key[BACKMUX_AT_MACHINE_MAX];
    snprintf(key, sizeof(key), "%s@%s", row->name[0] ? row->name : row->id, row->machine);
    snprintf(e->key, sizeof(e->key), "%s", key);
    snprintf(e->label, sizeof(e->label), "%.*s", (int)sizeof(e->label) - 1, key);
    snprintf(e->agent, sizeof(e->agent), "%s", row->agent);
    e->running = true;
    return false;
}

/* Calls that can be messaged first, then the conversations that can only be
 * read; by name within each. */
static int pick_order(const void *a, const void *b) {
    const struct pick_entry *x = a, *y = b;
    if (x->running != y->running) return x->running ? -1 : 1;
    if (x->kind != y->kind) return (int)x->kind - (int)y->kind;
    return strcmp(x->label, y->label);
}

/* Which harness a conversation is with, looked up from its process's record
 * (or, outside any process, its inbox's owner). Why looked up and kept: the
 * title and the list say which agent it is - two codex agents read alike by
 * name alone. */
static bool thread_is_agent(struct chat *c, struct chat_thread *t) {
    if (t->agent[0]) return true;
    if (!c->host.store) return false;
    if (t->kind == TH_CALL) {
        struct backmux_run_record r;
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(c->host.store->record_dir, t->key, &r, path, sizeof(path)) != 0) return false;
        bool agent = backmux_agent_of_record(&r, t->agent, sizeof(t->agent));
        backmux_free_run_record(&r);
        return agent;
    }
    if (t->kind == TH_OPERATOR) {
        char program[64];
        if (backmux_inbox_owner(c->host.store, t->key, program, sizeof(program)) == 0 &&
            backmux_agent_name(program, t->agent, sizeof(t->agent)))
            return true;
        /* a sender outside any process is an agent's harness (runtime/inbox.c
         * names its inbox after the first program above backmux) */
        return true;
    }
    return false;
}

void chat_refresh_picks(struct chat *c) {
    c->npicks = 0;
    c->picks_ms = c->now;
    struct pick_scan scan = {c};
    if (c->host.store) (void)backmux_for_each_record(c->host.store->record_dir, pick_record, &scan);
    if (c->host.store) link_lists_each(c->host.store, backmux_console_home(), pick_linked, &scan);
    /* Besides running agents: agents outside any process (an inbox still in
     * use), and a message with no reply address until it is read. Nothing
     * that has ended or been purged (prune_threads drops those). */
    for (int i = 0; i < c->nthreads; i++) {
        struct chat_thread *t = c->threads[i];
        struct pick_entry *e = NULL;
        for (int k = 0; k < c->npicks && !e; k++)
            if (c->picks[k].kind == t->kind && !strcmp(c->picks[k].key, t->key)) e = &c->picks[k];
        if (!e && t->kind == TH_CALL) continue;
        if (!e && c->npicks < CHAT_MAX_PICK) {
            e = &c->picks[c->npicks++];
            memset(e, 0, sizeof(*e));
            e->kind = t->kind;
            memcpy(e->key, t->key, sizeof(e->key));
            memcpy(e->label, t->label, sizeof(e->label));
            memcpy(e->agent, t->agent, sizeof(e->agent));
        }
        if (e) e->unread = t->unread;
    }
    qsort(c->picks, (size_t)c->npicks, sizeof(c->picks[0]), pick_order);
}


/* Whether a conversation's other end is still there: its process running
 * with its console listening, or (outside any process) its inbox in use. */
static bool thread_alive(const struct chat *c, const struct chat_thread *t) {
    if (!c->host.store) return true;
    bool listed = false; /* a machine whose link is down: messages to it are held */
    if (t->kind == TH_OPERATOR && strchr(t->key, '@'))
        return t->unread > 0 || link_lists_running(c->host.store, backmux_console_home(), t->key, &listed) || !listed;
    if (t->kind == TH_OPERATOR) return backmux_inbox_live(c->host.store, t->key);
    if (t->kind == TH_OUTSIDE) return t->unread > 0; /* no reply address: gone once read */
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(c->host.store->record_dir, t->key, &r, path, sizeof(path)) != 0) return false;
    bool alive = chat_record_live(&r);
    backmux_free_run_record(&r);
    return alive;
}

/* Conversations whose process has ended or been purged leave the window, and
 * their unread counts with them. Why: chat shows who can be talked to now;
 * a name that cannot answer is one more to skip past (the conversation log
 * on disk keeps the history). A send still in flight keeps its conversation
 * until it is answered. */
void chat_prune_threads(struct chat *c) {
    for (int i = 0; i < c->nthreads;) {
        struct chat_thread *t = c->threads[i];
        if (chat_thread_busy(c, t) || thread_alive(c, t)) {
            i++;
            continue;
        }
        if (c->current == t) {
            c->current = NULL;
            if (c->visible) chat_start_picking(c);
        }
        chat_free_thread(t);
        c->threads[i] = c->threads[--c->nthreads];
        c->dirty = true;
    }
}

static bool pick_matches(const struct chat *c, const struct pick_entry *e) {
    if (c->filter_len == 0) return true;
    if (e->kind == TH_CALL && !strncmp(e->key, c->filter, c->filter_len)) return true;
    for (const char *p = e->label; *p; p++)
        if (backmux_name_starts_like(p, c->filter, c->filter_len)) return true;
    return false;
}

/* The n-th entry the filter lets through, or NULL. */
const struct pick_entry *chat_pick_at(const struct chat *c, int n) {
    for (int i = 0; i < c->npicks; i++)
        if (pick_matches(c, &c->picks[i]) && n-- == 0) return &c->picks[i];
    return NULL;
}

int chat_pick_count(const struct chat *c) {
    int n = 0;
    for (int i = 0; i < c->npicks; i++)
        if (pick_matches(c, &c->picks[i])) n++;
    return n;
}

void chat_show_thread(struct chat *c, struct chat_thread *t) {
    c->current = t;
    c->picking = false;
    if (t) {
        if (!t->agent[0]) (void)thread_is_agent(c, t);
        t->unread = 0;
        t->scroll = 0;
    }
    c->dirty = true;
}

void chat_start_picking(struct chat *c) {
    c->picking = true;
    c->filter_len = 0;
    c->filter[0] = '\0';
    c->pick_sel = 0;
    chat_refresh_picks(c);
    c->dirty = true;
}

void chat_pick_confirm(struct chat *c) {
    const struct pick_entry *e = chat_pick_at(c, c->pick_sel);
    if (!e) {
        if (c->filter_len) chat_set_notice(c, "no recipient matches '%s'", c->filter);
        else chat_set_notice(c, "no recipients available");
        return;
    }
    struct chat_thread *t = chat_get_thread(c, e->kind, e->key, e->label);
    if (!t) {
        chat_set_notice(c, "too many conversations are open");
        return;
    }
    if (e->agent[0]) snprintf(t->agent, sizeof(t->agent), "%s", e->agent);
    chat_show_thread(c, t);
}
