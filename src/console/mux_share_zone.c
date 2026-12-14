#include "mux.h"
#include "bus.h"
#include "mux_share.h"
#include "mux_share_int.h"

/* console/mux_share_zone.c - zones over the bus (mux_share.h): a move into
 * a zone that another terminal shows takes it, and the two terminals
 * swap zones; and each zone's sizes and layout, the same in every
 * terminal (docs/linked-workspaces.md, section 5, rule 5). Lines on the bus:
 *
 *   takes z=ZONE pid=PID               PID shows ZONE now; the terminal that
 *                                      showed it gets PID's zone (to the primary)
 *   kept z=ZONE                        no zone for the terminal that shows ZONE:
 *                                      it keeps it (from the primary, to the taker)
 *   zwindow z=ZONE pid=PID box=X,Y,W,H,COLS,ROWS,GRID,SHOWN_W,SHOWN_H
 *   splits z=ZONE                      the zone's divider ratios are even in
 *                                      every view, before its split lines
 *   split z=ZONE v=X,Y,W,H,cols,C..,rows,R..,wide,MASK
 *                                      a view's divider ratios (mux_split.c);
 *                                      even ones take the view off the list
 *   zlayout z=ZONE print=N name=NAME   the layout last loaded or saved in ZONE */

/* A window belongs to the zone currently displayed. Send its requested
 * size so a smaller terminal can fit it without losing the original size. */
static void send_window(struct mux *m, int peer, int z, struct bm_zone_window w) {
    if (w.width)
        share_say(m, peer, "zwindow z=%d pid=%d box=%d,%d,%d,%d,%d,%d,%d,%d,%d", z, w.pid,
                  w.x, w.y, w.width, w.height, w.cols, w.rows, w.grid, w.shown_w, w.shown_h);
}

void mux_remember_window(struct mux *m) {
    int z = mux_view_zone(m);
    if (m->dry || mux_share_zone_taken(m, z)) return;
    struct bm_zone_window w = {.x = m->vx % MUX_ZONE, .y = m->vy % MUX_ZONE,
                               .cols = m->tcols, .rows = m->trows, .pid = (int)getpid(), .grid = m->grid};
    w.shown_w = mux_view_w(m), w.shown_h = mux_view_h(m);
    mux_view_wanted(m, &w.width, &w.height);
    if (bm_zone_remember(m->windows, z, w) && m->share && m->bus && m->share->joined)
        send_window(m, -1, z, w);
}

static void receive_window(struct mux *m, int peer, int z, const char *line) {
    struct bm_zone_window w = {0};
    int grid;
    if (sscanf(line, "zwindow z=%*d pid=%d box=%d,%d,%d,%d,%d,%d,%d,%d,%d", &w.pid, &w.x, &w.y,
               &w.width, &w.height, &w.cols, &w.rows, &grid, &w.shown_w, &w.shown_h) != 10 || w.pid <= 0) return;
    if (peer >= 0 && (m->share->peer_pid[peer] != w.pid || m->share->zone_pid[z] != w.pid)) return;
    if (peer < 0 && w.pid == (int)getpid()) return;
    w.grid = grid != 0;
    if (!bm_zone_remember(m->windows, z, w)) return;
    if (peer >= 0) send_window(m, -1, z, w);
    if (mux_panel_is_open(m, PANEL_ZONES)) m->dirty = true;
}

static void say_split(struct mux *m, int peer, int z, const struct mux_split *s) {
    char v[160];
    if (mux_split_format(s, v, sizeof(v)) <= 0) return;
    for (char *c = v; *c; c++)
        if (*c == ' ') *c = ',';
    share_say(m, peer, "split z=%d v=%s", z, v);
}

/* A view off the list: its ratios, even. */
static void say_even(struct mux *m, int peer, int z, const struct mux_split *s) {
    struct mux_split even = *s;
    for (int k = 0; k < s->w; k++) even.col[k] = 1;
    for (int k = 0; k < s->h; k++) even.row[k] = 1;
    say_split(m, peer, z, &even);
}

static void say_splits(struct mux *m, int peer, int z) {
    share_say(m, peer, "splits z=%d", z);
    for (int i = 0; i < m->splits[z].n; i++) say_split(m, peer, z, &m->splits[z].v[i]);
}

/* The views of zone z whose ratios changed since they were last agreed;
 * true when any did. */
