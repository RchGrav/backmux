#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/observe.h"
#if defined(__APPLE__)
#include <arpa/inet.h>
#include <libproc.h>
#include <sys/proc_info.h>
#endif

void backmux_port_list_free(struct backmux_port_list *list) {
    if (!list) {
        return;
    }
    for (size_t i = 0; i < list->count; i++) {
        free(list->items[i]);
    }
    free(list->items);
    list->incomplete_tables = false;
    list->items = NULL;
    list->count = 0;
}

struct pid_accum {
    pid_t *pids;
    size_t count;
    bool oom;
};

static int accum_pid_cb(pid_t pid, void *ctx) {
    struct pid_accum *acc = ctx;
    pid_t *next = realloc(acc->pids, (acc->count + 1) * sizeof(*next));
    if (!next) {
        acc->oom = true;
        return -1;
    }
    acc->pids = next;
    acc->pids[acc->count++] = pid;
    return 0;
}

int backmux_observe_run_pids(const struct backmux_run_record *r,
                          pid_t **pids_out,
                          size_t *count_out,
                          bool *denied) {
    *pids_out = NULL;
    *count_out = 0;
    if (denied) *denied = false;
    if (!r || r->pgid <= 1 || r->sid <= 0) {
        return 0;
    }
    struct pid_accum acc = {0};
    if (backmux_for_each_group_process(r->pgid, r->sid, accum_pid_cb, &acc, denied) != 0 && acc.oom) {
        free(acc.pids);
        return -1;
    }
    *pids_out = acc.pids;
    *count_out = acc.count;
    return 0;
}

static int port_list_add(struct backmux_port_list *list, const char *entry) {
    if (!entry || !*entry) {
        return 0;
    }
    for (size_t i = 0; i < list->count; i++) {
        if (strcmp(list->items[i], entry) == 0) {
            return 0;
        }
    }
    char **next = realloc(list->items, (list->count + 1) * sizeof(*next));
    if (!next) {
        return -1;
    }
    list->items = next;
    list->items[list->count] = strdup(entry);
    if (!list->items[list->count]) {
        return -1;
    }
    list->count++;
    return 0;
}

#if defined(__linux__)

/* A deduplicated set of the group's socket inodes. */
struct inode_accum {
    unsigned long long *items;
    size_t count;
};

static int add_inode_cb(unsigned long long inode, void *ctx) {
    struct inode_accum *set = ctx;
    if (inode == 0) {
        return 0;
    }
    for (size_t i = 0; i < set->count; i++) {
        if (set->items[i] == inode) return 0;
    }
    unsigned long long *next = realloc(set->items, (set->count + 1) * sizeof(*next));
    if (!next) {
        return -1;
    }
    set->items = next;
    set->items[set->count++] = inode;
    return 0;
}

struct socket_scan {
    struct inode_accum *set;
    bool *denied;
};

static int socket_pid_cb(pid_t pid, void *ctx) {
    struct socket_scan *scan = ctx;
    return backmux_proc_socket_inodes(pid, add_inode_cb, scan->set, scan->denied);
}

static int emit_port_cb(const char *entry, void *ctx) {
    return port_list_add(ctx, entry);
}

int backmux_observe_run_ports(const struct backmux_run_record *r,
                           struct backmux_port_list *out,
                           bool *denied) {
    out->incomplete_tables = false;
    out->items = NULL;
    out->count = 0;
    if (denied) *denied = false;
    if (!r || r->pgid <= 1 || r->sid <= 0) {
        return 0;
    }
    struct inode_accum set = {0};
    struct socket_scan scan = {.set = &set, .denied = denied};
    if (backmux_for_each_group_process(r->pgid, r->sid, socket_pid_cb, &scan, denied) != 0) {
        free(set.items);
        return -1;
    }
    if (set.count > 0) {
        int rc = backmux_scan_listening_sockets(set.items, set.count, emit_port_cb, out);
        out->incomplete_tables = rc < 0;
        if (rc > 0) {
            free(set.items);
            backmux_port_list_free(out);
            errno = ENOMEM;
            return -1;
        }
    }
    free(set.items);
    return 0;
}

