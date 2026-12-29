#include "chat_impl.h"
#include "link_lists.h"

/* ---- who to talk to --------------------------------------------------------------- */

struct pick_scan {
    struct chat *c;
};

static int cache_record_cb(const char *id, const char *path, struct backmux_run_record *r, void *vctx) {
    (void)path;
    struct bm_chat_cache *cache = vctx;
    if (!r) return 0;
    char agent[AGENT_NAME_MAX] = "";
    bool has_agent = backmux_agent_of_record(r, agent, sizeof(agent));
    bool live = chat_record_live(r);
    int32_t pid = (int32_t)(r->broker_pid > 0 ? r->broker_pid : r->pid);
    bm_chat_cache_put(cache, id, r->has_name ? r->name : "", has_agent ? agent : "", pid, live);
    return 0;
}

void chat_cache_sync(struct chat *c) {
    if (!c || !c->cache || !c->host.store || !bm_chat_cache_is_dirty(c->cache)) return;
    bm_chat_cache_begin_rebuild(c->cache);
    (void)backmux_for_each_record(c->host.store->record_dir, cache_record_cb, c->cache);
    bm_chat_cache_end_rebuild(c->cache);
}

bool chat_lookup_call_id(struct chat *c, const char *name, char *id_out, size_t cap) {
    if (id_out && cap) id_out[0] = '\0';
    if (!c || !c->cache || !name || !*name) return false;
    chat_cache_sync(c);
    return bm_chat_cache_lookup_id(c->cache, name, id_out, cap);
}

int chat_extra_poll_fds(const struct chat *c, struct pollfd *pfds, int max) {
    int n = 0;
    int wfd = c && c->cache ? bm_chat_cache_watch_fd(c->cache) : -1;
    if (wfd >= 0 && n < max) pfds[n++] = (struct pollfd){.fd = wfd, .events = POLLIN};
    int hfd = c && c->hist ? bm_chat_history_fd(c->hist) : -1;
    if (hfd >= 0 && n < max) pfds[n++] = (struct pollfd){.fd = hfd, .events = POLLIN};
    return n;
}

void chat_extra_poll_done(struct chat *c, const struct pollfd *pfds, int n) {
    if (!c) return;
    int wfd = c->cache ? bm_chat_cache_watch_fd(c->cache) : -1;
    int hfd = c->hist ? bm_chat_history_fd(c->hist) : -1;
    for (int k = 0; k < n; k++) {
        if (!(pfds[k].revents & (POLLIN | POLLHUP | POLLERR))) continue;
        if (wfd >= 0 && pfds[k].fd == wfd && bm_chat_cache_on_watch_ready(c->cache)) {
            chat_prune_threads(c);
            if (c->attached && c->visible && c->picking) {
                chat_refresh_picks(c);
                int cnt = chat_pick_count(c);
                if (c->pick_sel >= cnt) c->pick_sel = cnt > 0 ? cnt - 1 : 0;
                c->dirty = true;
            }
        }
        if (hfd >= 0 && pfds[k].fd == hfd && c->on_hist_ready) {
            c->on_hist_ready(c->host.app);
            c->dirty = true;
        }
    }
}

static void pick_cached_agent(const char *id, const char *name, const char *agent, void *vctx) {
    struct chat *c = ((struct pick_scan *)vctx)->c;
    if (c->npicks >= CHAT_MAX_PICK || (c->host.run_id && !strcmp(id, c->host.run_id))) return;
    struct pick_entry *e = &c->picks[c->npicks++];
    memset(e, 0, sizeof(*e));
    bm_agent_display_name(agent, BM_HARNESS_NAME, e->agent, sizeof(e->agent));
    e->kind = TH_CALL;
    snprintf(e->key, sizeof(e->key), "%s", id);
    if (name && name[0]) snprintf(e->label, sizeof(e->label), "%s", name);
    else snprintf(e->label, sizeof(e->label), "%.12s", id);
    e->running = true;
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
    bm_agent_display_name(row->agent, row->kind == LINK_ACP ? BM_MANAGED_AGENT_NAME : BM_HARNESS_NAME,
                          e->agent, sizeof(e->agent));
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
        if (c->cache) {
            chat_cache_sync(c);
            char id[AGENT_NAME_MAX] = "";
            bool live = false;
            if (!bm_chat_cache_lookup_by_id(c->cache, t->key, &live, id, sizeof(id)) || !id[0]) return false;
            bm_agent_display_name(id, BM_HARNESS_NAME, t->agent, sizeof(t->agent));
            return true;
        }
        return false;
    }
    if (t->kind == TH_OPERATOR) {
        char program[64], id[AGENT_NAME_MAX];
        if (backmux_inbox_owner(c->host.store, t->key, program, sizeof(program)) == 0 &&
            backmux_agent_name(program, id, sizeof(id)))
            bm_agent_display_name(id, BM_HARNESS_NAME, t->agent, sizeof(t->agent));
        /* a sender outside any process is an agent's harness (runtime/inbox.c
         * names its inbox after the first program above backmux) */
        return true;
    }
    return false;
}

