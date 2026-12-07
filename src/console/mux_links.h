#pragma once
/* console/mux_links.h - the processes of linked machines in the workspace
 * (mux_links.c; the link itself is runtime/linked_machines.c). */
#include "mux.h"

#define MUX_LINK_COMMAND_MAX 256

/* A running terminal on a linked machine, as its link lists it. */
struct mux_link_row {
    char id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1], machine[ALIAS_MAX_LEN + 1];
    char command[MUX_LINK_COMMAND_MAX];
};
/* The running terminals of the machines this one links, from
 * <store>/links/NAME.list: the rows into *out (free it), and their count. */
size_t mux_links_rows(const struct mux *m, struct mux_link_row **out);
/* The linked machine whose list holds id: its name, and the process's
 * name. False when no list holds it. */
bool mux_links_find(const struct mux *m, const char *id, char *machine, size_t mn, char *name, size_t nn);
/* A pane for process id on machine. Its console runs through backmux remote
 * _console: the machine's command, with backmux remote serve --console
 * there. NULL, with a notice, when it cannot be opened. */
struct pane *mux_links_open(struct mux *m, const char *machine, const char *id, const char *name);
/* Attaches it as the Record Manager attaches a running terminal here: in
 * the active pane's place, or its pane comes there when it has one. False
 * with a notice. */
bool mux_links_attach(struct mux *m, const char *machine, const char *id, const char *name);
/* Starts the link to each linked machine. A link holds a lock: one that
 * runs already is not started twice. */
void mux_links_start(const struct mux *m);
/* The machine that holds the console of this machine's process id
 * (backmux remote serve --console runs for it): that machine's name and the
 * address it connected from ("-" when unknown). False when none holds it. */
bool mux_links_held(const struct mux *m, const char *id, char *machine, size_t mn, char *addr, size_t an);