#elif defined(__APPLE__)

static int scan_darwin_pid_ports(pid_t pid, struct backmux_port_list *out) {
    int fd_bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (fd_bytes <= 0) return 0;
    struct proc_fdinfo *fds = malloc((size_t)fd_bytes);
    if (!fds) return -1;
    int got = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, fd_bytes);
    if (got <= 0) {
        free(fds);
        return 0;
    }
    size_t count = (size_t)got / sizeof(*fds);
    for (size_t i = 0; i < count; i++) {
        if (fds[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
        struct socket_fdinfo si;
        int sz = proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO, &si, (int)sizeof(si));
        if (sz != (int)sizeof(si)) continue;
        if (si.psi.soi_kind != SOCKINFO_TCP) continue;
        if (si.psi.soi_proto.pri_tcp.tcpsi_state != TSI_S_LISTEN) continue;
        const struct in_sockinfo *ini = &si.psi.soi_proto.pri_tcp.tcpsi_ini;
        unsigned port = ntohs((uint16_t)ini->insi_lport);
        if (port == 0) continue;
        char addr[INET6_ADDRSTRLEN] = "";
        char entry[INET6_ADDRSTRLEN + 32];
        if (ini->insi_vflag == INI_IPV4) {
            if (!inet_ntop(AF_INET, &ini->insi_laddr.ina_46.i46a_addr4, addr, sizeof(addr))) continue;
            snprintf(entry, sizeof(entry), "tcp:%s:%u", addr, port);
        } else if (ini->insi_vflag == INI_IPV6) {
            if (!inet_ntop(AF_INET6, &ini->insi_laddr.ina_6, addr, sizeof(addr))) continue;
            snprintf(entry, sizeof(entry), "tcp:[%s]:%u", addr, port);
        } else {
            continue;
        }
        if (port_list_add(out, entry) != 0) {
            free(fds);
            return -1;
        }
    }
    free(fds);
    return 0;
}

int backmux_observe_run_ports(const struct backmux_run_record *r,
                              struct backmux_port_list *out,
                              bool *denied) {
    out->incomplete_tables = false;
    out->items = NULL;
    out->count = 0;
    if (denied) *denied = false;
    if (!r || r->pgid <= 1 || r->sid <= 0) return 0;
    int pid_bytes = proc_listpids(PROC_PGRP_ONLY, (uint32_t)r->pgid, NULL, 0);
    if (pid_bytes <= 0) return 0;
    pid_t *pids = malloc((size_t)pid_bytes);
    if (!pids) return -1;
    int got = proc_listpids(PROC_PGRP_ONLY, (uint32_t)r->pgid, pids, pid_bytes);
    if (got > 0) {
        size_t n = (size_t)got / sizeof(*pids);
        for (size_t i = 0; i < n; i++) {
            if (pids[i] <= 0) continue;
            if (scan_darwin_pid_ports(pids[i], out) != 0) {
                free(pids);
                backmux_port_list_free(out);
                errno = ENOMEM;
                return -1;
            }
        }
    }
    free(pids);
    return 0;
}

#else /* !__linux__ && !__APPLE__ */

int backmux_observe_run_ports(const struct backmux_run_record *r, struct backmux_port_list *out, bool *denied) {
    (void)r;
    out->incomplete_tables = false;
    out->items = NULL;
    out->count = 0;
    if (denied) *denied = false;
    return 0;
}

#endif

void backmux_observe_run_ports_column(const struct backmux_run_record *r, char *out, size_t n) {
    out[0] = '\0';
    struct backmux_port_list ports = {0};
    if (backmux_observe_run_ports(r, &ports, NULL) == 0) {
        size_t used = 0;
        for (size_t i = 0; i < ports.count; i++) {
            const char *sep = used ? ", " : "";
            int wrote = snprintf(out + used, n - used, "%s%s", sep, ports.items[i]);
            if (wrote < 0 || (size_t)wrote >= n - used) {
                break;
            }
            used += (size_t)wrote;
        }
    }
    backmux_port_list_free(&ports);
}
