#include "mux.h"
#include "bus.h"
#include "mux_share.h"
#include "mux_share_int.h"

/* console/mux_share_zone.c - zones over the bus (mux_share.h): a move into
 * a zone that another workspace shows takes it, and the two workspaces
 * swap zones; and each zone's sizes and layout, the same in every
 * workspace (docs/linked-workspaces.md, section 5, rule 5). Lines on the bus:
 *
 *   takes z=ZONE pid=PID               PID shows ZONE now; the workspace that
 *                                      showed it gets PID's zone (to the primary)
 *   kept z=ZONE                        no zone for the workspace that shows ZONE:
 *                                      it keeps it (from the primary, to the taker)
 *   sizes z=ZONE c=W,W,W,W,W,W r=...   the zone's column and row weights
 *   zlayout z=ZONE print=N name=NAME   the layout last loaded or saved in ZONE */

static bool sizes_same(const struct mux *m, const struct mux_share *sh, int z) {
    return !memcmp(m->colw[z], sh->synced_colw[z], sizeof(m->colw[z])) &&
           !memcmp(m->roww[z], sh->synced_roww[z], sizeof(m->roww[z]));
}

static void say_sizes(struct mux *m, int peer, int z) {
    const short *c = m->colw[z], *r = m->roww[z];
    share_say(m, peer, "sizes z=%d c=%d,%d,%d,%d,%d,%d r=%d,%d,%d,%d,%d,%d", z, c[0], c[1], c[2], c[3], c[4], c[5], r[0],
              r[1], r[2], r[3], r[4], r[5]);
}

static void say_layout(struct mux *m, int peer, int z) {
    share_say(m, peer, "zlayout z=%d print=%llu name=%s", z, (unsigned long long)m->zone_print[z], m->zone_layout[z]);
}

/* What was last agreed is what this workspace has now: after it joins or
 * takes over, it sends only what changes here later. */
void share_zone_agreed(struct mux *m) {
    struct mux_share *sh = m->share;
    memcpy(sh->synced_colw, m->colw, sizeof(sh->synced_colw));
    memcpy(sh->synced_roww, m->roww, sizeof(sh->synced_roww));
    memcpy(sh->synced_layout, m->zone_layout, sizeof(sh->synced_layout));
    memcpy(sh->synced_print, m->zone_print, sizeof(sh->synced_print));
}

void share_zone_send_all(struct mux *m, int peer) {
    for (int z = 0; z < MUX_ZONES; z++) say_sizes(m, peer, z), say_layout(m, peer, z);
}

/* The sizes and layouts changed here since they were last agreed. */
void share_zone_send_changes(struct mux *m) {
    struct mux_share *sh = m->share;
    for (int z = 0; z < MUX_ZONES; z++) {
        if (!sizes_same(m, sh, z)) {
            memcpy(sh->synced_colw[z], m->colw[z], sizeof(m->colw[z]));
            memcpy(sh->synced_roww[z], m->roww[z], sizeof(m->roww[z]));
            say_sizes(m, -1, z);
        }
        if (strcmp(m->zone_layout[z], sh->synced_layout[z]) || m->zone_print[z] != sh->synced_print[z]) {
            memcpy(sh->synced_layout[z], m->zone_layout[z], sizeof(m->zone_layout[z]));
            sh->synced_print[z] = m->zone_print[z];
            say_layout(m, -1, z);
        }
    }
}

/* The primary: PID moved into zone z. A zone shown by another workspace
 * goes to PID, and that workspace gets PID's zone, or else a zone that no
 * workspace shows. */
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

/* No zone for the workspace that shows z: this one goes back. */
void share_zone_kept(struct mux *m, int z) {
    struct mux_share *sh = m->share;
    if (sh->taking != z) return;
    sh->taking = -1;
    mux_notice(m, "zone %d is shown in another workspace, and no zone is free for it", z + 1);
    m->vx = sh->last_vx, m->vy = sh->last_vy;
    m->active = NULL;
    mux_settle(m);
}

/* The zone in view, as the primary has it. A move into a zone another
 * workspace shows asks for it; the primary's answer gives it, and this
 * workspace connects to its panes. When another workspace took the zone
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
            if (primary(m)) share_prim_takes(m, SELF, me, z);
            else share_say(m, -1, "takes z=%d pid=%d", z, me);
        }
        return;
    }
    int to = -1; /* taken from this workspace: the zone the primary gave it */
    for (int i = 0; i < MUX_ZONES; i++)
        if (sh->zone_pid[i] == me) to = i;
    m->active = NULL; /* a pane in the zone left: settle would follow it back */
    if (to >= 0) {
        mux_notice(m, "another workspace took zone %d: this one shows zone %d", z + 1, to + 1);
        sh->sent_zone = to, sh->nwanting = 0;
        mux_go_zone(m, to);
        mux_settle(m);
    } else {
        mux_notice(m, "zone %d is shown in another workspace", z + 1);
        m->vx = sh->last_vx, m->vy = sh->last_vy;
        mux_settle(m);
    }
    sh->last_vx = m->vx, sh->last_vy = m->vy;
}

static void sizes_from(const char *v, short *w) {
    int n[MUX_ZONE] = {0};
    if (v && sscanf(v, "%d,%d,%d,%d,%d,%d", &n[0], &n[1], &n[2], &n[3], &n[4], &n[5]) == MUX_ZONE)
        for (int i = 0; i < MUX_ZONE; i++) w[i] = (short)n[i];
}

/* A zone line: from the primary (peer -1) or, at the primary, from a
 * client, which then goes on to every workspace. False: not a zone line. */
bool share_zone_line(struct mux *m, int peer, const char *line) {
    struct mux_share *sh = m->share;
    const char *zv = backmux_console_kv_get(line, "z");
    int z = zv ? atoi(zv) : -1;
    bool takes = !strncmp(line, "takes ", 6), kept = !strncmp(line, "kept ", 5);
    bool sizes = !strncmp(line, "sizes ", 6), layout = !strncmp(line, "zlayout ", 8);
    if (!takes && !kept && !sizes && !layout) return false;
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
    if (sizes) {
        sizes_from(backmux_console_kv_get(line, "c"), m->colw[z]);
        sizes_from(backmux_console_kv_get(line, "r"), m->roww[z]);
        memcpy(sh->synced_colw[z], m->colw[z], sizeof(m->colw[z]));
        memcpy(sh->synced_roww[z], m->roww[z], sizeof(m->roww[z]));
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