void chat_refresh_picks(struct chat *c) {
    const struct pick_entry *selected = chat_pick_at(c, c->pick_sel);
    struct pick_entry saved = {0};
    if (selected) saved = *selected;
    c->npicks = 0;
    c->picks_ms = c->now;
    struct pick_scan scan = {c};
    if (c->cache) {
        chat_cache_sync(c);
        bm_chat_cache_visit_live_agents(c->cache, pick_cached_agent, &scan);
    }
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
        if (!e && c->npicks < CHAT_MAX_PICK + CHAT_MAX_THREADS) {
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
    if (selected) {
        const struct pick_entry *row;
        for (int i = 0; (row = chat_pick_at(c, i)); i++)
            if (row->kind == saved.kind && !strcmp(row->key, saved.key)) {
                c->pick_sel = i;
                break;
            }
    }
}


/* Whether a conversation's other end is still there: its process running
 * with its console listening, or (outside any process) its inbox in use. */
static bool thread_alive(struct chat *c, const struct chat_thread *t) {
    if (!c->host.store) return true;
    bool listed = false; /* a machine whose link is down: messages to it are held */
    if (t->kind == TH_OPERATOR && strchr(t->key, '@'))
        return t->unread > 0 || link_lists_running(c->host.store, backmux_console_home(), t->key, &listed) || !listed;
    if (t->kind == TH_OPERATOR) return backmux_inbox_live(c->host.store, t->key);
    if (t->kind == TH_OUTSIDE) return t->unread > 0; /* no reply address: gone once read */
    if (c->cache) {
        chat_cache_sync(c);
        bool live = false;
        return bm_chat_cache_lookup_by_id(c->cache, t->key, &live, NULL, 0) && live;
    }
    return false;
}

/* Conversations whose process has ended or been purged leave the window, and
 * their unread counts with them. Why: chat shows who can be talked to now;
 * a name that cannot answer is one more to skip past (the conversation log
 * on disk keeps the history). A send still in flight keeps its conversation
 * until it is answered. */
void chat_prune_threads(struct chat *c) {
    for (int i = 0; i < c->nthreads;) {
        struct chat_thread *t = c->threads[i];
        if (t->group || chat_thread_busy(c, t) || thread_alive(c, t)) {
            i++;
            continue;
        }
        if (c->previous == t) c->previous = NULL;
        if (c->current == t) {
            c->in_len = c->in_cur = 0;
            c->assist = false;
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
    c->removing = NULL;
    if (c->current != t && (c->current || t->draft)) {
        if (c->current) {
            struct chat_thread *old = c->current;
            c->previous = old;
            old->draft = c->input;
            old->draft_len = c->in_len;
            old->draft_cur = c->in_cur;
            old->draft_cap = c->in_cap;
            old->draft_assist = c->assist;
        } else {
            /* The previous conversation was removed. Restore this one's saved draft. */
            free(c->input);
        }
        c->input = t->draft;
        c->in_len = t->draft_len;
        c->in_cur = t->draft_cur;
        c->in_cap = t->draft_cap;
        c->assist = t->draft_assist;
        t->draft = NULL;
        t->draft_len = 0;
    }
    c->current = t;
    if (c->picking && c->pick_assist) c->assist = true;
    c->picking = false;
    c->notice[0] = 0;
    if (t) {
        if (!t->agent[0]) (void)thread_is_agent(c, t);
        t->unread = 0;
        t->active_ms = c->now;
    }
    c->dirty = true;
}

void chat_start_picking(struct chat *c) {
    c->removing = NULL;
    c->picking = true;
    c->filter_len = 0;
    c->filter[0] = '\0';
    c->pick_sel = 0;
    c->npicks = 0;
    c->searching = c->naming = c->pick_assist = false;
    c->notice[0] = 0;
    c->channel[0] = 0;
    bm_chat_assign(c->selection, NULL);
    chat_refresh_picks(c);
    for (int i = 0; c->previous && i < c->npicks; i++)
        if (c->picks[i].kind == c->previous->kind && !strcmp(c->picks[i].key, c->previous->key)) {
            c->pick_sel = i;
            break;
        }
    c->dirty = true;
}

/* Only groups live entirely in this terminal. Direct rows belong to the
 * process or inbox, and the picker refreshes them from those records. */
void chat_pick_remove(struct chat *c) {
    const struct pick_entry *e = chat_pick_at(c, c->pick_sel);
    struct chat_thread *pending = c->removing;
    c->removing = NULL;
    c->dirty = true;
    if (!e || e->kind != TH_GROUP) {
        chat_set_notice(c, "Select a channel or group to remove.");
        return;
    }
    if (c->h < CHAT_MIN_H || c->w < CHAT_MIN_W) {
        chat_set_notice(c, "Enlarge chat to remove a group.");
        return;
    }
    for (int i = 0; i < c->nthreads; i++) {
        struct chat_thread *t = c->threads[i];
        if (!t->group || strcmp(t->key, e->key)) continue;
        if (chat_thread_busy(c, t)) {
            chat_set_notice(c, "Wait for delivery to finish.");
            return;
        }
        c->notice[0] = 0;
        if (!pending) {
            c->removing = t;
            return;
        }
        if (pending != t) return;
        if (c->current == t) {
            c->current = NULL;
            chat_set_draft(c, "", 0);
            c->assist = false;
        }
        if (c->previous == t) c->previous = NULL;
        if (bm_chat_same(c->selection, t->group)) {
            bm_chat_assign(c->selection, NULL);
            c->channel[0] = 0;
        }
        chat_free_thread(t);
        c->threads[i] = c->threads[--c->nthreads];
        c->filter[0] = 0;
        c->filter_len = 0;
        c->searching = false;
        chat_refresh_picks(c);
        if (c->pick_sel >= c->npicks) c->pick_sel = c->npicks ? c->npicks - 1 : 0;
        return;
    }
}

void chat_pick_toggle(struct chat *c, bool copy) {
    const struct pick_entry *e = chat_pick_at(c, c->pick_sel);
    if (!e || e->kind == TH_OUTSIDE) {
        chat_set_notice(c, "Select an agent or inbox.");
        return;
    }
    if (e->kind == TH_GROUP) {
        if (copy || bm_chat_count(c->selection)) {
            chat_set_notice(c, "Clear checks before loading a group.");
            return;
        }
        for (int i = 0; i < c->nthreads; i++) {
            struct chat_thread *t = c->threads[i];
            if (!t->group || strcmp(t->key, e->key)) continue;
            bm_chat_assign(c->selection, t->group);
            snprintf(c->channel, sizeof(c->channel), "%s", bm_chat_name(t->group));
            break;
        }
    } else if (!bm_chat_toggle(c->selection, e->kind == TH_OPERATOR, e->key, e->label, copy)) {
        chat_set_notice(c, "Select at most 64 recipients.");
        return;
    }
    c->notice[0] = 0;
    c->dirty = true;
    c->searching = false;
    if (c->filter_len) {
        c->filter_len = 0;
        c->filter[0] = 0;
        c->pick_sel = (int)(e - c->picks);
    }
}

static struct chat_thread *group_thread(struct chat *c) {
    struct chat_thread *t = NULL;
    bm_chat_channel(c->selection, c->channel);
    for (int i = 0; i < c->nthreads; i++) {
        struct chat_thread *candidate = c->threads[i];
        if (candidate->group && bm_chat_same(candidate->group, c->selection)) {
            t = candidate;
            break;
        }
    }
    if (!t) {
        char key[32];
        snprintf(key, sizeof(key), "group-%u", ++c->group_id);
        t = chat_get_thread(c, TH_GROUP, key, NULL);
        if (!t) return NULL;
        t->group = bm_chat_new();
    }
    bm_chat_assign(t->group, c->selection);
    if (*c->channel) snprintf(t->label, sizeof(t->label), "#%s", c->channel);
    else bm_chat_summary(t->group, t->label, sizeof(t->label));
    return t;
}

void chat_pick_confirm(struct chat *c) {
    if (bm_chat_count(c->selection)) {
        if (!bm_chat_has_to(c->selection)) {
            chat_set_notice(c, "Use Space to select a To recipient.");
            return;
        }
        struct bm_destination d;
        bm_chat_member(c->selection, 0, &d);
        struct chat_thread *t = bm_chat_count(c->selection) == 1 && !*c->channel
            ? chat_get_thread(c, d.inbox ? TH_OPERATOR : TH_CALL, d.key, d.label)
            : group_thread(c);
        if (t) chat_show_thread(c, t);
        else chat_set_notice(c, "Too many conversations are open.");
        return;
    }
    if (*c->channel) {
        chat_set_notice(c, "Use Space to select channel members.");
        return;
    }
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
