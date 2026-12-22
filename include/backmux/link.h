#pragma once
#ifndef BACKMUX_LINK_H
#define BACKMUX_LINK_H
/* backmux/link.h - the connection between backmux and a remote machine
 * (src/link). Both ends build it: this machine (src/runtime) and the shim
 * that backmux copies to the machine (src/shim). It depends on core alone.
 *
 * Frames: a type byte, a channel (u32, big-endian), a length (u32,
 * big-endian), and the payload. */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define REMOTE_FRAME_HEAD 9
#define REMOTE_FRAME_MAX (1u << 20)

/* One end of a connection: frames out are queued and written without
 * blocking; bytes in are kept until a whole frame is there. */
struct remote_link {
    int in, out;
    unsigned char *ibuf, *obuf;
    size_t ilen, icap, olen, ocap, ooff;
    size_t taken; /* the frame remote_link_next handed out last: dropped at its next call */
    bool closed;  /* the connection ended, or a frame could not be read */
};
struct remote_frame {
    unsigned char type;
    uint32_t channel;
    const unsigned char *payload;
    uint32_t len;
};
void remote_link_init(struct remote_link *l, int in, int out);
void remote_link_free(struct remote_link *l);
/* Queue a frame; the payload is head then body (either may be empty). */
int remote_link_send(struct remote_link *l, unsigned char type, uint32_t channel, const void *head, size_t hn,
                     const void *body, size_t bn);
/* Bytes queued and not yet written. */
size_t remote_link_queued(const struct remote_link *l);
/* Write what is queued, as far as the connection takes it now. -1 when it is gone. */
int remote_link_flush(struct remote_link *l);
/* Read what has arrived; sets closed at the end of the connection. */
void remote_link_read(struct remote_link *l);
/* The next whole frame, valid until the next call; false when none is there. */
bool remote_link_next(struct remote_link *l, struct remote_frame *f);

void remote_put_u64(unsigned char *p, uint64_t v);
uint64_t remote_get_u64(const unsigned char *p);
void remote_put_u32(unsigned char *p, uint32_t v);
uint32_t remote_get_u32(const unsigned char *p);
void remote_put_u16(unsigned char *p, uint16_t v);
uint16_t remote_get_u16(const unsigned char *p);

/* ---- the shim ----------------------------------------------------------
 *
 * The shim runs one process on a remote machine for a relay on this machine
 * (src/runtime/shim_relay.c). Its holder owns the process's terminal and
 * records it, and writes everything this machine needs, in order, to the
 * process's spool log: the terminal's output, the recorder's calls to its
 * archive writer, and its Format 6
 * recording in spool mode. The relay applies the log here and
 * acknowledges how far it got; the holder deletes what was acknowledged and
 * keeps the rest through a lost connection. After a reconnection it sends
 * the log again from the acknowledged offset. Terminal and control frames
 * use channel 0; SHIM_TCP_* frames use channel = conn_id > 0.
 *
 * The holder is the truth about the process: a connection never ends it.
 * A relay keeps its place in the log (the holder's run and the offset it
 * applied) on this machine, so a new relay, after this machine lost the old
 * one, goes on where that one stopped. */

#define SHIM_PROTOCOL 3
/* What the shim prints before its first frame, so the relay can tell it
 * from anything a login prints. */
#define SHIM_BANNER "BACKMUX-SHIM 3\n"
#define SHIM_HELLO_HEAD 25 /* protocol, session, run, applied */

enum shim_frame {
    /* here -> there: u8 protocol, u64 session (random for each relay
     * process), u64 run and u64 applied (the relay's place: the holder's run
     * it applied the log of, 0 for none, and the offset it applied to), then
     * the process ID, NUL-ended. To start the process when it is not
     * running there: u16 cols, u16 rows (both zero for a byte stream),
     * u64 not_before_ns (earliest recording time), then the environment entries,
     * an empty string, and argv. Answered with SHIM_STATE. A relay of
     * another session than the one before gets a new recording run
     * (SHIM_REC_RUN): the calls before it are for a replay that relay lost. */
    SHIM_HELLO = 'H',
    /* there -> here, after each hello: u64 run (0: no process there, for a
     * hello that did not ask to start one), u64 the first log byte kept,
     * u8 SHIM_STATE_* flags. */
    SHIM_STATE = 'S',
    /* here -> there: u64 offset, then input from it. Input is kept here
     * until the holder acknowledges it (SHIM_INPUT_ACK), sent again after a
     * reconnection, and skipped there when it was taken before. */
    SHIM_INPUT = 'I',
    SHIM_INPUT_ACK = 'i', /* there -> here: u64: every input byte before it was taken */
    SHIM_WINDOW = 'W', /* here -> there: u16 cols, u16 rows */
    SHIM_ACK = 'A',    /* here -> there: u64: every log byte before it is applied */
    SHIM_SIGNAL = 'K', /* here -> there: u32 signal, sent to the process group */
    SHIM_PING = 'P',   /* either way: answered with SHIM_PONG */
    SHIM_PONG = 'p',
    SHIM_LOG = 'L',       /* there -> here: u64 offset, then spool log bytes from it */
    SHIM_GONE = 'G',      /* there -> here: the process cannot be reached, and why, as text */
    SHIM_TCP_OPEN = 'O',  /* here -> there (ch > 0): u16 big-endian port on 127.0.0.1 */
    SHIM_TCP_DATA = 'D',  /* either way (ch > 0): raw TCP stream bytes */
    SHIM_TCP_CLOSE = 'C', /* either way (ch > 0): empty payload (EOF or connect error) */
    SHIM_OAUTH_PORT = 'B', /* here -> there (ch 0): empty, watch loopback listen ports; there -> here: u16 port >= 1024 */
};
enum shim_state_flags {
    SHIM_STATE_STARTED = 1, /* the process was started for this hello */
    SHIM_STATE_ENDED = 2,   /* the process has ended: its exit status is in the log */
    SHIM_STATE_LOST = 4,    /* an earlier run there ended without its holder (the machine restarted) */
};

/* Spool log records: a type byte, a length (u32, big-endian), the payload. */
enum shim_record {
    SHIM_REC_STDERR = 's',    /* separate diagnostic bytes for a pipe stream */
    SHIM_REC_OUTPUT = 'o',    /* what the terminal printed */
    SHIM_REC_CALLS = 'c',     /* whole frames of the archive writer's call log */
    SHIM_REC_PINOT = 'p',     /* launch time in LE, PNSTRM01 packet */
    SHIM_REC_TH6_HEAD = 'h',  /* the Format 6 file's header */
    SHIM_REC_TH6_TAIL = 't',  /* u64 chunk start, u64 offset in the tail file, then its bytes */
    SHIM_REC_TH6_CHUNK = 'k', /* a closed chunk: the bytes of its chunk file */
    SHIM_REC_TH6_END = 'e',   /* u64: the recording's end time */
    SHIM_REC_EXIT = 'x',      /* u32: the process's wait status */
    SHIM_REC_RUN = 'r',       /* the recording starts a new run here (SHIM_HELLO) */
};
#define SHIM_REC_HEAD 5
/* A record this large is damage, not data. */
#define SHIM_REC_MAX (1u << 30)

#endif
