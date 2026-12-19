#pragma once
/* console/bus.h - the machine's bus (docs/linked-workspaces.md, section 4).
 *
 * One unix socket per store, in <store>/bus/, held by the primary: the
 * first copy to take the bus lock. The lock is held for as long as the
 * primary runs, so a socket whose lock is held belongs to a running
 * primary, and one whose lock is free is left from a crash. Other copies
 * connect as clients. The primary sends them the list of copies in the
 * order they started; when the primary exits, each copy waits a time set
 * by its place in that order and then tries the lock, so the copy that has
 * run longest becomes the primary.
 *
 * Messages are lines of text, shorter than BUS_LINE_MAX. The bus keeps
 * the list of copies itself; every other line goes to its owner.
 *
 * A client's hello gives BUS_VERSION, the version of those lines. The
 * primary answers a client of another version (or none: one built before
 * the version was sent) with "version N", its own, and sends it nothing
 * else: that client is not in the list of copies, and its lines are not
 * read. Change BUS_VERSION when a line's meaning changes. */
#include <poll.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

#define BUS_MAX_PEERS 32
#define BUS_LINE_MAX 16384
#define BUS_POLL_FDS (2 + BUS_MAX_PEERS)
#define BUS_VERSION 5

struct backmux_store;
struct bus;

enum bus_role { BUS_CLIENT, BUS_PRIMARY, BUS_WAITING };

struct bus_events {
    void *ctx;
    /* A line from client peer (primary), or from the primary (peer -1). */
    void (*line)(void *ctx, int peer, const char *line);
    /* This copy became the primary, a client, or lost the primary. */
    void (*role)(void *ctx, enum bus_role role);
    /* Primary only: client peer joined or left. */
    void (*peer)(void *ctx, int peer, bool joined);
};

/* NULL when the store has no bus: the FIFO transport is in use, or the
 * folder or socket cannot be made. ev is copied. */
struct bus *bus_open(const struct backmux_store *store, const struct bus_events *ev);
void bus_close(struct bus *b);
enum bus_role bus_role(const struct bus *b);
/* Primary: the process ID that client peer gave in its hello, or 0. */
int bus_peer_pid(const struct bus *b, int peer);
/* Fills at most max poll entries; returns how many. */
int bus_poll_fds(struct bus *b, struct pollfd *pfds, int max);
/* After poll: reads, accepts, and runs the succession's timers. */
void bus_poll_done(struct bus *b, const struct pollfd *pfds, int n, int64_t now_ms);
/* Apply messages already available from the primary before a request
 * received through another channel reads the shared map. */
void bus_receive_pending(struct bus *b);
/* Milliseconds until the bus needs bus_poll_done without input, or -1. */
int64_t bus_due_in(const struct bus *b, int64_t now_ms);
/* One line to the primary from a copy that is not on the bus: it connects,
 * sends the line, and closes. Nothing happens when no primary runs. */
void bus_tell(const struct backmux_store *store, const char *line);
/* One control request sends one notice. Keep the start and destination
 * when a drag includes many intermediate positions. */
struct bus_mouse {
    char points[8][48];
    size_t count;
};
void bus_mouse_add(struct bus_mouse *mouse, const char *action, int x, int y);
/* NULL mouse means a screenshot. No input goes through this channel. */
void bus_activity(const struct backmux_store *store, const char *id, const struct bus_mouse *mouse, int fifo_pid);
/* A console without the bus can still receive activity from its attached
 * brokers. Fixed-size messages fit the POSIX minimum atomic write size. */
#define BUS_ACTIVITY_SIZE 448
int bus_activity_open(const struct backmux_store *store, int *guard);
void bus_activity_close(const struct backmux_store *store, int fd, int guard);
void bus_activity_fifo(const struct backmux_store *store, int pid, const char notice[BUS_ACTIVITY_SIZE]);
/* Primary: to client peer, or to every client with peer -1. Client: to the
 * primary (peer is ignored). The line must not hold a newline. */
void bus_send(struct bus *b, int peer, const char *line);
