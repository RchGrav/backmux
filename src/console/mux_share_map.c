#include "mux.h"
#include "bus.h"
#include "mux_share.h"
#include "mux_share_int.h"

/* console/mux_share_map.c - changes to the machine's map (mux_share.h):
 * the set lines, how a map applies them, and the primary's check that a
 * change was made on the map as it is now (docs/linked-workspaces.md,
 * section 6, rule 3).
 *
 *   set req=R base=N PLACE=ID/NAME PLACE=- ...
 *       a terminal's request R, made on the map as of change N (to the primary)
 *   set seq=S by=PID req=R PLACE=...
 *       change S of the map: request R of the terminal PID (from the primary, to all)
 *   set seq=S PLACE=...
 *       the whole map as of change S (from the primary, to a new terminal)
 *   refused req=R seq=S PLACE=...
 *       request R named a place or a pane that another terminal changed after
 *       change N; nothing of it is applied, and the places it named follow as
 *       they are now (from the primary, to the sender)
 *   ack req=R
 *       request R was applied before: it was sent again after a handover
 *
 * The places of one set change together: every pane named leaves its place
 * first, then each goes to its new one, and a pane left without a place
 * leaves the map. Every terminal keeps the numbers (seq, the change of
 * each place, the last request applied from each terminal), so the one
 * that becomes the primary after a handover checks requests the same way. */

struct entry {
    int at;
    char id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1];
};

static long long num(const char *line, const char *key) {
    const char *v = backmux_console_kv_get(line, key);
    return v ? strtoll(v, NULL, 10) : 0;
}

struct pane *share_unheld_pane(const char *id, const char *name) {
    struct pane *p = calloc(1, sizeof(*p));
    if (!p || !(p->scr = backmux_screen_new(1, 1))) {
        free(p);
        return NULL;
    }
    p->rfd = p->wfd = -1;
    p->saved = -1;
    p->cpu_pct = -1;
    p->prompt_empty = true;
    snprintf(p->id, sizeof(p->id), "%s", id);
    snprintf(p->name, sizeof(p->name), "%s", name);
    return p;
}

void share_drop_pane(struct mux *m, struct pane *p) {
    if (m->copying.pane == p) m->copying.pane = NULL;
    if (m->pn.drag.pane == p) m->pn.drag.on = false, m->pn.drag.pane = NULL;
    mux_pane_forget(m, p);
    mux_pane_free(p);
}

/* A set line's entries: the words PLACE=ID/NAME and PLACE=-. */
static int parse_set(const char *line, struct entry *e, int max) {
    int n = 0;
    for (const char *t = strchr(line, ' '); t && n < max; t = strchr(t + 1, ' ')) {
        int at = -1, used = 0;
        if (!isdigit((unsigned char)t[1]) || sscanf(t + 1, "%d=%n", &at, &used) != 1 || at < 0 || at >= MUX_SLOTS) continue;
        const char *v = t + 1 + used;
        size_t len = strcspn(v, " ");
        e[n].at = at;
        e[n].id[0] = e[n].name[0] = '\0';
        if (!(len == 1 && *v == '-')) {
            const char *slash = memchr(v, '/', len);
            if (!slash) continue;
            snprintf(e[n].id, sizeof(e[n].id), "%.*s", (int)(slash - v), v);
            snprintf(e[n].name, sizeof(e[n].name), "%.*s", (int)(len - (size_t)(slash - v) - 1), slash + 1);
        }
        n++;
    }
    return n;
}

/* The entries of a set line, from the space before the first. */
static const char *entries_of(const char *line) {
    const char *t = strchr(line, ' ');
    while (t && !isdigit((unsigned char)t[1])) t = strchr(t + 1, ' ');
    return t ? t : "";
}

/* " PLACE=ID/NAME" or " PLACE=-" after line[k]; k unchanged when it does not fit. */
static size_t put_place(char *line, size_t k, size_t n, int at, const struct pane *p) {
    int w = p ? snprintf(line + k, n - k, " %d=%s/%s", at, p->id, p->name) : snprintf(line + k, n - k, " %d=-", at);
    if (w < 0 || (size_t)w >= n - k) {
        line[k] = '\0';
        return k;
    }
    return k + (size_t)w;
}

/* Before the primary's map is here, a pane already here is this
 * terminal's own: it is kept aside, not dropped. */
static void lift(struct mux *m, struct pane *p, int at, struct pane **loose, int *nloose) {
    struct mux_share *sh = m->share;
    m->base[at] = NULL;
    if (!sh->joined && strcmp(sh->synced[at], p->id) && sh->nmine < MUX_MAX_PANES) {
        sh->mine[sh->nmine] = p, sh->mine_at[sh->nmine++] = at;
        return;
    }
    loose[(*nloose)++] = p;
}

