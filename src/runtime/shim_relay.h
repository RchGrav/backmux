#pragma once
/* runtime/shim_relay.h - the relay for a process that a shim runs on a
 * remote machine (backmux/link.h, src/shim). The relay is the program of
 * the process's broker here: what it writes to its terminal is what the
 * process printed there, so the broker's screen, log, attach, screenshot and send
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
    char run_file[BACKMUX_PATH_MAX]; /* the archive, NAME.runs: the recorder's calls are replayed on it */
    int run_file_fd;
    struct th_writer *w;
    struct th_calls *calls;
    unsigned char *held; /* call-log bytes of a frame not yet whole */
    size_t held_len, held_cap;
    char th6[BACKMUX_PATH_MAX]; /* the screens, NAME.th6: put together from the spooled chunks */
    struct th_rec_rx *rx;
    struct th_capture_rx *pinot;
    unsigned char *rec; /* a record not yet whole */
    size_t rec_len, rec_cap;
    uint64_t applied;  /* the log offset after the last whole record */
    uint64_t received; /* the log offset after the last byte received */
    uint64_t run;      /* the holder's run that applied names an offset of */
    bool stream; /* raw pipes owned by a live broker, no terminal recording */
    bool replay;       /* the replay here has the recording's calls from its run's start */
    bool had_exit;     /* the place says an earlier relay applied the run's exit, */
    int had_status;    /* with this status */
    char place[BACKMUX_PATH_MAX]; /* NAME.place: run and applied, kept for the next relay */
    uint64_t durable_run, durable; /* the only position a hello may acknowledge */
    bool has_screens, has_tail, calls_dirty, gap, output_pending;
    char log_path[BACKMUX_PATH_MAX];
    uint64_t not_before_ns, archive_ns;
    bool exited;
    int status;
    char why[256]; /* what failed, once something did */
};
/* Opens the recording beside log_path (NAME.log) to go on in it, and the
 * place an earlier relay kept. */
int shim_apply_open(struct shim_apply *a, const char *log_path, int out);
/* The holder's answer to a hello (SHIM_STATE): a run other than the one
 * the place names starts from its first byte kept. ended: the process
 * there has ended; when the place says its exit was applied here, it is
 * exited again. */
void shim_apply_state(struct shim_apply *a, uint64_t run, uint64_t first, bool ended);
/* Makes what is applied durable, then the place: what may be
 * acknowledged. -1 when the place could not be kept. */
int shim_apply_keep_place(struct shim_apply *a);
/* Optional ACK after a durable checkpoint. Returns -1 for storage failure,
 * 1 for transport failure, 0 on success. */
int shim_relay_checkpoint(struct shim_apply *a, struct remote_link *ack);
/* The run ended here: no place is kept for it. */
void shim_apply_drop_place(struct shim_apply *a);
/* Bytes of the log from offset. -1 when the log or a file here failed. */
int shim_apply_log(struct shim_apply *a, uint64_t offset, const unsigned char *p, size_t n);
/* A new connection sends the log again from the last whole record. */
void shim_apply_reconnect(struct shim_apply *a);
void shim_apply_close(struct shim_apply *a);

/* Local OAuth loopback relay bridge (shim_oauth.c). */
#define SHIM_OAUTH_QUEUE_MAX (4u << 20)
struct shim_oauth_state;
struct shim_oauth {
    struct shim_oauth_state *st;
};
enum shim_oauth_decision {
    SHIM_OAUTH_ALLOW = 0,
    SHIM_OAUTH_PENDING = 1,
    SHIM_OAUTH_DENY = 2,
};
typedef enum shim_oauth_decision (*shim_oauth_approve_fn)(void *ctx, const char *url, char *err, size_t err_n);
void shim_oauth_init(struct shim_oauth *o);
void shim_oauth_set_approval(struct shim_oauth *o, shim_oauth_approve_fn fn, void *ctx);
void shim_oauth_approve_pending(struct shim_oauth *o, struct remote_link *link);
bool shim_oauth_failed(const struct shim_oauth *o, char *err, size_t err_n);
int shim_oauth_wake_fd(const struct shim_oauth *o);
uint16_t shim_oauth_active_port(const struct shim_oauth *o);
void shim_oauth_scan_output(struct shim_oauth *o, struct remote_link *link, const unsigned char *data, size_t len);
void shim_oauth_scan_flush(struct shim_oauth *o, struct remote_link *link);
void shim_oauth_on_port(struct shim_oauth *o, struct remote_link *link, uint16_t port);
void shim_oauth_on_tcp(struct shim_oauth *o, struct remote_link *link, const struct remote_frame *f);
void shim_oauth_on_disconnect(struct shim_oauth *o);
void shim_oauth_drain(struct shim_oauth *o, struct remote_link *link);
int64_t shim_oauth_next_ms(const struct shim_oauth *o);
void shim_oauth_tick(struct shim_oauth *o, struct remote_link *link);
void shim_oauth_stop(struct shim_oauth *o, struct remote_link *flush_closes);
void shim_oauth_destroy(struct shim_oauth *o);

/* backmux remote relay NAME -- COMMAND... (shim_relay.c), run by the broker. */
struct backmux_store;
int backmux_remote_relay(const struct backmux_store *store, int argc, char **argv);
