#pragma once
/* runtime/shim_relay.h - the relay for a process that a shim runs on a
 * remote machine (backmux/link.h, src/shim). The relay is the program of
 * the process's broker here: what it writes to its terminal is what the
 * process printed there, so the broker's screen, log, attach, peek and send
 * work as for any terminal. The recording is the shim's (shim_apply.c). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/link.h"

struct th_writer;
struct th_calls;
struct th_rec_rx;

/* The spool log applied here, record by record, in order. */
struct shim_apply {
    int out;                     /* the terminal: what the process printed goes here */
    char thst[BACKMUX_PATH_MAX]; /* the archive, NAME.thst: the recorder's calls are replayed on it */
    int thst_fd;
    struct th_writer *w;
    struct th_calls *calls;
    unsigned char *held; /* call-log bytes of a frame not yet whole */
    size_t held_len, held_cap;
    char th5[BACKMUX_PATH_MAX]; /* the screens, NAME.th5: put together from the spooled chunks */
    struct th_rec_rx *rx;
    unsigned char *rec; /* a record not yet whole */
    size_t rec_len, rec_cap;
    uint64_t applied;  /* the log offset after the last whole record */
    uint64_t received; /* the log offset after the last byte received */
    uint64_t not_before_ns;
    bool exited;
    int status;
    char why[256]; /* what failed, once something did */
};
/* Opens the recording beside log_path (NAME.log) to go on in it. */
int shim_apply_open(struct shim_apply *a, const char *log_path, int out);
/* Bytes of the log from offset. -1 when the log or a file here failed. */
int shim_apply_log(struct shim_apply *a, uint64_t offset, const unsigned char *p, size_t n);
/* A new connection sends the log again from the last whole record. */
void shim_apply_reconnect(struct shim_apply *a);
void shim_apply_close(struct shim_apply *a);

/* backmux remote relay NAME -- COMMAND... (shim_relay.c), run by the broker. */
struct backmux_store;
int backmux_remote_relay(const struct backmux_store *store, int argc, char **argv);