static bool say_split_changes(struct mux *m, int z) {
    const struct mux_splits *now = &m->splits[z], *was = &m->share->synced_splits[z];
    bool any = false;
    for (int i = 0; i < now->n; i++) {
        const struct mux_split *s = &now->v[i], *o = mux_split_find(was, s);
        if (!o || !mux_split_same(s, o)) say_split(m, -1, z, s), any = true;
    }
    for (int i = 0; i < was->n; i++) {
        const struct mux_split *o = &was->v[i];
        if (!mux_split_find(now, o)) say_even(m, -1, z, o), any = true;
    }
    return any;
}

static void say_layout(struct mux *m, int peer, int z) {
    share_say(m, peer, "zlayout z=%d print=%llu name=%s", z, (unsigned long long)m->zone_print[z], m->zone_layout[z]);
}

/* What was last agreed is what this terminal has now: after it joins or
 * takes over, it sends only what changes here later. */
void share_zone_agreed(struct mux *m) {
    struct mux_share *sh = m->share;
    for (int z = 0; z < MUX_ZONES; z++) (void)mux_split_copy(&sh->synced_splits[z], &m->splits[z]);
    memcpy(sh->synced_layout, m->zone_layout, sizeof(sh->synced_layout));
    memcpy(sh->synced_print, m->zone_print, sizeof(sh->synced_print));
}

void share_zone_send_all(struct mux *m, int peer) {
    for (int z = 0; z < MUX_ZONES; z++) {
        say_splits(m, peer, z);
        say_layout(m, peer, z);
        send_window(m, peer, z, bm_zone_window(m->windows, z));
    }
}

/* The sizes and layouts changed here since they were last agreed. */
void share_zone_send_changes(struct mux *m) {
    struct mux_share *sh = m->share;
    for (int z = 0; z < MUX_ZONES; z++) {
        if (say_split_changes(m, z)) (void)mux_split_copy(&sh->synced_splits[z], &m->splits[z]);
        if (strcmp(m->zone_layout[z], sh->synced_layout[z]) || m->zone_print[z] != sh->synced_print[z]) {
            memcpy(sh->synced_layout[z], m->zone_layout[z], sizeof(m->zone_layout[z]));
            sh->synced_print[z] = m->zone_print[z];
            say_layout(m, -1, z);
        }
    }
}

/* The primary: PID moved into zone z. A zone shown by another terminal
 * goes to PID, and that terminal gets PID's zone, or else a zone that no
 * terminal shows. */
void share_prim_takes(struct mux *m, int who, int pid, int z) {
    struct mux_share *sh = m->share;
    if (z < 0 || z >= MUX_ZONES) return;
    int other = sh->zone_pid[z], to = -1;
    if (!other || other == pid || share_workspace_ended(other)) {
        sh->zone_pid[z] = 0;
        share_prim_shows(m, who, pid, z);
        return;
    }
    for (int i = 0; i < MUX_ZONES; i++)
        if (sh->zone_pid[i] == pid) to = i;
    for (int i = 0; i < MUX_ZONES && to < 0; i++)
        if (!sh->zone_pid[i]) to = i;
    if (to < 0) {
        if (who == SELF) share_zone_kept(m, z);
        else share_say(m, who, "kept z=%d", z);
        return;
    }
    sh->zone_pid[z] = pid, sh->zone_pid[to] = other;
    share_say(m, -1, "shown z=%d pid=%d", z, pid);
    share_say(m, -1, "shown z=%d pid=%d", to, other);
    if (who >= 0) sh->peer_pid[who] = pid;
}

/* No zone for the terminal that shows z: this one goes back. */
void share_zone_kept(struct mux *m, int z) {
    struct mux_share *sh = m->share;
    if (sh->taking != z) return;
    sh->taking = -1;
    mux_notice(m, "zone %d is shown in another terminal, and no zone is free for it", z + 1);
    m->vx = sh->last_vx, m->vy = sh->last_vy;
    m->active = NULL;
    mux_settle(m);
}

/* The zone in view, as the primary has it. A move into a zone another
 * terminal shows asks for it; the primary's answer gives it, and this
 * terminal connects to its panes. When another terminal took the zone
 * shown here, this one goes to the zone the primary gave it. */