static void apply_set(struct mux *m, const char *line) {
    struct mux_share *sh = m->share;
    static struct entry e[MUX_SLOTS];
    struct pane *loose[2 * MUX_SLOTS];
    int got = parse_set(line, e, MUX_SLOTS), n = 0, nloose = 0;
    /* What this map has already (a terminal's own change, sent back) stays. */
    for (int i = 0; i < got; i++) {
        const struct pane *now = m->base[e[i].at];
        snprintf(sh->synced[e[i].at], ID_STR_LEN, "%s", e[i].id);
        if (!strcmp(now ? now->id : "", e[i].id) && (sh->joined || !now)) {
            if (now) snprintf(m->base[e[i].at]->name, sizeof(now->name), "%s", e[i].name);
            continue;
        }
        e[n++] = e[i];
    }
    if (!n) return;
    /* Every pane named, and every pane on a place named, leaves its place. */
    for (int i = 0; i < n; i++) {
        int at = -1;
        if (m->base[e[i].at]) lift(m, m->base[e[i].at], e[i].at, loose, &nloose);
        struct pane *p = e[i].id[0] ? share_find_id(m, e[i].id, &at) : NULL;
        if (p) lift(m, p, at, loose, &nloose);
    }
    for (int i = 0; i < n; i++) {
        if (!e[i].id[0]) continue;
        struct pane *p = NULL;
        for (int k = 0; k < nloose && !p; k++)
            if (loose[k] && !strcmp(loose[k]->id, e[i].id)) p = loose[k], loose[k] = NULL;
        if (!p) {
            p = share_unheld_pane(e[i].id, e[i].name);
            if (!p) continue;
            mux_pane_identify(m, p); /* show its color on the first shared frame */
        }
        snprintf(p->name, sizeof(p->name), "%s", e[i].name);
        m->base[e[i].at] = p;
    }
    for (int k = 0; k < nloose; k++)
        if (loose[k]) share_drop_pane(m, loose[k]);
    m->advertise = m->dirty = true;
}

/* ---- the numbers ------------------------------------------------------------ */

static long long last_applied(const struct mux_share *sh, int pid) {
    for (int i = 0; i < APPLIED_MAX; i++)
        if (sh->applied[i].pid == pid) return sh->applied[i].req;
    return 0;
}

static void set_applied(struct mux_share *sh, int pid, long long req) {
    if (!pid || !req) return;
    int slot = -1;
    for (int i = 0; i < APPLIED_MAX && slot < 0; i++)
        if (sh->applied[i].pid == pid) slot = i;
    for (int i = 0; i < APPLIED_MAX && slot < 0; i++)
        if (!sh->applied[i].pid) slot = i;
    if (slot < 0) slot = (int)(req % APPLIED_MAX); /* every one in use: terminals long gone among them */
    if (sh->applied[slot].pid != pid || sh->applied[slot].req < req) sh->applied[slot] = (struct applied){pid, req};
}

/* Change seq, request req of terminal by, changed the places of line. */
static void record(struct mux_share *sh, const char *line, long long seq, int by, long long req) {
    static struct entry e[MUX_SLOTS];
    int n = parse_set(line, e, MUX_SLOTS);
    for (int i = 0; i < n; i++) sh->place_seq[e[i].at] = seq, sh->place_by[e[i].at] = by;
    if (seq > sh->seq) sh->seq = seq;
    set_applied(sh, by, req);
}

/* Whether a terminal other than pid changed place at after change base. */
static bool changed_since(const struct mux_share *sh, int at, long long base, int pid) {
    return sh->place_seq[at] > base && sh->place_by[at] != pid;
}

static void pend(struct mux_share *sh, long long req, const char *line) {
    if (sh->npending == PENDING_MAX) { /* the oldest is not sent again after a handover */
        free(sh->pending[0].line);
        memmove(sh->pending, sh->pending + 1, (size_t)(PENDING_MAX - 1) * sizeof(sh->pending[0]));
        sh->npending--;
    }
    char *copy = strdup(line);
    if (copy) {
        sh->pending[sh->npending].req = req;
        sh->pending[sh->npending].line = copy;
        sh->npending++;
    }
}

void share_answered(struct mux_share *sh, long long req) {
    int k = 0;
    for (int i = 0; i < sh->npending; i++) {
        if (sh->pending[i].req <= req) free(sh->pending[i].line);
        else sh->pending[k++] = sh->pending[i];
    }
    sh->npending = k;
}

void share_send_again(struct mux *m) {
    for (int i = 0; i < m->share->npending; i++) bus_send(m->bus, -1, m->share->pending[i].line);
}

