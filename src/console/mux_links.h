#pragma once
/* console/mux_links.h - the processes of linked machines in the terminal
 * (mux_links.c; the link itself is runtime/linked_machines.c). */
#include "mux.h"
#include "link_lists.h"

#define MUX_LINK_COMMAND_MAX LINK_COMMAND_MAX

/* A process record of a linked machine, as its link lists it. */
struct mux_link_row {
    char id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1], machine[ALIAS_MAX_LEN + 1];
    uint64_t recording_bytes; /* UINT64_MAX for older peers */
    char agent[AGENT_NAME_MAX];
    char command[MUX_LINK_COMMAND_MAX];
    int kind; /* PK_TTY (a running terminal), PK_SCROLL (running, no terminal), PK_ENDED */
    bool saved, acp;
};
/* The process records of the machines this one links, from
 * <store>/links/NAME.list: the rows into *out (free it), and their count. */
size_t mux_links_rows(const struct mux *m, struct mux_link_row **out);
/* The linked machine whose list holds id as a running terminal: its name,
 * and the process's name. False when no list holds it. */
bool mux_links_find(const struct mux *m, const char *id, char *machine, size_t mn, char *name, size_t nn);
/* A pane for process id on machine. Its console runs through backmux remote
 * _console: the machine's command, with backmux remote serve --console
 * there. NULL, with a notice, when it cannot be opened. */
struct pane *mux_links_open(struct mux *m, const char *machine, const char *id, const char *name);
/* Record Manager pulls prefer visible free homes. CLI opens use the
 * normal new-process placement rules. */
bool mux_links_attach(struct mux *m, const char *machine, const char *id, const char *name, bool pull, struct pane *replace);
bool mux_links_attach_at(struct mux *m, const char *machine, const char *id, const char *name, bool pull, struct pane *replace, int target_slot);
/* An attach waiting for its stream (mux_link_wait.c): p, from
 * mux_links_open, stays off the map until the stream's first bytes come,
 * then checks for space again. False when too many wait.
 * tick looks at the streams; due is how long until the next look, -1 with
 * none waiting; drop lets go of them all. */
bool mux_link_wait(struct mux *m, struct pane *p, bool pull, struct pane *replace);
bool mux_link_wait_at(struct mux *m, struct pane *p, bool pull, struct pane *replace, int target_slot);
struct pane *mux_link_waiting(const struct mux *m, const char *id); /* its pane, or NULL */
void mux_link_wait_tick(struct mux *m);
int mux_link_wait_poll_fds(const struct mux *m, struct pollfd *pfds, int cap);
int64_t mux_link_wait_due(const struct mux *m);
void mux_link_wait_drop(struct mux *m);
/* The style of a machine's name (section 11, rule 6): white on the
 * machine's color, which its place in the list of remote machines picks. */
struct comp_style mux_links_style(const char *machine);
/* backmux ARGS in a session of its own, not a child of this terminal: its
 * standard input, output and error are in, out and err (-1: /dev/null).
 * 0, or -1 when it did not start. */
int mux_links_spawn(char *const args[], int in, int out, int err);
/* backmux ARGS apart from the terminal, its output kept in
 * <store>/links/MACHINE.said; said: that output's last line, without
 * "backmux: " ("" for none). */
bool mux_links_run_apart(const struct mux *m, char *const args[], const char *machine);
void mux_links_said(const struct mux *m, const char *machine, char *out, size_t n);
/* The panes of a machine renamed here (backmux remote rename) take its new
 * name; it looks once a second. */
void mux_links_follow(struct mux *m);
/* "name@machine" for a linked machine's process, else name. */
void mux_links_label(const char *name, const char *machine, char *out, size_t n);
/* The pane's process ID when its record is on this machine; NULL for no
 * pane or a linked machine's process. Why: a command run here (manager
 * launch beside the active pane) finds no record for another machine's. */
static inline const char *mux_links_local_id(const struct pane *p) {
    return p && !p->machine[0] ? p->id : NULL;
}
/* The pane's process as a command's target: its ID, or ID@machine for a
 * linked machine's process, so the command runs on that machine
 * (runtime/remote_forward.c). */
static inline void mux_links_target(const struct pane *p, char *out, size_t n) {
    if (p->machine[0]) snprintf(out, n, "%s@%s", p->id, p->machine);
    else snprintf(out, n, "%s", p->id);
}
/* Starts the link to each linked machine. A link holds a lock: one that
 * runs already is not started twice. */
void mux_links_start(const struct mux *m);
/* The machine that holds the console of this machine's process id
 * (backmux remote serve --console runs for it): that machine's name and the
 * address it connected from ("-" when unknown), and whether the stream is
 * down and the process waits for it to reconnect (waiting may be NULL).
 * False when none holds it. */
bool mux_links_held(const struct mux *m, const char *id, char *machine, size_t mn, char *addr, size_t an, bool *waiting);
/* Process id leaves place slot because another machine holds it now: the
 * place is kept, so the process returns there when that machine lets go at
 * the end of the grace period (docs/linked-workspaces.md, section 9, rule
 * 6). Nothing is kept when no other machine holds it. */
void mux_links_note_place(const struct mux *m, const char *id, int slot, const char *name);
/* The place kept for id, taken: false when there is none. */
bool mux_links_take_place(const struct mux *m, const char *id, int *slot, char *name, size_t nn);
/* Whether the stream of another machine's process id is down and its
 * relay connects again (runtime/linked_relay.c). Read at most once a
 * second for each pane. */
bool mux_links_reconnecting(const struct mux *m, const char *id);
