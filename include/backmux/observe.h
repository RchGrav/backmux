#pragma once
#ifndef BACKMUX_OBSERVE_H
#define BACKMUX_OBSERVE_H

#include "backmux/config.h"
#include "backmux/types.h"

/* Observe managed process groups through the platform interfaces. The port
 * inventory used by backmux ports and the PORTS column requires Linux. */

/* A growable list of formatted listening endpoints, e.g. "127.0.0.1:8080/tcp". */
struct backmux_port_list {
    bool incomplete_tables;
    char **items;
    size_t count;
};
void backmux_port_list_free(struct backmux_port_list *list);

/* Collect the non-zombie pids that belong to the process's process group
 * (matching both pgid and sid). The caller frees *pids_out. The platform sets
 * *denied when it encounters process details it cannot read. */
int backmux_observe_run_pids(const struct backmux_run_record *r,
                          pid_t **pids_out,
                          size_t *count_out,
                          bool *denied);

/* Collect the listening sockets held by the process's process group: tcp/tcp6 in
 * the LISTEN state and bound udp/udp6. Caller frees the list. *denied is set
 * true when the pids' fd tables could not be read (another user's process). */
int backmux_observe_run_ports(const struct backmux_run_record *r,
                           struct backmux_port_list *out,
                           bool *denied);

/* The PORTS-column projection of backmux_observe_run_ports: the same endpoints
 * joined with ", " (empty string when none, or when denied). */
void backmux_observe_run_ports_column(const struct backmux_run_record *r, char *out, size_t n);

#endif /* BACKMUX_OBSERVE_H */
