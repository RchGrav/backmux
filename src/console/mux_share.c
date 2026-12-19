#include "mux.h"
#include "bus.h"
#include "mux_share.h"
#include "mux_share_int.h"
#include "mux_approval.h"
#include "backmux/platform.h"

/* console/mux_share.c - the machine's one map, kept over the bus
 * (mux_share.h). Lines on the bus:
 *
 *   set ... / refused ... / ack   changes to the map (mux_share_map.c)
 *   wide w=WINDOW v=0|1           a window's H (1) or V (0)
 *   end                           the primary's map is all sent (to a new client)
 *   shows z=ZONE pid=PID          a terminal shows ZONE (to the primary)
 *   shown z=ZONE pid=PID          ZONE is shown by PID, 0 nobody (from the primary)
 *   hold id=ID / drop id=ID       this terminal has, or no longer has, a connection to ID
 *   want id=ID                    this terminal shows ID's zone and needs its connection
 *   release id=ID                 let go of ID's connection (from the primary)
 *   take id=ID                    connect to ID now (from the primary)
 *   attached id=ID                another terminal took ID's console (to the primary)
 *   return id=ID                  another machine let go of ID: back to its place (to the primary)
 *
 * and the zone lines of mux_share_zone.c: takes, kept, sizes, zlayout. */

struct pane *share_find_id(const struct mux *m, const char *id, int *at) {
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i] && !strcmp(m->base[i]->id, id)) {
            if (at) *at = i;
            return m->base[i];
        }
    return NULL;
}

bool share_in_list(char (*l)[ID_STR_LEN], int n, const char *id) {
    for (int i = 0; i < n; i++)
        if (!strcmp(l[i], id)) return true;
    return false;
}

void share_list_add(char (*l)[ID_STR_LEN], int *n, const char *id) {
    if (!share_in_list(l, *n, id) && *n < MUX_MAX_PANES) snprintf(l[(*n)++], ID_STR_LEN, "%s", id);
}

void share_list_drop(char (*l)[ID_STR_LEN], int *n, const char *id) {
    for (int i = 0; i < *n; i++)
        if (!strcmp(l[i], id)) {
            memmove(l[i], l[i + 1], (size_t)(*n - i - 1) * ID_STR_LEN);
            (*n)--;
            return;
        }
}

/* A map update can leave the window empty. Following a hidden process
 * here would move the receiving terminal when someone drops a process. */
void share_settle(struct mux *m) {
    if (m->active && mux_base_slot(m, m->active) < 0) m->active = NULL;
    mux_relayout(m);
    mux_focus_in_view(m);
}

void share_say(struct mux *m, int peer, const char *fmt, ...) {
    char line[BUS_LINE_MAX];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(line, sizeof(line), fmt, ap);
    va_end(ap);
    bus_send(m->bus, peer, line);
}

/* The word after key= in line, copied. */
static bool word(const char *line, const char *key, char *out, size_t n) {
    const char *v = backmux_console_kv_get(line, key);
    if (!v) return false;
    snprintf(out, n, "%.*s", (int)strcspn(v, " "), v);
    return out[0] != '\0';
}

/* ---- lines from the bus ----------------------------------------------------- */

/* The primary's map is here. A pane kept aside that is on it takes its
 * place there; the others go to a zone nobody uses, which this terminal
 * then shows. */
/* A notice of what stays true for the terminal's life: it shows for 10
 * seconds from now, as the terminal may open its first panes first. */
static void lasting_notice(struct mux *m, const char *text) {
    mux_notice(m, "%s", text);
    m->notice_until = mux_mono_ms() + 10000;
}

