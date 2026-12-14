#pragma once
/* console/mux_share.h - one map for every terminal on the machine
 * (docs/linked-workspaces.md, sections 5 and 6), kept over the bus (bus.h).
 *
 * The primary's map is the map. Each terminal sends the places that
 * changed on its own map since the last agreed one; the primary applies
 * them in the order they arrive and sends them to every terminal, the
 * sender included, so every copy ends with the same map. A pane on the map
 * whose zone this terminal does not hold has no connection here. A
 * terminal connects to the panes of the zone it shows; the primary has the
 * terminal that holds such a pane let go of it first, then tells the other
 * to connect (want, release, take), so one process is in one terminal. */
#include <stdbool.h>

struct mux;

/* Opens the bus for m and joins the machine's map. Without a bus, m keeps
 * its own map, as before. */
void mux_share_open(struct mux *m);
void mux_share_close(struct mux *m);
/* Once per pass of the loop: sends what changed here, and connects to or
 * lets go of panes as the zones they are in require. */
void mux_share_sync(struct mux *m);
/* The panes this terminal answers for: those connected here and those in
 * the zone it shows. Without a shared map, every pane on its map. The bar,
 * the name bars, exiting with no pane, and handing back to a plain attach
 * with one pane count these; the 96-pane limit counts the whole map. */
int mux_pane_here(const struct mux *m);
/* Whether a terminal with no pane here stays open: it shows a zone of a
 * shared map that still holds panes (an empty zone it went to, or one whose
 * last pane another terminal took). Why: going to a zone starts no pane. */
bool mux_share_keeps_open(const struct mux *m);
/* A plain attach takes its last pane back: the pane leaves the map, and
 * the other terminals hear of it before this one exits. */
void mux_share_hand_back(struct mux *m, struct pane *p);
void mux_remember_window(struct mux *m);
/* A different terminal's local PID, or zero for this terminal or no owner. */
int mux_share_zone_owner(const struct mux *m, int z);
bool mux_share_zone_taken(const struct mux *m, int z);
bool mux_share_zone_confirmed(const struct mux *m, int z);
/* This terminal is the machine's first: it holds the bus, and its map
 * holds only its own pane. A terminal that joins another, or could not
 * (another version holds the bus), is not. With FIFO consoles there is no
 * bus: then it is first when no other terminal runs. */
bool mux_share_first(const struct mux *m);
/* Broadcasts a bus line (e.g. approval_done) to all terminals on the bus. */
void mux_share_broadcast(struct mux *m, const char *line);
