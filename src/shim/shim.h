#pragma once
/* shim/shim.h - the program backmux copies to a remote machine to run one
 * process there for a relay on the machine that started it. The protocol
 * and the spool log's records are in backmux/link.h.
 *
 * One shim program has two parts. The link (main.c) is what the
 * connection starts: it relays the connection's bytes to the holder and
 * back, and starts the holder when there is none. The holder (holder.c)
 * runs the process on a terminal, records it, and keeps its spool log in
 * the process's folder, ~/.cache/backmux/remote/spool/<ID>; it outlives a
 * lost connection, and leaves once the process ended and the relay has
 * every byte of the log. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/link.h"

/* What the relay asks for when it starts the process (SHIM_HELLO). */
struct shim_start {
    uint64_t session; /* of the relay that started it */
    bool lost;        /* the folder held a run whose holder was gone: the link cleared it */
    unsigned short cols, rows;
    uint64_t not_before_ns;
    int envc, argc;
    char **env, **argv; /* point into the hello frame's copy */
};

/* The spool log (spool.c): records appended to segment files named
 * log.<offset of their first byte, in 16 hex digits> in the process's
 * folder, the current directory. A segment holds whole records; one that
 * has every byte acknowledged is deleted. */
struct spool {
    uint64_t start, end; /* the first byte still kept; where the next record goes */
    int fd;              /* the segment being written */
    uint64_t *segs;      /* the first offset of each segment kept, in order */
    size_t nsegs, cap;
};
int spool_open(struct spool *s);
int spool_append(struct spool *s, unsigned char type, const void *head, size_t hn, const void *body, size_t bn);
/* Bytes from at, up to cap and within one segment: their count, 0 at the
 * end, -1 when they are gone. */
ssize_t spool_read(const struct spool *s, uint64_t at, void *buf, size_t cap);
/* Every byte before upto is applied there: deletes the segments it covers. */
void spool_ack(struct spool *s, uint64_t upto);

/* The format-5 recording in spool mode (th5.c), sent through the spool
 * log: its header once, its tail's new bytes, each chunk that closed (then
 * its file is deleted), and its end. */
struct th5_spool {
    const char *path;
    bool head_sent;
    uint64_t tail_start, tail_sent;
};
void th5_spool_collect(struct th5_spool *t, struct spool *log, bool finished);

/* Multiplexed loopback TCP tunnel (tunnel.c). */
#define SHIM_TUNNEL_MAX 32

struct shim_tcp_chan {
    uint32_t id;
    int fd;
    bool connecting;
    bool peer_closed; /* remote sent SHIM_TCP_CLOSE; flush obuf before closing */
    unsigned char *obuf;
    size_t olen, ocap, ooff;
};

struct shim_tunnel {
    struct shim_tcp_chan chans[SHIM_TUNNEL_MAX];
};

void shim_tunnel_init(struct shim_tunnel *t);
void shim_tunnel_close_all(struct shim_tunnel *t);
void shim_tunnel_frame(struct shim_tunnel *t, struct remote_link *link, const struct remote_frame *f);
int shim_tunnel_poll_fill(const struct shim_tunnel *t, struct pollfd *p, int *map, int max_fds, bool allow_read);
void shim_tunnel_poll_handle(struct shim_tunnel *t, struct remote_link *link, const struct pollfd *p, const int *map,
                             int nfds);
/* Finds a loopback TCP listening port (>= 1024) owned by a process in
 * child_pgid (Linux /proc). Returns 0 when none is found or unsupported. */
uint16_t shim_tunnel_find_listen_port(pid_t child_pgid);

/* The holder (holder.c): never returns. ready gets one byte once the
 * holder listens on "sock" in the current directory. */
_Noreturn void shim_holder_run(const struct shim_start *start, int ready);