static void joined(struct mux *m) {
    struct mux_share *sh = m->share;
    for (int i = 0; i < MUX_SLOTS; i++) /* opened here, at a place the primary's map leaves empty */
        if (m->base[i] && strcmp(sh->synced[i], m->base[i]->id) && sh->nmine < MUX_MAX_PANES) {
            sh->mine[sh->nmine] = m->base[i], sh->mine_at[sh->nmine++] = i;
            m->base[i] = NULL;
        }
    bool again = sh->was_joined; /* after a handover: this terminal keeps the zone it shows */
    int to = again ? mux_view_zone(m) : -1;
    for (int z = 0; z < MUX_ZONES && to < 0; z++) {
        bool empty = sh->zone_pid[z] == 0;
        for (int r = z * 36; r < z * 36 + 36 && empty; r++)
            if (m->base[mux_rank_slot(r)]) empty = false;
        if (empty) to = z;
    }
    if (to < 0) {
        /* No zone for it: this terminal keeps a map of its own, with the
         * panes it had before it joined, at their places. */
        lasting_notice(m, "every zone is in use: this terminal's map is its own");
        sh->alone = true;
        for (int s = 0; s < MUX_SLOTS; s++)
            if (m->base[s]) share_drop_pane(m, m->base[s]), m->base[s] = NULL;
        for (int i = 0; i < sh->nmine; i++) m->base[sh->mine_at[i]] = sh->mine[i];
        sh->nmine = 0;
        m->advertise = m->dirty = true;
        mux_relayout(m);
        return;
    }
    if (!sh->nmine && !again) mux_align_window(m, to * 9); /* still starting: its first pane opens there */
    bool placed = false;
    for (int i = 0; i < sh->nmine; i++) {
        struct pane *p = sh->mine[i];
        int at = -1;
        struct pane *same = share_find_id(m, p->id, &at);
        if (same) {
            m->base[at] = p;
            share_drop_pane(m, same);
            continue;
        }
        int s = !connected(p) ? -1 : again ? sh->mine_at[i] : mux_rank_slot(to * 36 + mux_slot_rank(sh->mine_at[i]) % 36);
        if (s >= 0 && m->base[s]) s = mux_new_place(m, to);
        if (s < 0) {
            share_drop_pane(m, p);
            continue;
        }
        m->base[s] = p;
        placed = true;
    }
    sh->nmine = 0;
    sh->joined = sh->was_joined = true;
    sh->sent_zone = -1, sh->nheld = 0, sh->nwanting = 0;
    m->advertise = m->dirty = true;
    share_send_again(m); /* after a handover: what the last primary did not answer */
    if (again) {
        share_settle(m);
    } else if (placed) {
        mux_go_zone(m, to);
        mux_relayout(m); /* not settle: in an empty zone it would follow a pane into another */
    } else {
        mux_relayout(m); /* settling would follow another terminal's pane out of this zone */
    }
    if (!again) mux_slide_stop(m);
    mux_approval_scan(m);
}

static void from_primary(struct mux *m, const char *line) {
    struct mux_share *sh = m->share;
    char id[ID_STR_LEN] = "", z[8], pid[16];
    (void)word(line, "id", id, sizeof(id));
    if (share_zone_line(m, -1, line)) {
    } else if (!strncmp(line, "set ", 4)) {
        share_on_set(m, line);
    } else if (!strncmp(line, "refused ", 8)) {
        share_on_refused(m, line);
    } else if (!strncmp(line, "ack ", 4)) {
        share_answered(sh, strtoll(line + 8, NULL, 10));
    } else if (!strncmp(line, "wide ", 5) && word(line, "w", z, sizeof(z)) && atoi(z) >= 0 && atoi(z) < MUX_WINDOWS) {
        m->wide[atoi(z)] = sh->synced_wide[atoi(z)] = strstr(line, " v=1") != NULL;
        m->dirty = true;
    } else if (!strncmp(line, "shown ", 6) && word(line, "z", z, sizeof(z)) && word(line, "pid", pid, sizeof(pid))) {
        if (atoi(z) >= 0 && atoi(z) < MUX_ZONES) {
            sh->zone_pid[atoi(z)] = atoi(pid);
            m->dirty = true;
        }
    } else if (!strncmp(line, "release ", 8) && id[0]) {
        share_on_release(m, id);
    } else if (!strncmp(line, "take ", 5) && id[0]) {
        share_on_take(m, id);
    } else if (!strncmp(line, "approval_open ", 14)) {
        mux_approval_on_open(m, line + 14);
    } else if (!strncmp(line, "approval_done ", 14)) {
        mux_approval_on_done(m, line + 14);
    } else if (!strcmp(line, "setup_done")) {
        m->first_run_hint = false;
        m->dirty = true;
    } else if (!strcmp(line, "end")) {
        joined(m);
    } else if (!strncmp(line, "version ", 8) && !sh->joined) {
        /* the primary speaks another version of these lines (bus.h) */
        sh->alone = true;
        lasting_notice(m, "backmux versions differ: this terminal's map is its own");
    }
}

