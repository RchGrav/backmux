#pragma once
/* console/mux_share_int.h - what mux_share.c, mux_share_map.c and
 * mux_share_hold.c and mux_share_zone.c share: the state of the machine's map here, its changes,
 * and the handshake that moves a pane's connection between workspaces
 * (mux_share.h). */
#include "mux.h"
#include "bus.h"
#include <ctype.h>
#include <limits.h>

#define SELF (-2)
#define NOBODY (-1)
#define HOLDS (2 * MUX_MAX_PANES)
#define APPLIED_MAX (BUS_MAX_PEERS + 1)
#define PENDING_MAX 32

struct hold {
    char id[ID_STR_LEN];
    int by;     /* the peer with its connection, SELF, or NOBODY */
    int wanted; /* the peer waiting to connect, SELF, or NOBODY */
};

struct applied {
    int pid;
    long long req;
};

struct pending {
    long long req;
    char *line;
};

struct mux_share {
    char synced[MUX_SLOTS][ID_STR_LEN]; /* the map as last agreed with the primary */
    bool synced_wide[MUX_WINDOWS];
    bool joined;             /* the primary's map is here */
    bool was_joined;         /* it was before: a join after a handover keeps this workspace's zone */
    int64_t zones_checked;   /* the primary's last check that each zone's workspace still runs */
    bool alone;              /* no zone was free: the bus closes at the next pass, outside its own callbacks */
    struct pane *mine[MUX_MAX_PANES]; /* panes opened here before the primary's map came */
    int mine_at[MUX_MAX_PANES], nmine;
    int zone_pid[MUX_ZONES]; /* who shows each zone, 0 nobody */
    int sent_zone;           /* the zone last said to be shown here, -1 none */
    int taking;              /* the zone asked for from another workspace, -1 none (mux_share_zone.c) */
    int last_vx, last_vy;    /* the view before a move into a zone another shows */
    short synced_colw[MUX_ZONES][MUX_ZONE], synced_roww[MUX_ZONES][MUX_ZONE]; /* each zone's sizes, as last agreed */
    char synced_layout[MUX_ZONES][BACKMUX_AT_MACHINE_MAX];                  /* and its layout */
    uint64_t synced_print[MUX_ZONES];
    char held[MUX_MAX_PANES][ID_STR_LEN]; /* connections last said to be held here */
    int nheld;
    char wanting[MUX_MAX_PANES][ID_STR_LEN]; /* wants sent, not yet taken */
    int nwanting;
    struct hold holds[HOLDS]; /* the primary's: who has each pane's connection */
    int peer_pid[BUS_MAX_PEERS];
    /* changes (mux_share_map.c) */
    long long seq;                  /* the last change of the map, as the primary numbers them */
    long long place_seq[MUX_SLOTS]; /* the change that last changed each place */
    int place_by[MUX_SLOTS];        /* the process ID of the workspace that made it */
    struct applied applied[APPLIED_MAX]; /* the last request applied from each workspace */
    long long req;                  /* this workspace's last request */
    struct pending pending[PENDING_MAX]; /* requests sent and not answered, oldest first */
    int npending;
};

static inline int zone_of(int s) { return mux_slot_rank(s) / 36; }
static inline bool connected(const struct pane *p) { return p && p->rfd >= 0; }
static inline bool primary(const struct mux *m) { return bus_role(m->bus) == BUS_PRIMARY; }

/* mux_share.c */
struct pane *share_find_id(const struct mux *m, const char *id, int *at);
bool share_in_list(char (*l)[ID_STR_LEN], int n, const char *id);
void share_list_add(char (*l)[ID_STR_LEN], int *n, const char *id);
void share_list_drop(char (*l)[ID_STR_LEN], int *n, const char *id);
void share_say(struct mux *m, int peer, const char *fmt, ...);
void share_settle(struct mux *m); /* after a change from another workspace */

/* mux_share_map.c: changes to the map */
void share_drop_pane(struct mux *m, struct pane *p); /* off the map: nothing here points at it */
void share_send_changes(struct mux *m);              /* the places changed here, as one set line */
void share_send_map(struct mux *m, int peer);        /* the whole map, to a new workspace */
void share_prim_set(struct mux *m, int peer, const char *line);
void share_on_set(struct mux *m, const char *line);
void share_on_refused(struct mux *m, const char *line);
void share_answered(struct mux_share *sh, long long req); /* requests up to req need no resending */
void share_send_again(struct mux *m);                     /* after a handover: the unanswered requests */
void share_took_over(struct mux *m);                      /* this workspace became the primary */

/* mux_share_hold.c: connections, and the primary's records of who holds
 * each pane's connection and who shows each zone. who is a client peer,
 * SELF (this workspace, the primary), or NOBODY. */
void share_on_release(struct mux *m, const char *id); /* let go of id's connection */
void share_on_take(struct mux *m, const char *id);    /* connect to id */
void share_say_held(struct mux *m, const char *id, bool held);
void share_prim_hold(struct mux *m, int who, const char *id, bool held);
void share_prim_want(struct mux *m, int who, const char *id);
void share_prim_shows(struct mux *m, int who, int pid, int z);
void share_prim_check(struct mux *m);                   /* removes the panes of processes that ended */
void share_prim_attached(struct mux *m, const char *id); /* a plain attach took id's process */
void share_prim_return(struct mux *m, const char *id);   /* another machine let go of id at the end of the grace period */
/* mux_share_zone.c: taking a zone another workspace shows; each zone's
 * sizes and layout, the same in every workspace */
bool share_workspace_ended(int pid); /* mux_share.c */
void share_zone_agreed(struct mux *m);
void share_zone_send_all(struct mux *m, int peer);
void share_zone_send_changes(struct mux *m);
void share_zone_follow(struct mux *m);
void share_zone_kept(struct mux *m, int z);
void share_prim_takes(struct mux *m, int who, int pid, int z);
bool share_zone_line(struct mux *m, int peer, const char *line);
/* A pane on the map with no connection here (mux_share_map.c). */
struct pane *share_unheld_pane(const char *id, const char *name);
