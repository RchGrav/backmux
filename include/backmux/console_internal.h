#pragma once
#ifndef BACKMUX_CONSOLE_INTERNAL_H
#define BACKMUX_CONSOLE_INTERNAL_H

/* Console-private wire constants and the socket seam, shared by the broker
 * (serve side) and attach (client side) translation units. Not part of the
 * public console.h surface. */
#include "backmux/config.h"
#include "backmux/console.h"
#include "backmux/store.h"

/* Framed attach clients send a version signature before their first frame.
 * Keep these bytes stable so clients can attach to brokers across upgrades. */
#define CONSOLE_ATTACH_MAGIC "\x68\x6f\x6c\x64\x76\x31\0\0"
#define CONSOLE_ATTACH_SPLIT "\x68\x6f\x6c\x64\x76\x32\0\0"
#define CONSOLE_ATTACH_MAGIC_LEN 8
#define CONSOLE_FRAME_DATA 'D'
#define CONSOLE_FRAME_RESIZE 'W'
#define CONSOLE_FRAME_DETACH 'X'
/* End of input (Ctrl-D, or piped input ran out): a program on pipes reads
 * EOF. On a PTY (sent by a launch whose script input ran out), the broker
 * types the terminal's end-of-input character, its echo kept out of the
 * output. */
#define CONSOLE_FRAME_EOF 'E'
/* Interrupt (Ctrl-C) for a program on pipes, where no PTY turns the key
 * into a signal: payload empty; the broker sends SIGINT to its group. With
 * a one-byte payload (SIGINT or SIGTERM), that signal, for either kind of
 * program: how a launch passes on a SIGTERM it was sent. */
#define CONSOLE_FRAME_INTERRUPT 'S'
/* The client is not a terminal (a script, a pipe): send it the output as a
 * stream - this run's output so far, then what follows - instead of a screen
 * repaint full of cursor moves. Sent first, right after the magic. */
#define CONSOLE_FRAME_STREAM 'P'
/* No terminal on the client's side (its stdin or stdout is not one), so
 * nothing there will answer the program's terminal queries (cursor
 * position, device attributes): the broker's screen answers them, as it
 * does with nobody attached. Without it a program that waits for a reply
 * stalls under `backmux <cmd>` from a script. A pane sends CONSOLE_PANE
 * to request the screen mode on repaint. Other clients send no payload. */
#define CONSOLE_PANE 'P'
#define CONSOLE_FRAME_NO_TERMINAL 'N'
#define CONSOLE_FRAME_SIZE_V2 'V'
#define CONSOLE_FRAME_SET_FIT 'F'
#define CONSOLE_FRAME_SET_FIXED 'L'
/* The workspace is about to read the recording (its scrollback, playback):
 * the broker commits what it holds, so the newest lines are there. Why not
 * wait for the next commit: the recorder spaces commits a second or more
 * apart (record_text.c), and a scrollback opened just after a command
 * printed must show what it printed. */
#define CONSOLE_FRAME_COMMIT 'C'
#define CONSOLE_FRAME_HEADER_LEN 3

/* Send the terminal size, if known, with the client mode in one write. */
struct console_hello {
    uint16_t rows, cols;
    bool pane, stream, no_terminal, split;
};
int backmux_console_hello(int fd, struct console_hello hello);
#define CONSOLE_OUTPUT_STDOUT 'O'
#define CONSOLE_OUTPUT_STDERR 'E'
#define CONSOLE_OUTPUT_SIZE 'W'
#define CONSOLE_SIZE_PAYLOAD_LEN 13

struct bm_broker_tap;
int backmux_broker_emit_pane_size(int fd, struct bm_broker_tap *tap, uint16_t fallback_rows, uint16_t fallback_cols);
void backmux_broker_reply_size_state(const struct bm_broker_tap *tap, int output_fd);
void backmux_broker_send_eof(int in_fd, bool *eof_echo, size_t *eof_echo_got);
size_t backmux_broker_strip_eof_echo(bool *eof_echo, size_t *eof_echo_got, const char *in, size_t n, char *out);
const char *backmux_broker_signal_target(const char *args, bool relay, pid_t target, bool target_done);