static void from_client(struct mux *m, int peer, const char *line) {
    char id[ID_STR_LEN] = "", z[8], pid[16];
    (void)word(line, "id", id, sizeof(id));
    if (share_zone_line(m, peer, line)) {
    } else if (!strncmp(line, "set ", 4)) {
        share_prim_set(m, peer, line);
    } else if (!strncmp(line, "wide ", 5) && word(line, "w", z, sizeof(z)) && atoi(z) >= 0 && atoi(z) < MUX_WINDOWS) {
        m->wide[atoi(z)] = m->share->synced_wide[atoi(z)] = strstr(line, " v=1") != NULL;
        bus_send(m->bus, -1, line);
        m->dirty = true;
    } else if (!strncmp(line, "shows ", 6) && word(line, "z", z, sizeof(z)) && word(line, "pid", pid, sizeof(pid))) {
        share_prim_shows(m, peer, atoi(pid), atoi(z));
    } else if (id[0] && !strncmp(line, "hold ", 5)) {
        share_prim_hold(m, peer, id, true);
    } else if (id[0] && !strncmp(line, "drop ", 5)) {
        share_prim_hold(m, peer, id, false);
    } else if (id[0] && !strncmp(line, "want ", 5)) {
        share_prim_want(m, peer, id);
    } else if (id[0] && !strncmp(line, "attached ", 9)) {
        share_prim_attached(m, id);
    } else if (id[0] && !strncmp(line, "return ", 7)) {
        share_prim_return(m, id);
    } else if (!strncmp(line, "approval_open ", 14)) {
        if (!mux_approval_on_open(m, line + 14)) {
            bus_send(m->bus, peer, "tool_err too many pending sign-in requests");
        } else {
            bus_send(m->bus, -1, line);
            bus_send(m->bus, peer, "tool_sent");
        }
    } else if (!strncmp(line, "approval_done ", 14)) {
        bus_send(m->bus, -1, line);
        mux_approval_on_done(m, line + 14);
    } else if (!strcmp(line, "setup_done")) {
        m->first_run_hint = false;
        m->dirty = true;
        bus_send(m->bus, -1, line);
    }
}

static void on_line(void *ctx, int peer, const char *line) {
    if (!strncmp(line, "activity ", 9)) {
        mux_pane_activity(ctx, line + 9);
        return;
    }
    if (((struct mux *)ctx)->share->alone) return;
    if (peer < 0) from_primary(ctx, line);
    else from_client(ctx, peer, line);
}

static void on_peer(void *ctx, int peer, bool came) {
    struct mux *m = ctx;
    struct mux_share *sh = m->share;
    if (sh->alone) return;
    if (came) {
        for (int w = 0; w < MUX_WINDOWS; w++)
            if (m->wide[w]) share_say(m, peer, "wide w=%d v=1", w);
        share_send_map(m, peer);
        for (int z = 0; z < MUX_ZONES; z++) share_say(m, peer, "shown z=%d pid=%d", z, sh->zone_pid[z]);
        share_zone_send_all(m, peer);
        share_say(m, peer, "end");
        return;
    }
    /* A terminal left: its connections closed with it, and its zone is free. */
    for (int i = 0; i < HOLDS; i++) {
        struct hold *h = &sh->holds[i];
        if (!h->id[0]) continue;
        if (h->wanted == peer) h->wanted = NOBODY;
        if (h->by == peer) share_prim_hold(m, peer, h->id, false);
    }
    if (sh->peer_pid[peer]) share_prim_shows(m, peer, sh->peer_pid[peer], -1);
    sh->peer_pid[peer] = 0;
}

/* Whether a terminal's process has ended. One that has exited and that its
 * parent has not reaped yet has ended too, though kill(pid, 0) still finds
 * it: its bus connection closed as it exited, so another terminal can
 * take the bus before it is reaped. */
bool share_workspace_ended(int pid) {
    char state = 0;
    if (kill(pid, 0) != 0) return errno == ESRCH;
    return backmux_read_proc_stat_tokens(pid, &state, NULL) == 0 && state == 'Z';
}

static void on_role(void *ctx, enum bus_role role) {
    struct mux *m = ctx;
    struct mux_share *sh = m->share;
    if (sh->alone) return;
    if (role == BUS_CLIENT) {
        /* A primary's map comes; until then, nothing is sent from here. */
        sh->joined = false;
        memset(sh->synced, 0, sizeof(sh->synced));
        memset(sh->synced_wide, 0, sizeof(sh->synced_wide));
        share_zone_agreed(m); /* the primary's sizes and layouts come with its map */
        sh->taking = -1;
    } else if (role == BUS_PRIMARY) {
        /* This copy's map is the machine's map now. */
        share_took_over(m);
        memset(sh->holds, 0, sizeof(sh->holds));
        /* The zones of the terminals still running stay theirs while they
         * connect again; the last primary's zone is free. */
        for (int z = 0; z < MUX_ZONES; z++)
            if (sh->zone_pid[z] && sh->zone_pid[z] != (int)getpid() && share_workspace_ended(sh->zone_pid[z]))
                sh->zone_pid[z] = 0;
        memset(sh->peer_pid, 0, sizeof(sh->peer_pid));
        for (int s = 0; s < MUX_SLOTS; s++) snprintf(sh->synced[s], ID_STR_LEN, "%s", m->base[s] ? m->base[s]->id : "");
        memcpy(sh->synced_wide, m->wide, sizeof(sh->synced_wide));
        share_zone_agreed(m);
        sh->nheld = sh->nwanting = 0;
        sh->sent_zone = sh->taking = -1;
        sh->joined = true;
        mux_approval_scan(m);
    }
}

