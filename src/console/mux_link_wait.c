/* console/mux_link_wait.c - an attach of a linked machine's process that
 * waits for its stream (docs/linked-workspaces.md, section 9, rule 4).
 * The pane stays off the map, and the bar says that it is connecting,
 * until the stream's first bytes arrive. Check placement again then. A
 * refusal, a stream that ends, or WAIT_MS without an answer leave the
 * terminal as it was, with a notice saying why. */
#include "mux_links.h"

#define WAIT_MS 20000  /* the machine's command connects first */
#define NOTICE_MS 2500 /* the notice is said again before it expires */
#define WAITS 8

struct mux_link_waits {
    struct attach_wait {
        struct pane *p;
        bool pull;
        int slot, target_slot;
        char original[ID_STR_LEN];
        int64_t until, noticed;
    } w[WAITS];
    int n;
};

static void say_connecting(struct mux *m, struct attach_wait *w) {
    char label[2 * ALIAS_MAX_LEN + 2];
    mux_links_label(w->p->name, w->p->machine, label, sizeof(label));
    mux_notice(m, "Connecting to %s.", label);
    w->noticed = m->now;
}

bool mux_link_wait_at(struct mux *m, struct pane *p, bool pull, struct pane *replace, int target_slot) {
    if (!m->link_waits && !(m->link_waits = calloc(1, sizeof(*m->link_waits)))) return false;
    struct mux_link_waits *ws = m->link_waits;
    if (ws->n == WAITS) return false;
    struct attach_wait *w = &ws->w[ws->n++];
    *w = (struct attach_wait){.p = p, .pull = pull, .until = m->now + WAIT_MS,
                              .slot = replace ? mux_base_slot(m, replace) : -1,
                              .target_slot = target_slot};
    if (replace) snprintf(w->original, sizeof(w->original), "%s", replace->id);
    say_connecting(m, w);
    return true;
}

bool mux_link_wait(struct mux *m, struct pane *p, bool pull, struct pane *replace) {
    return mux_link_wait_at(m, p, pull, replace, -1);
}

struct pane *mux_link_waiting(const struct mux *m, const char *id) {
    for (int i = 0; m->link_waits && i < m->link_waits->n; i++)
        if (!strcmp(m->link_waits->w[i].p->id, id)) return m->link_waits->w[i].p;
    return NULL;
}

/* Another attach may have filled the original free home while the
 * stream connected. Never displace an existing process on completion. */
static void take(struct mux *m, const struct attach_wait *w) {
    if (w->slot >= 0) {
        struct pane *old = m->base[w->slot];
        if (!old || old != m->active || strcmp(old->id, w->original) || mux_pane_for_record(m, w->p->id)) {
            mux_notice(m, "The pane changed while connecting.");
            mux_pane_free(w->p);
        } else if (mux_replace_pane(m, old, w->p) < 0) mux_pane_free(w->p);
        return;
    }
    if (mux_pane_total(m) >= MUX_MAX_PANES) {
        mux_notice(m, MUX_PANES_FULL);
        mux_pane_free(w->p);
        return;
    }
    int slot = w->target_slot >= 0 ? w->target_slot : w->pull ? mux_pull_slot(m) : -1;
    int result = (w->target_slot >= 0 || w->pull) ? mux_pull_place(m, w->p, slot) : mux_add_pane(m, w->p);
    if (result < 0) mux_pane_free(w->p);
    m->dirty = true;
}

/* The stream's first bytes: NULL when they are the pane's, else why the
 * attach failed. */
static const char *first_bytes(struct mux *m, struct pane *p) {
    char buf[16384];
    ssize_t k = read(p->rfd, buf, sizeof(buf));
    if (k < 0 && (errno == EAGAIN || errno == EINTR)) return "";
    if (k <= 0) return "the connection ended";
    static const char refused[] = "backmux: console already attached";
    if ((size_t)k >= sizeof(refused) - 1 && !memcmp(buf, refused, sizeof(refused) - 1)) return "console already attached";
    mux_scroll_feed(m, p, buf, (size_t)k);
    backmux_screen_discard_output(p->scr); /* its broker answers queries */
    (void)backmux_screen_take_bells(p->scr);
    p->heard = true;
    return NULL;
}

void mux_link_wait_tick(struct mux *m) {
    struct mux_link_waits *ws = m->link_waits;
    for (int i = 0; ws && i < ws->n;) {
        struct attach_wait *w = &ws->w[i];
        struct pollfd pf = {.fd = w->p->rfd, .events = POLLIN};
        const char *why = poll(&pf, 1, 0) > 0 ? first_bytes(m, w->p) : m->now >= w->until ? "it did not answer" : "";
        if (why && !*why) { /* still connecting */
            if (m->now - w->noticed >= NOTICE_MS) say_connecting(m, w);
            i++;
            continue;
        }
        struct attach_wait done = *w;
        memmove(w, w + 1, (size_t)(ws->n - i - 1) * sizeof(*w));
        ws->n--;
        if (!why) {
            take(m, &done);
            continue;
        }
        char label[2 * ALIAS_MAX_LEN + 2];
        mux_links_label(done.p->name, done.p->machine, label, sizeof(label));
        mux_notice(m, "cannot attach %s: %s", label, why);
        mux_pane_free(done.p);
    }
}

int mux_link_wait_poll_fds(const struct mux *m, struct pollfd *pfds, int cap) {
    struct mux_link_waits *ws = m->link_waits;
    int n = 0;
    for (int i = 0; ws && i < ws->n && n < cap; i++)
        pfds[n++] = (struct pollfd){.fd = ws->w[i].p->rfd, .events = POLLIN};
    return n;
}

int64_t mux_link_wait_due(const struct mux *m) {
    struct mux_link_waits *ws = m->link_waits;
    int64_t due = -1;
    for (int i = 0; ws && i < ws->n; i++) {
        int64_t left = ws->w[i].until - m->now;
        int64_t note = ws->w[i].noticed + NOTICE_MS - m->now;
        if (note < left) left = note;
        if (left < 0) left = 0;
        if (due < 0 || left < due) due = left;
    }
    return due;
}

void mux_link_wait_drop(struct mux *m) {
    for (int i = 0; m->link_waits && i < m->link_waits->n; i++) mux_pane_free(m->link_waits->w[i].p);
    free(m->link_waits);
    m->link_waits = NULL;
}
