#pragma once
/* console/mux_share_int.h - what mux_share.c and mux_share_hold.c share:
 * the state of the machine's map here, and the handshake that moves a
 * pane's connection between workspaces (mux_share.h). */
#include "mux.h"
#include "bus.h"

#define SELF (-2)
#define NOBODY (-1)
#define HOLDS (2 * MUX_MAX_PANES)

struct hold {
    char id[ID_STR_LEN];
    int by;     /* the peer with its connection, SELF, or NOBODY */
    int wanted; /* the peer waiting to connect, SELF, or NOBODY */
};

struct mux_share {
    char synced[MUX_SLOTS][ID_STR_LEN]; /* the map as last agreed with the primary */
    bool synced_wide[MUX_WINDOWS];
    bool joined;             /* the primary's map is here */
    bool alone;              /* no zone was free: the bus closes at the next pass, outside its own callbacks */
    struct pane *mine[MUX_MAX_PANES]; /* panes opened here before the primary's map came */
    int mine_at[MUX_MAX_PANES], nmine;
    int zone_pid[MUX_ZONES]; /* who shows each zone, 0 nobody */
    int sent_zone;           /* the zone last said to be shown here, -1 none */
    int last_vx, last_vy;    /* the view before a move into a zone another shows */
    char held[MUX_MAX_PANES][ID_STR_LEN]; /* connections last said to be held here */
    int nheld;
    char wanting[MUX_MAX_PANES][ID_STR_LEN]; /* wants sent, not yet taken */
    int nwanting;
    struct hold holds[HOLDS]; /* the primary's: who has each pane's connection */
    int peer_pid[BUS_MAX_PEERS];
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

/* mux_share_hold.c: connections, and the primary's records of who holds
 * each pane's connection and who shows each zone. who is a client peer,
 * SELF (this workspace, the primary), or NOBODY. */
void share_on_release(struct mux *m, const char *id); /* let go of id's connection */
void share_on_take(struct mux *m, const char *id);    /* connect to id */
void share_say_held(struct mux *m, const char *id, bool held);
void share_prim_hold(struct mux *m, int who, const char *id, bool held);
void share_prim_want(struct mux *m, int who, const char *id);
void share_prim_shows(struct mux *m, int who, int pid, int z);