/* ---- the interface ---------------------------------------------------------- */

void mux_share_open(struct mux *m) {
    m->share = calloc(1, sizeof(*m->share));
    if (!m->share) return;
    m->share->sent_zone = m->share->taking = -1;
    m->now = mux_mono_ms(); /* a notice from the join lasts from now */
    m->bus = bus_open(m->store, &(struct bus_events){.ctx = m, .line = on_line, .role = on_role, .peer = on_peer});
    /* A new client waits for the primary's map, so the keys that started
     * this terminal act on the machine's map, in a zone of its own. */
    int64_t until = mux_mono_ms() + 1000;
    while (m->bus && bus_role(m->bus) == BUS_CLIENT && !m->share->joined && !m->share->alone && mux_mono_ms() < until) {
        struct pollfd pf[BUS_POLL_FDS];
        int n = bus_poll_fds(m->bus, pf, BUS_POLL_FDS), pr = poll(pf, (nfds_t)n, 50);
        bus_poll_done(m->bus, pf, pr > 0 ? n : 0, mux_mono_ms());
    }
    if (m->share->alone && m->bus) {
        bus_close(m->bus);
        m->bus = NULL;
    } else if (m->bus && bus_role(m->bus) == BUS_CLIENT && !m->share->joined) {
        /* it joins when the map arrives; until then its panes are its own */
        mux_notice(m, "no map from the primary yet: this terminal's panes are its own until it arrives");
    }
}

void mux_share_close(struct mux *m) {
    bus_close(m->bus);
    m->bus = NULL;
    if (m->share) {
        for (int i = 0; i < m->share->nmine; i++) mux_pane_free(m->share->mine[i]);
        share_answered(m->share, LLONG_MAX);
        for (int z = 0; z < MUX_ZONES; z++) mux_split_clear(&m->share->synced_splits[z]);
    }
    free(m->share);
    m->share = NULL;
}

int mux_pane_here(const struct mux *m) {
    if (!m->share || !m->bus || !m->share->joined) return mux_pane_total(m);
    int z = mux_view_zone(m), n = 0;
    for (int s = 0; s < MUX_SLOTS; s++)
        if (m->base[s] && (connected(m->base[s]) || zone_of(s) == z)) n++;
    return n;
}

bool mux_share_keeps_open(const struct mux *m) {
    return m->share && m->bus && m->share->joined && mux_pane_total(m) > 0;
}

void mux_share_hand_back(struct mux *m, struct pane *p) {
    if (!m->share || !m->bus || !m->share->joined) return;
    mux_base_remove(m, p);
    mux_share_sync(m);
    share_drop_pane(m, p); /* off the map, so the exit's cleanup would not free it */
}

/* Whether another terminal runs: a chat/mux.<pid> file, the pane list
 * each terminal writes, of a process that is alive. */
static bool other_workspace_runs(const struct mux *m) {
    char dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", m->store->base) != 0) return true;
    DIR *d = opendir(dir);
    struct dirent *e;
    bool found = false;
    while (d && !found && (e = readdir(d))) {
        int pid = 0;
        char tail[2] = "";
        if (sscanf(e->d_name, "mux.%d%1s", &pid, tail) == 1 && pid > 1 && pid != (int)getpid() &&
            !share_workspace_ended(pid))
            found = true;
    }
    if (d) closedir(d);
    return found;
}

bool mux_share_first(const struct mux *m) {
    if (mux_pane_total(m) != 1) return false;
    if (m->bus) return m->share && bus_role(m->bus) == BUS_PRIMARY;
    /* FIFO consoles have no bus: first when no other terminal runs */
    return backmux_console_fallback_selected() && !other_workspace_runs(m);
}

