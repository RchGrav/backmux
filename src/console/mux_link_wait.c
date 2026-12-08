/* console/mux_link_wait.c - an attach of a linked machine's process that
 * waits for its stream (docs/linked-workspaces.md, section 9, rule 4).
 * The pane stays off the map, and the bar says that it is connecting,
 * until the stream's first bytes come. Only then does it take the place
 * chosen at the attach, which ends an idle shell there (mux_take.c). A
 * refusal, a stream that ends, or WAIT_MS without an answer leave the
 * workspace as it was, with a notice saying why. */
#include "mux_links.h"

#define WAIT_MS 20000  /* the machine's command connects first */
#define NOTICE_MS 2500 /* the notice is said again before it expires */
#define LOOK_MS 20
#define WAITS 8

struct mux_link_waits {
    struct attach_wait {
        struct pane *p;
        struct pane *place; /* the active pane at the attach; NULL: none */
        bool add_new;       /* where a new terminal goes (mux_take.c) */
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

bool mux_link_wait(struct mux *m, struct pane *p) {
    if (!m->link_waits && !(m->link_waits = calloc(1, sizeof(*m->link_waits)))) return false;
    struct mux_link_waits *ws = m->link_waits;
    if (ws->n == WAITS) return false;
    struct attach_wait *w = &ws->w[ws->n++];
    *w = (struct attach_wait){p, m->active, m->add_new, m->now + WAIT_MS, 0};
    say_connecting(m, w);
    return true;
}

struct pane *mux_link_waiting(const struct mux *m, const char *id) {
    for (int i = 0; m->link_waits && i < m->link_waits->n; i++)
        if (!strcmp(m->link_waits->w[i].p->id, id)) return m->link_waits->w[i].p;
    return NULL;
}

/* The stream is up: the pane takes the place chosen at the attach, if that
 * pane is still on the map, and else the active pane's. */
static void take(struct mux *m, const struct attach_wait *w) {
    struct pane *active = m->active;
    bool add_new = m->add_new, there = false;
    for (int s = 0; s < MUX_SLOTS && w->place; s++) there = there || m->base[s] == w->place;
    if (there) m->active = w->place;
    m->add_new = w->add_new;
    if (mux_take_place(m, w->p, NULL) != 0) {
        m->active = active;
        mux_pane_free(w->p);
    }
    m->add_new = add_new;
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
    backmux_screen_feed(p->scr, buf, (size_t)k);
    mux_pane_sync_scan(p, buf, (size_t)k, m->now);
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

int64_t mux_link_wait_due(const struct mux *m) { return m->link_waits && m->link_waits->n ? LOOK_MS : -1; }

void mux_link_wait_drop(struct mux *m) {
    for (int i = 0; m->link_waits && i < m->link_waits->n; i++) mux_pane_free(m->link_waits->w[i].p);
    free(m->link_waits);
    m->link_waits = NULL;
}