struct backmux_console_output_decoder {
    unsigned char header[CONSOLE_FRAME_HEADER_LEN];
    size_t used, remaining;
    int fd;
    bool started;
};
int backmux_console_decode_output(struct backmux_console_output_decoder *decoder, const char *buf, size_t size);
int backmux_console_write_wait(int fd, const void *buf, size_t size);
int backmux_console_emit_output(int fd, bool framed, unsigned stream, const char *buf, size_t size);
int backmux_console_replay_output(int fd, bool framed, const char *path, off_t start);
void backmux_console_copy_external(int tty_fd, const char *data, size_t len);

/* Control clients (backmux screenshot/send/wait/resize) open with this magic, then
 * send one be32-length-prefixed text request; the broker answers with one
 * be32-length-prefixed reply ("ok ...\n" | "error ...\n" | "timeout ...\n",
 * optionally followed by a binary body) and closes. Requests:
 *   peek [alt=1]                 -> "ok\n" + HSNAP3 snapshot (alt=1: the last
 *                                   alternate-screen frame the program left)
 *   send\n<op>\n...              -> "ok seq=N [mouse=off]\n"
 *        ops: text <hex> | paste <hex> | key <name> | mouse <action> <btn> <row> <col>
 *   resize rows=R cols=C         -> "ok rows=R cols=C\n"
 *   wait [idle=MS] [since=SEQ] [match=<hex>] [regex=1] [exit=1] [timeout=MS]
 *                                -> "ok reason=idle|match|exit seq=N [exit_code=C]\n"
 *                                 | "ended reason=exit ..." | "timeout seq=N\n"
 *   nested keys=<hex>            -> no reply; the connection stays open. Sent by
 *                                   an attach client running in this process's
 *                                   terminal, for as long as it is attached:
 *                                   keys are its detach keys (see attach.c)
 *   msg [from=<hex>] [submit=0]\n<hex text>
 *                                -> "ok delivered verified=0|1 id=<6 hex>\n" once
 *                                   typed in (a backmux shell: once in its chat
 *                                   inbox, never typed)
 *   signal sig=N                 -> "ok\n"; N is TERM, KILL, INT or HUP, sent to
 *                                   the program's process group
 * Errors are "error <why>\n". docs/screen.md has the full table. */
#define CONSOLE_CONTROL_MAGIC "\x68\x6f\x6c\x64\x63\x74\x6c\x31"
#define CONSOLE_CONTROL_MAGIC_LEN 8

static inline uint16_t console_load_be16(const unsigned char *p) {
    return (uint16_t)(((uint16_t)p[0] << 8) | (uint16_t)p[1]);
}