void share_zone_follow(struct mux *m) {
    struct mux_share *sh = m->share;
    int me = (int)getpid(), z = mux_view_zone(m);
    if (sh->taking >= 0 && (sh->zone_pid[sh->taking] == me || sh->taking != z)) {
        if (sh->zone_pid[sh->taking] == me) sh->sent_zone = sh->taking, sh->nwanting = 0; /* its panes are wanted here now */
        sh->taking = -1;
    }
    if (!mux_share_zone_taken(m, z) || sh->sent_zone < 0) {
        if (sh->taking < 0) sh->last_vx = m->vx, sh->last_vy = m->vy;
        return;
    }
    if (z != sh->sent_zone) { /* moved here: take it */
        if (sh->taking != z) {
            sh->taking = z;
            if (primary(m)) {
                share_prim_takes(m, SELF, me, z);
                /* A peer can ask for this zone back before the next pass.
                 * The primary already knows its own assignment. */
                if (sh->zone_pid[z] == me) {
                    sh->sent_zone = z;
                    sh->taking = -1;
                    sh->nwanting = 0;
                    sh->last_vx = m->vx;
                    sh->last_vy = m->vy;
                }
            } else share_say(m, -1, "takes z=%d pid=%d", z, me);
        }
        return;
    }
    int to = -1; /* taken from this terminal: the zone the primary gave it */
    for (int i = 0; i < MUX_ZONES; i++)
        if (sh->zone_pid[i] == me) to = i;
    m->active = NULL; /* a pane in the zone left: settle would follow it back */
    if (to >= 0) {
        mux_notice(m, "another terminal took zone %d: this one shows zone %d", z + 1, to + 1);
        sh->sent_zone = to, sh->nwanting = 0;
        mux_go_zone(m, to);
        mux_relayout(m); /* not settle: in an empty zone it would follow a pane into another */
    } else {
        mux_notice(m, "zone %d is shown in another terminal", z + 1);
        m->vx = sh->last_vx, m->vy = sh->last_vy;
        mux_settle(m);
    }
    sh->last_vx = m->vx, sh->last_vy = m->vy;
}

/* A split line's view into zone z's list, and into what was agreed. */
static void split_from(struct mux *m, int z, const char *v) {
    char text[160];
    struct mux_split s;
    snprintf(text, sizeof(text), "%.*s", v ? (int)strcspn(v, " ") : 0, v ? v : "");
    for (char *c = text; *c; c++)
        if (*c == ',') *c = ' ';
    if (!mux_split_parse(text, &s, m->wide + z * MUX_MAX_WINDOWS)) return;
    (void)mux_split_put(&m->splits[z], &s);
    (void)mux_split_put(&m->share->synced_splits[z], &s);
}

/* A zone line: from the primary (peer -1) or, at the primary, from a
 * client, which then goes on to every terminal. False: not a zone line. */
bool share_zone_line(struct mux *m, int peer, const char *line) {
    struct mux_share *sh = m->share;
    const char *zv = backmux_console_kv_get(line, "z");
    int z = zv ? atoi(zv) : -1;
    bool takes = !strncmp(line, "takes ", 6), kept = !strncmp(line, "kept ", 5);
    bool clear = !strncmp(line, "splits ", 7), split = !strncmp(line, "split ", 6), layout = !strncmp(line, "zlayout ", 8);
    if (!strncmp(line, "zwindow ", 8)) {
        if (z >= 0 && z < MUX_ZONES) receive_window(m, peer, z, line);
        return true;
    }
    if (!takes && !kept && !clear && !split && !layout) return false;
    if (z < 0 || z >= MUX_ZONES) return true;
    if (takes) {
        const char *pid = backmux_console_kv_get(line, "pid");
        if (peer >= 0 && pid) share_prim_takes(m, peer, atoi(pid), z);
        return true;
    }
    if (kept) {
        if (peer < 0) share_zone_kept(m, z);
        return true;
    }
    if (clear) {
        mux_split_clear(&m->splits[z]);
        mux_split_clear(&sh->synced_splits[z]);
    } else if (split) {
        split_from(m, z, backmux_console_kv_get(line, "v"));
    } else {
        const char *pr = backmux_console_kv_get(line, "print"), *nm = backmux_console_kv_get(line, "name");
        m->zone_print[z] = sh->synced_print[z] = pr ? strtoull(pr, NULL, 10) : 0;
        snprintf(m->zone_layout[z], sizeof(m->zone_layout[z]), "%.*s", nm ? (int)strcspn(nm, " ") : 0, nm ? nm : "");
        memcpy(sh->synced_layout[z], m->zone_layout[z], sizeof(m->zone_layout[z]));
    }
    if (peer >= 0) bus_send(m->bus, -1, line);
    if (z == mux_view_zone(m)) mux_relayout(m);
    m->dirty = true;
    return true;
}
