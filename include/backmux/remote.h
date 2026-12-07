#pragma once
#ifndef BACKMUX_REMOTE_H
#define BACKMUX_REMOTE_H
/* backmux/remote.h - processes on a remote machine (src/runtime/remote_*.c).
 *
 * A process started here with --host runs on the machine under backmux
 * remote serve, which runs a broker there and records the process in a
 * store of its own. Its process record, log and recording belong to this
 * machine: a relay here (remote_relay.c) holds the console socket the
 * record names, carries every connection to it over the transport (one
 * command, such as ssh, that reaches the machine), and keeps a copy of the
 * remote log and recording files as they grow (remote_mirror.c). The
 * remote files are the buffer: after a lost connection the relay gives the
 * sizes it has, and the remote side sends the rest. The remote side removes
 * its copy only once the relay has every byte of a process that ended.
 *
 * The protocol between the two: frames of a type byte, a channel (u32,
 * big-endian), a length (u32, big-endian), and the payload. */

#include "backmux/types.h"

enum remote_frame_type {
    REMOTE_LAUNCH = 'L',   /* here -> there: u16 cols, u16 rows, then NUL-ended: name, then argv */
    REMOTE_RESUME = 'R',   /* here -> there: the remote ID NUL, then per file: suffix NUL, u64 size, u64 hash */
    REMOTE_STARTED = 's',  /* there -> here: the remote ID NUL, its PID NUL */
    REMOTE_FAILED = 'f',   /* there -> here: why, as text */
    REMOTE_OPEN = 'O',     /* here -> there: connect channel to the remote console socket */
    REMOTE_DATA = 'D',     /* both ways: bytes on a channel */
    REMOTE_CLOSE = 'C',    /* both ways: the channel is closed */
    REMOTE_FILE = 'F',     /* there -> here: u8 flags, u64 offset, suffix NUL, bytes */
    REMOTE_UNLINK = 'U',   /* there -> here: suffix: the file was removed */
    REMOTE_END = 'E',      /* here -> there: end the process, as backmux end does */
    REMOTE_EXIT = 'X',     /* there -> here: the process ended: i32 wait status */
    REMOTE_DONE = 'Z',     /* there -> here: every file is complete and sent */
    REMOTE_DONE_ACK = 'z', /* here -> there: every file is on disk here: remove the remote copy */
    REMOTE_PING = 'P',
    REMOTE_PONG = 'p',
};
#define REMOTE_FILE_RESET 1u /* REMOTE_FILE: the file starts again: empty it first */
#define REMOTE_FRAME_HEAD 9
#define REMOTE_FRAME_MAX (1u << 20)
/* What serve prints before its first frame, so the relay can tell it from
 * anything a login prints, and from the probe's answer. */
/* The protocol this build speaks; an installed backmux on a machine is used
 * only when it speaks the same (backmux remote serve --protocol). */
#define REMOTE_PROTOCOL 1
#define REMOTE_SERVE_BANNER "BACKMUX-SERVE 1\n"
#define REMOTE_NEED_PREFIX "BACKMUX-NEED "

/* The files of a process that are copied: its log and the log's index, its
 * recording (lines; screens, their open chunk and a chunk being compressed),
 * and the screen saved when it ended. */
extern const char *const remote_mirror_suffixes[];
#define REMOTE_MIRROR_FILES 7

/* One end of the transport: frames out are queued and written without
 * blocking; bytes in are kept until a whole frame is there. */
struct remote_link {
    int in, out;
    unsigned char *ibuf, *obuf;
    size_t ilen, icap, olen, ocap, ooff;
    size_t taken; /* the frame remote_link_next handed out last: dropped at its next call */
    bool closed; /* the transport ended, or a frame could not be read */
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
/* Write what is queued, as far as the transport takes it now. -1 when it is gone. */
int remote_link_flush(struct remote_link *l);
/* Read what has arrived; sets closed at the end of the transport. */
void remote_link_read(struct remote_link *l);
/* The next whole frame, valid until the next call; false when none is there. */
bool remote_link_next(struct remote_link *l, struct remote_frame *f);

void remote_put_u64(unsigned char *p, uint64_t v);
uint64_t remote_get_u64(const unsigned char *p);
void remote_put_u32(unsigned char *p, uint32_t v);
uint32_t remote_get_u32(const unsigned char *p);
/* FNV-1a over the last bytes of a file, up to size: what a resume compares. */
#define REMOTE_TAIL_HASH_BYTES 64
uint64_t remote_tail_hash(int fd, uint64_t size);

/* backmux remote add/ls/rm/serve (remote_cmd.c). */
int backmux_cmd_remote_action(const struct backmux_invocation *inv, int argc, char **argv);
/* The remote side, on its stdin and stdout (remote_serve.c). */
int backmux_remote_serve(void);

/* The relay, in the forked child of a --host launch (remote_relay.c): it
 * serves sock_path at once, writes one byte to ready_fd (then closes it),
 * and connects in the background. It never returns. */
struct backmux_store;
struct remote_launch {
    const struct backmux_store *store;
    const char *id, *log_path, *sock_path, *host, *name;
    char **transport; /* the machine's command line, as words */
    int argc;
    char **argv;
    unsigned short cols, rows;
};
_Noreturn void backmux_remote_relay(const struct remote_launch *launch, int ready_fd);

#endif