static inline uint32_t console_load_be32(const unsigned char *p) {
    return (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | (uint32_t)p[3];
}

static inline void console_store_be32(unsigned char *p, uint32_t v) {
    p[0] = (unsigned char)(v >> 24);
    p[1] = (unsigned char)(v >> 16);
    p[2] = (unsigned char)(v >> 8);
    p[3] = (unsigned char)v;
}

static inline void console_store_be16(unsigned char *p, uint16_t v) {
    p[0] = (unsigned char)((v >> 8) & 0xff);
    p[1] = (unsigned char)(v & 0xff);
}

/* socket.c: the with_console_dir seam (bind/connect via a short relative
 * sun_path from inside the console directory) and peer-uid authn. */
int backmux_make_console_listener(const char *sock_path, int *fifo_writer);
/* A broker, before it makes its endpoint: wait until no earlier broker of the
 * process serves sock_path (a restart reuses the path). */
void backmux_wait_console_released(const char *sock_path);
#ifdef BACKMUX_TESTING
/* Test builds: BACKMUX_TEST_CONSOLE_CLOSE_DELAY_MS holds a broker closing its
 * console just before and just after it removes its endpoint. */
void backmux_test_console_close_delay(void);
#else
static inline void backmux_test_console_close_delay(void) {}
#endif
/* fifo.c: the console over FIFOs where Unix sockets are denied. A channel
 * is a read fd (returned) and a write fd (*output; the same fd for a socket). */
int backmux_make_fifo_listener(const char *path, int *writer);
int backmux_open_channel(const char *path, char kind, int *output);
int backmux_open_control_channel(const char *path, char kind, int *output, const struct backmux_control *ctl);
int backmux_control_socket(const char *path, const struct backmux_control *ctl);
int backmux_channel_ready(int fd, short events, int listener, int wake, int64_t deadline);
/* Send the busy response and close both channel ends. */
void backmux_control_busy(int fd, int output);
ssize_t backmux_channel_write(int fd, const void *bytes, size_t len);

/* Whether a recorded process is alive, as far as this shell can see: its
 * program and its broker both exist. Why: a record and a console file can
 * outlive the process (a broker killed hard, an older backmux), and a list
 * of what can be attached must hold only what works. One launched in
 * another PID namespace cannot be seen from here: its console is all there
 * is to go by. */
#include "backmux/platform.h"
#include <signal.h>
static inline bool backmux_console_record_alive(const struct backmux_run_record *r) {
    uint64_t here = backmux_current_pid_ns();
    if (r->pid_ns && here && r->pid_ns != here) return true;
    if (r->pid <= 1 || (kill(r->pid, 0) != 0 && errno != EPERM)) return false;
    if (r->has_broker && r->broker_pid > 1 && kill(r->broker_pid, 0) != 0 && errno != EPERM) return false;
    return true;
}

/* The person's terminal across a hand-off between plain attach and the
 * compositor (attach.c): who has it raw and on the alternate screen, and how
 * to give it back. */
#include "backmux/term.h"
struct backmux_console_term {
    bool owned;
    bool alt_screen;
    struct backmux_term_saved saved;
    int guard_fd;    /* write end of the guard's pipe; -1 none */
    pid_t guard_pid;
};
extern struct backmux_console_term g_console_term;
void backmux_console_term_release(void);
void backmux_console_leave_inline(void);
bool backmux_console_is_resident(void);
void backmux_console_set_attached_name(const char *name);
const char *backmux_console_enclosing_sock(void);

/* After an attach was refused with EBUSY over FIFOs: the pid that has the
 * console, 0 if the broker did not say. */
pid_t backmux_fifo_busy_holder(void);
int backmux_fifo_accept(int listener, const char *path, char *kind, int *output, uid_t *peer_uid, pid_t *peer_pid);
int backmux_console_peer_uid(int fd, uid_t *uid_out);
int backmux_console_peer_pid(int fd, pid_t *pid_out);
int backmux_connect_console_socket(const char *sock_path);

/* The recorder writes terminal changes to <id>.th6 and process events
 * to <id>.runs. On failure it clears the caller's pointer so that the
 * terminal can continue without recording. */
struct backmux_screen;
struct backmux_recorder;
struct bm_broker_tap;
struct backmux_recorder *backmux_recorder_index_open(const char *log_path, int logfd, struct backmux_screen *screen,
                                                     bool pty, bool split_output, uint64_t *origin);
struct backmux_recorder *backmux_recorder_open(const char *log_path, int logfd, struct backmux_screen *screen,
                                         bool pty, bool split_output, struct bm_broker_tap *tap);
/* The remote shim spools run events and screen chunks separately.
 * The run begins no earlier than not_before_ns. */
struct backmux_recorder *backmux_recorder_open_spool(int (*append)(void *ctx, const void *data, size_t len), void *ctx,
                                                     uint64_t *origin, struct backmux_screen *screen,
                                                     uint64_t not_before_ns);
/* Open NAME.runs for local capture or remote replay. Keep *fd at its
 * address until the writer closes. Return 1 after preserving an unsupported
 * recording, 0 for a normal open and -1 on failure. A relay resuming a
 * partially applied run cannot start a new archive at its saved offset. */
struct th_writer;
int backmux_record_archive_open(const char *path, int *fd, struct th_writer **w, uint64_t *through, bool new_run);
/* The Zstandard level of a closed Format 6 chunk (NAME.th6): high, since a
 * chunk is compressed once, on a thread of its own. */
#define BACKMUX_MOVES_LEVEL 12
/* Ends the recording; gives the latest time it recorded (0 when there was
 * no recorder). Its times are the wall clock at its start plus the time
 * since, so they can be ahead of the wall clock once that is set back: a
 * run that follows in the same archive starts no earlier than this. */
uint64_t backmux_recorder_close(struct backmux_recorder **rp, const struct backmux_screen *screen, bool ended, int wait_status);

/* Control request text (src/console/request.c): hex payloads decoded in
 * place (the decoded length, or -1), and "key=value" lookup in a
 * space-separated argument line. */
int backmux_console_hex_value(int ch); /* one hex digit's value, or -1 */

/* The line before a delivered message (console/msg_header.c): its sender
 * FROM (NULL: from outside backmux) and the receiver, process run_id. */
void backmux_msg_header(const struct backmux_store *store, const char *run_id, const char *from, char *out, size_t n);
/* Formats a full PTY-injected message payload with header and closing bottom
 * divider naming the sender. Caller frees the returned heap buffer. */
char *backmux_msg_format_pty(const struct backmux_store *store, const char *run_id, const char *from,
                             const char *text, size_t len, bool bracketed_paste,
                             char *header_out, size_t header_cap, size_t *out_len);
ssize_t backmux_console_hex_decode(char *s);
const char *backmux_console_kv_get(const char *line, const char *key);

/* Write-time secret masking for broker logs, snapshots, and .msgs (console/broker_mask.c). */
struct bm_masker;
struct bm_mask_stream;
struct backmux_snapshot;
struct bm_broker_tap;
struct backmux_log_capture { const char *path; uint64_t offset; bool failed; struct bm_broker_tap *tap; };
void backmux_broker_log_write(int logfd, int output_index, struct backmux_log_capture *capture,
                              struct bm_masker *masker, struct bm_mask_stream **stream,
                              unsigned channel, const char *buf, size_t len);
void backmux_broker_log_flush(int logfd, int output_index, struct backmux_log_capture *capture,
                              struct bm_mask_stream **stream, unsigned channel);
void backmux_broker_log_flush_all(int logfd, int output_index, struct backmux_log_capture *capture,
                                  struct bm_mask_stream *streams[2], bool pty);
struct bm_pipe_lines;
void backmux_broker_feed_screen(struct backmux_screen *screen, bool pty, const char *buf, size_t n);
void backmux_broker_pipe_push(struct bm_pipe_lines **pl, struct backmux_screen *screen,
                              struct bm_broker_tap *tap, struct bm_masker *masker,
                              unsigned channel, const char *buf, size_t n);
void backmux_broker_pipe_flush(struct bm_pipe_lines *pl, struct backmux_screen *screen,
                               struct bm_broker_tap *tap, struct bm_masker *masker,
                               unsigned channel);
void backmux_broker_pipe_close(struct bm_pipe_lines **pl, struct backmux_screen *screen,
                               struct bm_broker_tap *tap, struct bm_masker *masker);
char *backmux_broker_pipe_pending_text(const struct bm_pipe_lines *pl, struct bm_masker *masker);
int backmux_broker_replay_pending(int output, bool split_output,
                                  struct bm_mask_stream *const streams[2], bool pty);
int backmux_broker_serialize_snapshot(struct backmux_snapshot *snap, struct bm_masker *masker,
                                      unsigned char **blob, size_t *len);
char *backmux_broker_format_msg_line(struct bm_masker *masker, const char *id, bool from_call,
                                     const char *label, const char *text, size_t len, size_t *out_len);
struct backmux_view {
    char id[ID_STR_LEN];
    struct bm_view_cleanup *cleanup;
};
int backmux_open_agent_view(const char *broker, struct backmux_view *view, char *err, size_t en);
void backmux_release_view(struct backmux_view *view, bool end);
struct backmux_shell_child { struct bm_masker **masker; bool welcome; };
int backmux_prepare_shell(void *ctx);
int backmux_broker_child_clear_masker(void *ctx);
void backmux_broker_unset_secret_env(const struct backmux_console_options *options);
void backmux_broker_mask_cleanup(struct bm_masker **masker, struct bm_mask_stream *streams[2]);

/* A delivered message's sender (console/broker_sender.c): its name now, and a
 * descriptor that wakes the console when a record is written. */
int backmux_broker_resolve_sender(const char *record_dir, const char *claim, char *label, size_t n,
                                  char id[ID_STR_LEN]);
int backmux_broker_sender_watch_fd(struct backmux_event_watch *w, const char *record_dir);
struct bm_broker_tap *backmux_broker_tap_open_for(const struct backmux_store *store, const char *run_id,
                                                  uint16_t rows, uint16_t cols, bool is_pty);
void backmux_broker_own_like_log(int logfd, int fd);
void backmux_broker_write_beside_log(const struct backmux_store *store, const char *run_id,
                                     const char *log_path, int logfd, const char *suffix,
                                     const unsigned char *blob, size_t len);

#endif /* BACKMUX_CONSOLE_INTERNAL_H */