int mux_share_zone_owner(const struct mux *m, int z) {
    if (!m->share || !m->bus || z < 0 || z >= MUX_ZONES) return 0;
    int pid = m->share->zone_pid[z];
    return pid == (int)getpid() ? 0 : pid;
}

bool mux_share_zone_taken(const struct mux *m, int z) {
    return mux_share_zone_owner(m, z) != 0;
}

bool mux_share_zone_confirmed(const struct mux *m, int z) {
    if (!m->share || !m->bus || !m->share->joined || bus_role(m->bus) == BUS_WAITING) return false;
    if (z < 0 || z >= MUX_ZONES || m->share->zone_pid[z] != (int)getpid()) return false;
    /* The primary sends both assignments of a swap. The first can arrive
     * while the previous zone still names this terminal. */
    for (int i = 0; i < MUX_ZONES; i++)
        if (i != z && m->share->zone_pid[i] == (int)getpid()) return false;
    return true;
}

void mux_share_broadcast(struct mux *m, const char *line) {
    if (!m || !m->bus || !line || !line[0]) return;
    if (bus_role(m->bus) == BUS_WAITING) return;
    bus_send(m->bus, -1, line);
}

void mux_share_sync(struct mux *m) {
    struct mux_share *sh = m->share;
    if (sh && sh->alone && m->bus) {
        bus_close(m->bus);
        m->bus = NULL;
    }
    if (!sh || !m->bus || !sh->joined || bus_role(m->bus) == BUS_WAITING) return;
    /* The zone shown here: a move into one another terminal shows takes
     * it, and the two swap (mux_share_zone.c). */
    share_zone_follow(m);
    int z = mux_view_zone(m);
    /* Once a second: a terminal that ended without leaving the bus (it
     * never connected again after a handover) frees its zone, and the pane
     * of a process that ended in a zone nobody holds leaves the map. */
    if (primary(m) && m->now - sh->zones_checked >= 1000) {
        sh->zones_checked = m->now;
        share_prim_check(m);
        for (int i = 0; i < MUX_ZONES; i++)
            if (sh->zone_pid[i] && sh->zone_pid[i] != (int)getpid() && share_workspace_ended(sh->zone_pid[i]))
                share_prim_shows(m, NOBODY, sh->zone_pid[i], -1);
    }
    if (z != sh->sent_zone && sh->taking != z) {
        if (primary(m)) share_prim_shows(m, SELF, (int)getpid(), z);
        else share_say(m, -1, "shows z=%d pid=%d", z, (int)getpid());
        sh->sent_zone = z;
        sh->nwanting = 0; /* the panes of the zone shown now are wanted again */
    }
    /* What changed on this map since the last agreed one. */
    share_send_changes(m);
    for (int w = 0; w < MUX_WINDOWS; w++)
        if (m->wide[w] != sh->synced_wide[w]) {
            sh->synced_wide[w] = m->wide[w];
            share_say(m, -1, "wide w=%d v=%d", w, m->wide[w]);
        }
    mux_remember_window(m);
    share_zone_send_changes(m);
    /* Connections: let go of a pane in a zone another terminal shows;
     * attach only visible processes so hidden ones keep their recording
     * dimensions. Report which connections are held. */
    for (int s = 0; s < MUX_SLOTS; s++) {
        struct pane *p = m->base[s];
        if (!p || p->ended) continue;
        if (connected(p) && mux_share_zone_taken(m, zone_of(s))) {
            share_on_release(m, p->id);
        } else if (!connected(p) && zone_of(s) == z && p->visible && !share_in_list(sh->wanting, sh->nwanting, p->id)) {
            share_list_add(sh->wanting, &sh->nwanting, p->id);
            if (primary(m)) share_prim_want(m, SELF, p->id);
            else share_say(m, -1, "want id=%s", p->id);
        } else if (connected(p) && !share_in_list(sh->held, sh->nheld, p->id)) {
            share_list_add(sh->held, &sh->nheld, p->id);
            share_say_held(m, p->id, true);
        }
    }
    for (int i = sh->nheld - 1; i >= 0; i--) {
        if (connected(share_find_id(m, sh->held[i], NULL))) continue;
        char id[ID_STR_LEN];
        snprintf(id, sizeof(id), "%s", sh->held[i]);
        share_list_drop(sh->held, &sh->nheld, id);
        share_say_held(m, id, false);
    }
    for (int i = sh->nwanting - 1; i >= 0; i--)
        if (!share_find_id(m, sh->wanting[i], NULL)) share_list_drop(sh->wanting, &sh->nwanting, sh->wanting[i]);
}
