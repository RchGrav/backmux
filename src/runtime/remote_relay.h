#pragma once
/* runtime/remote_relay.h - the relay's state, shared by its connection
 * (remote_relay.c) and its local clients (remote_clients.c). */
#include "backmux/remote.h"
#include "remote_internal.h"

#define RELAY_CLIENTS 32
#define RELAY_HELD (64u * 1024u) /* what a client may send while there is no connection */
#define RELAY_HOLD_MS 5000        /* how long a request waits for a lost connection to come back */

enum client_kind { CL_SNIFF, CL_CONTROL, CL_ATTACH, CL_RAW };

/* A connection to the console socket here: carried on a channel while the
 * remote process is reachable. An attach client's magic and latest size are
 * kept, so a new connection after a lost one starts it again, and the
 * remote broker repaints its screen. */
struct relay_client {
    int fd; /* -1: free */
    int64_t since; /* when it connected */
    uint32_t ch; /* its channel; 0: none open */
    enum client_kind kind;
    unsigned char head[8];
    size_t hlen;
    /* an attach client's frames, read as they pass: type, be16 length */
    unsigned char fh[3];
    size_t fhn, fleft;
    unsigned char rz[4];
    size_t rzn;
    unsigned char resize[7]; /* the latest resize frame */
    bool has_resize;
    unsigned char *held; /* sent while there was no connection: a control request */
    size_t heldn;
    unsigned char *out; /* to the client */
    size_t outn;
};

struct relay {
    const struct remote_launch *launch;
    int listener, fifo_writer;
    struct transport t;
    struct remote_link link;
    bool transport_up, linked, live; /* started; banner seen; remote process reachable */
    bool started, exited, done, ending, failed;
    int status;
    char remote_id[ID_STR_LEN];
    struct mirror_in mirror;
    char pre[2048], err[1024];
    size_t pren, errn;
    int64_t connect_at, heard_at, ping_at, retry_at;
    int retries;
    struct relay_client c[RELAY_CLIENTS];
    uint32_t next_ch;
};

int64_t relay_now(void);
void clients_init(struct relay *r);
void clients_accept(struct relay *r);
/* Reads each client that has bytes; returns nothing, closes what ended. */
void clients_pump(struct relay *r, const struct pollfd *p, const int *idx);
int clients_poll(struct relay *r, struct pollfd *p, int *idx, bool room);
/* The connection is up: a channel for each client. Down: no channels. */
void clients_link_up(struct relay *r);
void clients_link_down(struct relay *r);
void clients_data(struct relay *r, uint32_t ch, const unsigned char *p, size_t n);
void clients_closed(struct relay *r, uint32_t ch);
/* Text to every attach client's screen. */
void clients_say(struct relay *r, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
/* Requests that have waited too long for a lost connection are answered
 * with an error. */
void clients_expire(struct relay *r, int64_t now);
/* The process is over here: control clients are told, every client let go. */
void clients_finish(struct relay *r, const char *why);