void share_took_over(struct mux *m) {
    struct mux_share *sh = m->share;
    /* What changed here since the last agreed map is a change of the
     * machine's map now: a request checked against it conflicts with it. */
    bool any = false;
    for (int s = 0; s < MUX_SLOTS; s++)
        if (strcmp(sh->synced[s], m->base[s] ? m->base[s]->id : "")) {
            sh->place_seq[s] = sh->seq + 1, sh->place_by[s] = (int)getpid();
            any = true;
        }
    if (any) sh->seq++;
    share_answered(sh, LLONG_MAX);
}

/* ---- sending and receiving -------------------------------------------------- */

void share_send_changes(struct mux *m) {
    struct mux_share *sh = m->share;
    /* Reserve room for the sequence, writer, request and base fields. */
    static char body[BUS_LINE_MAX - 96], line[BUS_LINE_MAX];
    size_t k = 0;
    body[0] = '\0';
    for (int s = 0; s < MUX_SLOTS; s++) {
        const struct pane *p = m->base[s];
        if (!strcmp(p ? p->id : "", sh->synced[s])) continue;
        size_t was = k;
        if ((k = put_place(body, k, sizeof(body), s, p)) == was) break; /* the rest goes in the next pass */
        snprintf(sh->synced[s], ID_STR_LEN, "%s", p ? p->id : "");
    }
    if (!k) return;
    long long req = ++sh->req;
    if (primary(m)) {
        snprintf(line, sizeof(line), "set seq=%lld by=%d req=%lld%s", sh->seq + 1, (int)getpid(), req, body);
        record(sh, line, sh->seq + 1, (int)getpid(), req);
    } else {
        snprintf(line, sizeof(line), "set req=%lld base=%lld%s", req, sh->seq, body);
        pend(sh, req, line);
    }
    bus_send(m->bus, -1, line);
}

void share_send_map(struct mux *m, int peer) {
    static char line[BUS_LINE_MAX];
    size_t k = (size_t)snprintf(line, sizeof(line), "set seq=%lld", m->share->seq);
    for (int s = 0; s < MUX_SLOTS; s++)
        if (m->base[s]) k = put_place(line, k, sizeof(line), s, m->base[s]);
    bus_send(m->bus, peer, line);
}

void share_prim_set(struct mux *m, int peer, const char *line) {
    struct mux_share *sh = m->share;
    static struct entry e[MUX_SLOTS];
    static char out[BUS_LINE_MAX];
    int pid = bus_peer_pid(m->bus, peer), n = parse_set(line, e, MUX_SLOTS);
    long long req = num(line, "req"), base = num(line, "base");
    if (req && req <= last_applied(sh, pid)) {
        share_say(m, peer, "ack req=%lld", req);
        return;
    }
    bool stale = false;
    for (int i = 0; i < n && !stale; i++) {
        int at = -1;
        stale = changed_since(sh, e[i].at, base, pid) ||
                (e[i].id[0] && share_find_id(m, e[i].id, &at) && changed_since(sh, at, base, pid));
    }
    set_applied(sh, pid, req);
    if (stale) {
        size_t k = (size_t)snprintf(out, sizeof(out), "refused req=%lld seq=%lld", req, sh->seq);
        for (int i = 0; i < n; i++) k = put_place(out, k, sizeof(out), e[i].at, m->base[e[i].at]);
        for (int i = 0; i < n; i++) {
            int at = -1;
            bool named = false;
            if (!e[i].id[0] || !share_find_id(m, e[i].id, &at)) continue;
            for (int j = 0; j < n && !named; j++) named = e[j].at == at;
            if (!named) k = put_place(out, k, sizeof(out), at, m->base[at]);
        }
        bus_send(m->bus, peer, out);
        return;
    }
    apply_set(m, line);
    snprintf(out, sizeof(out), "set seq=%lld by=%d req=%lld%s", sh->seq + 1, pid, req, entries_of(line));
    record(sh, out, sh->seq + 1, pid, req);
    bus_send(m->bus, -1, out); /* to every terminal, the sender too */
    share_settle(m);
}

void share_on_set(struct mux *m, const char *line) {
    struct mux_share *sh = m->share;
    apply_set(m, line);
    int by = (int)num(line, "by");
    long long seq = num(line, "seq"), req = num(line, "req");
    if (by) record(sh, line, seq, by, req);
    else if (seq > sh->seq) sh->seq = seq;
    if (by == (int)getpid()) share_answered(sh, req);
    if (sh->joined) share_settle(m);
}

void share_on_refused(struct mux *m, const char *line) {
    struct mux_share *sh = m->share;
    share_answered(sh, num(line, "req"));
    apply_set(m, line);
    if (num(line, "seq") > sh->seq) sh->seq = num(line, "seq");
    mux_notice(m, "another terminal changed these places first: the change is undone");
    share_settle(m);
}
