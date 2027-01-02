#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/app.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/term.h"
#include "backmux/screen.h"
#include "backmux/console_internal.h"
#include "backmux/output.h"
#include "overlay.h"
#include "bus.h"
#include "motion.h"
#include "shell_exec.h"

#include <regex.h>

/* The broker owns the program's terminal or pipes, records its output,
 * and serves one attachment and multiple control clients. */

#define BROKER_MAX_CONTROL 64
#define BROKER_INITIAL_INPUT_MS 1500 /* a shell that never leaves canonical mode gets recall's input by then */
/* Keep the listener available briefly after output closes. */
#define BROKER_SNIFF_MS 250
/* Close idle control requests that have not finished sending. */
#define BROKER_READ_MS 10000
#define BROKER_MAX_MSGS 16
#define BROKER_MSG_RATE 20
/* Allow time for a new sender's process record to appear. */
#define BROKER_MSG_SENDER_GRACE_MS 2000
#define BROKER_FRAME_MS MOTION_FRAME_MS /* Coalesce pending display updates. */

/* Forward SIGTERM sent to the broker to its current target group. */
static volatile pid_t g_broker_forward_target = 0;

static void broker_forward_term(int signo) {
    (void)signo;
    pid_t t = g_broker_forward_target;
    if (t > 1) {
        kill(-t, SIGTERM);
    }
}

static int64_t now_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0;
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

/* ---- broker context: every fd/path the broker owns, one cleanup path ---- */

struct broker {
    const struct backmux_store *store;
    const char *run_id;
    const char *log_path;
    const char *sock_path; /* NULL/"" = nothing to unlink */
    int parent_pipe;
    int listener;
    int fifo_writer;
    struct attach_client *attached;
    /* Where the program is: on a PTY, in and out are the master; a program on
     * pipes has its stdin's write end and its output's read end. */
    struct program_endpoint {
        int in_fd;  /* the program's input; -1 once closed (end of input) */
        int out_fd, err_fd;
        bool pty;
    } ep;
    int logfd, output_index;
    bool split_output;
    bool relay; /* backmux_console_options.relay */
    pid_t target; /* >0: our held child (waited, SIGKILLed on cleanup) */
    pid_t program_pid; /* the program's pid, kept after it is reaped: whose exit to stamp */
    bool eof_echo;       /* a typed end of input's echo is still to be taken out */
    size_t eof_echo_got; /* how much of it the output has matched so far */
    uid_t owner_uid;
    bool have_allowed_peer_uid;
    uid_t allowed_peer_uid;
    struct backmux_screen *screen;
    struct backmux_recorder *rec; /* the screen recording (record.c); NULL when there is none */
    struct backmux_shell_exec *shell_exec;
    uint64_t output_seq;
    int64_t last_output_ms, last_send_ms, last_attach_ms;
    bool size_by_agent;
    bool have_mouse;
    uint16_t mouse_row, mouse_col;
    bool target_done;
    int64_t eof_ms; /* when the program's output ended (0: not yet); its terminal is not read after that */
    int target_status;
    unsigned char *last_alt; /* HSNAP3 of the last full-screen frame left */
    size_t last_alt_len;
    uint64_t next_gen;
    struct pending_msg {
        bool used;
        char *text; /* the body; the header is built at delivery */
        size_t len;
        bool submit, safe, has_claim, operator, recorded; /* safe: bridge msg, inbox unless harness is foreground */
        char claim[2 * BACKMUX_AT_MACHINE_MAX], recorded_id[7]; /* sender BACKMUX_ID (hex until decoded), queued id */
        int64_t start_ms;
        struct control_client *waiter; /* reply here if still the same client */
        uint64_t waiter_gen;
    } msgs[BROKER_MAX_MSGS];
    int64_t sent_ms[BROKER_MSG_RATE];
    int sent_idx;
    struct bm_terminal_history *msg_history;
    struct bm_pty_typing *typing; int64_t pty_msg_hold_ms;
    struct bm_agy_delivery *agy_delivery;
    int64_t sender_due; /* the oldest message waits on its sender's record until then (0: it does not) */
    struct backmux_event_watch sender_watch; /* armed while it waits: a record write wakes the loop */
    int sender_fd;
    struct chat *chat;  /* optional broker-hosted chat (options->chat) */
    off_t log_start;
    struct backmux_log_capture capture;
    /* A program on pipes: input waiting for room in its stdin pipe. The
     * broker never blocks on that pipe - its one loop also drains the
     * program's output, and a program that prints more than it reads (or
     * never reads) would otherwise lock both up. */
    unsigned char *inq;
    size_t inq_len, inq_cap;
    bool inq_eof; /* end of input asked for: close stdin once the queue is out */
    bool replayed;      /* a program on pipes: its first client has had the replay */
    int64_t frame_ms;   /* when its attach client was last sent a frame */
    struct control_client *ctl; /* the control slots (BROKER_MAX_CONTROL of them) */
    const char *initial_input;  /* recall's input for a rebuilt shell, until typed */
    int64_t initial_due_ms;     /* typed by then even if the terminal stays canonical */
    struct bm_masker *secret_masker;
    struct bm_mask_stream *log_mask[2]; /* [0]: stdout/terminal, [1]: stderr */
    struct bm_pipe_lines *pipe_lines;
};
static void broker_cleanup_and_exit(struct broker *b, int exit_code) {
    backmux_broker_log_flush_all(b->logfd, b->output_index, &b->capture, b->log_mask, b->ep.pty);
    backmux_broker_pipe_close(&b->pipe_lines, b->screen, b->capture.tap, b->secret_masker);
    bm_broker_tap_close(b->capture.tap);
    b->capture.tap = NULL;
    backmux_broker_mask_cleanup(&b->secret_masker, b->log_mask);
    backmux_recorder_close(&b->rec, b->screen, b->target_done, b->target_status);
    backmux_shell_exec_free(b->shell_exec);
    if (!b->target_done && b->target > 0) {
        int st = 0;
        kill(-b->target, SIGKILL);
        if (!b->relay) (void)backmux_kill_session_remaining(b->target);
        kill(b->target, SIGKILL);
        while (waitpid(b->target, &st, 0) < 0 && errno == EINTR) continue;
    }
    if (b->parent_pipe >= 0) close(b->parent_pipe);
    if (b->fifo_writer >= 0) close(b->fifo_writer);
    if (b->listener >= 0) close(b->listener);
    if (b->ep.in_fd >= 0) close(b->ep.in_fd);
    if (b->ep.out_fd >= 0 && b->ep.out_fd != b->ep.in_fd) close(b->ep.out_fd);
    if (b->ep.err_fd >= 0) close(b->ep.err_fd);
    bm_agy_update(&b->agy_delivery, NULL);
    bm_terminal_history_free(b->msg_history);
    if (b->typing && b->store && b->run_id) {
        bm_pty_queued_sync(b->store->console_dir, b->run_id, 0);
    }
    bm_pty_typing_close(b->typing);
    free(b->inq);
    if (b->logfd >= 0) close(b->logfd);
    if (b->output_index >= 0) close(b->output_index);
    if (b->sock_path && *b->sock_path) {
        unlink(b->sock_path);
        backmux_remove_fifo_exchanges(b->sock_path); /* clients that died mid-handshake */
    }
    chat_free(b->chat);
    backmux_screen_free(b->screen);
    free(b->last_alt);
    _exit(exit_code);
}

static void broker_fail_msg(struct broker *b, int err, const char *msg) {
    backmux_write_exec_handshake_msg(b->parent_pipe, err ? err : EIO, msg);
    broker_cleanup_and_exit(b, 127);
}
static void broker_fail_errno(struct broker *b, int err) { broker_fail_msg(b, err, NULL); }

static int set_fd_nonblocking(int fd) {
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags < 0) return -1;
    if (fcntl(fd, F_SETFL, flags | O_NONBLOCK) != 0) return -1;
    return 0;
}

/* Who may use the console: root, the process's owner, or the user a sudo
 * launch names. The socket learns the uid from peer credentials, the FIFO
 * console from who owns the client's private FIFOs. */
static bool uid_allowed(const struct broker *b, uid_t uid) {
    return uid == 0 || uid == b->owner_uid || (b->have_allowed_peer_uid && uid == b->allowed_peer_uid);
}

static bool authorize_client(const struct broker *b, int client) {
    uid_t peer_uid = (uid_t)-1;
    if (backmux_console_peer_uid(client, &peer_uid) == 0 && uid_allowed(b, peer_uid)) {
        return true;
    }
    static const char msg[] = "backmux: console attach denied\n";
    (void)backmux_write_all(client, msg, sizeof(msg) - 1);
    return false;
}

/* The program's input has ended (EOF asked for, or it closed its stdin):
 * nothing more goes in. */
static void close_program_input(struct broker *b) {
    if (b->ep.pty || b->ep.in_fd < 0) return;
    close(b->ep.in_fd);
    b->ep.in_fd = -1;
    b->inq_len = 0;
    b->inq_eof = false;
}

/* Push queued input into a program's stdin pipe, as far as it will take. */
static int flush_program_input(struct broker *b) {
    while (b->inq_len > 0 && b->ep.in_fd >= 0) {
        ssize_t w = write(b->ep.in_fd, b->inq, b->inq_len);
        if (w > 0) { memmove(b->inq, b->inq + w, b->inq_len - (size_t)w); b->inq_len -= (size_t)w; continue; }
        if (w < 0 && errno == EINTR) continue;
        if (w < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return 0;
        if (w == 0) errno = EIO;
        int error = errno;
        b->inq_len = 0;
        close_program_input(b);
        if (!b->ep.pty && error == EPIPE) return 0;
        errno = error;
        return -1;
    }
    if (b->inq_len == 0 && b->inq_eof) close_program_input(b);
    return 0;
}

/* Bound queued input while keeping console control responsive. KEYS: typed
 * by someone, not the terminal's own replies (shell_exec.c counts keys). */
static int program_input(struct broker *b, const void *buf, size_t n, bool keys) {
    if (b->ep.in_fd < 0 || n == 0) return 0;
    if (b->chat) return backmux_write_all(b->ep.in_fd, buf, n);
    if (n > 4u * BACKMUX_CONSOLE_MAX_REQUEST - b->inq_len) {
        errno = ENOBUFS;
        return -1;
    }
    if (keys) {
        if (b->agy_delivery) bm_agy_update(&b->agy_delivery, NULL);
        backmux_shell_exec_key(b->shell_exec, b->ep.in_fd, b->target, buf, n);
    }
    if (b->inq_len + n > b->inq_cap) {
        size_t cap = b->inq_cap ? b->inq_cap : 16384;
        while (cap < b->inq_len + n) cap *= 2;
        unsigned char *p = realloc(b->inq, cap);
        if (!p) return -1;
        b->inq = p;
        b->inq_cap = cap;
    }
    memcpy(b->inq + b->inq_len, buf, n);
    b->inq_len += n;
    return flush_program_input(b);
}

static int program_write(struct broker *b, const void *buf, size_t n) { return program_input(b, buf, n, true); }

static int type_into_shell(void *b, const char *line, size_t n) { return program_input(b, line, n, false); }

static size_t strip_eof_echo(void *ctx, const char *in, size_t n, char *out) {
    struct broker *b = ctx;
    return backmux_broker_strip_eof_echo(&b->eof_echo, &b->eof_echo_got, in, n, out);
}

/* While this much input waits for a program that is not reading, the
 * attached client is not read either: its sender waits, the broker never. */
#define BROKER_INQ_HIGH (64 * 1024)

/* Everything the terminal wants sent to the program (query replies, encoded
 * input) goes to the master. While a human terminal is attached it answers
 * the program's queries itself, so the screen's replies are dropped then. */
static void flush_reports(struct broker *b, bool mouse) {
    char buf[4096];
    size_t n;
    while ((n = backmux_screen_take_output(b->screen, buf, sizeof(buf))) > 0) {
        /* A key's Enter is a carriage return, which a PTY turns into a
         * newline; a program on pipes needs the newline itself. */
        if (!b->ep.pty)
            for (size_t i = 0; i < n; i++)
                if (buf[i] == '\r') buf[i] = '\n';
        if (program_write(b, buf, n) == 0 && mouse) bm_broker_tap_reports(b->capture.tap, (const uint8_t *)buf, n);
    }
}
static void flush_screen_output(struct broker *b) { flush_reports(b, false); }

struct attach_client;
static void sync_attached_pane_size(struct broker *b, struct attach_client *cl, bool repaint);

static int apply_size_ticket(struct broker *b, int rows, int cols, bool by_agent, uint64_t ticket, bool from_console) {
    if (!backmux_term_size_valid(cols, rows)) {
        errno = EINVAL;
        return -1;
    }
    struct winsize ws = {.ws_row = (unsigned short)rows, .ws_col = (unsigned short)cols}, cur = {0};
    int rc = 0, saved_err = 0;
    if (b->ep.pty) {
        bool same = ioctl(b->ep.in_fd, TIOCGWINSZ, &cur) == 0 && cur.ws_row == ws.ws_row && cur.ws_col == ws.ws_col;
        if (!same && ioctl(b->ep.in_fd, TIOCSWINSZ, &ws) != 0) rc = -1, saved_err = errno;
    }
    if (rc == 0) {
        backmux_screen_resize(b->screen, rows, cols);
        if (!ticket) bm_broker_tap_push_resize(b->capture.tap, (uint16_t)rows, (uint16_t)cols);
        b->size_by_agent = by_agent;
        if (b->chat) {
            if (!by_agent) chat_terminal_resized(b->chat, rows, cols);
            chat_screen_changed(b->chat);
        }
        b->have_mouse = false;
    }
    if (ticket && b->capture.tap) {
        uint16_t ar = (uint16_t)rows, ac = (uint16_t)cols;
        if (rc != 0) {
            int sr = 0, sc = 0;
            backmux_screen_size(b->screen, &sr, &sc);
            if (b->ep.pty && ioctl(b->ep.in_fd, TIOCGWINSZ, &cur) == 0 && cur.ws_row && cur.ws_col)
                ar = cur.ws_row, ac = cur.ws_col;
            else ar = (uint16_t)sr, ac = (uint16_t)sc;
        }
        bm_broker_tap_complete_resize(b->capture.tap, ticket, rc == 0, ar, ac, b->output_seq,
                                      rc == 0 ? NULL : strerror(saved_err));
    }
    if (rc == 0) sync_attached_pane_size(b, b->attached, !from_console);
    if (rc != 0) errno = saved_err;
    return rc;
}

static int exit_code_of(int st) {
    return WIFEXITED(st) ? WEXITSTATUS(st) : WIFSIGNALED(st) ? 128 + WTERMSIG(st) : 255;
}

static int take_snapshot(const struct broker *b, struct backmux_snapshot *snap) {
    if (backmux_screen_snapshot(b->screen, snap) != 0) return -1;
    snap->meta.output_seq = b->output_seq;
    int64_t idle = now_ms() - b->last_output_ms;
    snap->meta.idle_ms = idle < 0 ? 0 : idle > (int64_t)UINT32_MAX ? UINT32_MAX : (uint32_t)idle;
    snap->meta.running = !b->target_done;
    snap->meta.size_by_agent = b->size_by_agent;
    snap->meta.has_mouse = b->have_mouse;
    snap->meta.mouse_row = b->mouse_row;
    snap->meta.mouse_col = b->mouse_col;
    if (b->target_done) {
        snap->meta.has_exit_code = true;
        snap->meta.exit_code = exit_code_of(b->target_status);
    }
    return 0;
}

/* ---- the attach client: magic sniff, then 3-byte frames or raw ---------- */

struct attach_client {
    int output;
    int fd;            /* -1 = no client attached */
    bool input_closed; /* its input ended; it may still be reading (printf ... | backmux attach) */
    pid_t peer_pid;    /* 0 = unknown */
    bool decided;
    bool framed;
    bool needs_repaint;
    bool stream;       /* not a terminal: output as a stream, never a repaint */
    bool pane, pane_v2, pane_start, no_terminal;  /* nothing on the client's side answers terminal queries */
    bool split_output;
    unsigned char pending[16384];
    size_t pending_len;
};

static void sync_attached_pane_size(struct broker *b, struct attach_client *cl, bool repaint) {
    if (!cl || cl->fd < 0 || !cl->pane_v2) return;
    int sr = 0, sc = 0;
    backmux_screen_size(b->screen, &sr, &sc);
    (void)backmux_broker_emit_pane_size(cl->output, b->capture.tap, (uint16_t)sr, (uint16_t)sc);
    if (repaint) cl->needs_repaint = true;
}

static bool forward_detach(struct broker *b);

static void drop_attach(struct broker *b, struct attach_client *c) {
    if (c->fd >= 0) {
        bm_broker_tap_console_detach(b->capture.tap);
        if (c->output != c->fd) close(c->output);
        close(c->fd);
        if (b->chat) chat_detached(b->chat);
        if (b->typing) bm_pty_typing_on_detach(b->typing);
        /* Wake attaches waiting on endpoint metadata for a free slot. */
        if (b->sock_path && b->sock_path[0]) (void)utimensat(AT_FDCWD, b->sock_path, NULL, AT_SYMLINK_NOFOLLOW);
        /* Detach any inner attach client so it does not stay unseen. */
        (void)forward_detach(b);
    }
    memset(c, 0, sizeof(*c));
    c->fd = -1;
}

/* What the attached terminal sent: the program's input - except in a backmux
 * shell, where chat decides whether it is the shell's or its own. */
static int attach_input(struct broker *b, const void *buf, size_t n) {
    if (b->chat) {
        chat_input(b->chat, buf, n, now_ms());
        /* The lead key, then the detach key: as a detach frame from a client
         * that reads its own keys - the innermost attach lets go first. */
        return chat_take_detach(b->chat) && !forward_detach(b) ? 1 : 0;
    }
    return program_write(b, buf, n);
}

static int process_framed(struct broker *b, struct attach_client *c) {
    while (c->pending_len >= CONSOLE_FRAME_HEADER_LEN) {
        unsigned char type = c->pending[0];
        uint16_t len = console_load_be16(c->pending + 1);
        size_t frame_len = CONSOLE_FRAME_HEADER_LEN + (size_t)len;
        if (c->pending_len < frame_len) {
            return 0;
        }
        const unsigned char *payload = c->pending + CONSOLE_FRAME_HEADER_LEN;
        if (type == CONSOLE_FRAME_DATA) {
            if (len > 0) b->last_attach_ms = now_ms();
            bool stale = c->pane && backmux_shell_stale_mouse(b->shell_exec, b->ep.in_fd, b->target, b->screen, payload, len);
            if (len && !stale) {
                if (b->typing) bm_pty_typing_on_input(b->typing, payload, len, now_ms());
                if (attach_input(b, payload, len) != 0) return -1;
                if (c->pane && len >= 6 && payload[0] == 27) {
                    struct backmux_screen_modes modes;
                    backmux_screen_modes(b->screen, &modes);
                    if (modes.mouse != BACKMUX_MOUSE_NONE) bm_broker_tap_reports(b->capture.tap, payload, len);
                }
            }
        } else if (type == CONSOLE_FRAME_SIZE_V2) {
            c->pane_v2 = true;
            sync_attached_pane_size(b, c, false);
        } else if (type == CONSOLE_FRAME_SET_FIT) {
            (void)bm_broker_tap_console_set_fit(b->capture.tap);
            sync_attached_pane_size(b, c, false);
        } else if (type == CONSOLE_FRAME_SET_FIXED && len == 4) {
            uint16_t rows = console_load_be16(payload), cols = console_load_be16(payload + 2);
            uint64_t tk = 0;
            if (!b->capture.tap || bm_broker_tap_begin_fixed_resize(b->capture.tap, rows, cols, &tk))
                (void)apply_size_ticket(b, rows, cols, false, tk, true);
            else sync_attached_pane_size(b, c, false);
        } else if (type == CONSOLE_FRAME_RESIZE) {
            c->pane_start = false;
            if (len == 4 || len == 12) {
                uint16_t rows = console_load_be16(payload), cols = console_load_be16(payload + 2);
                uint32_t ep = len == 12 ? console_load_be32(payload + 4) : 0;
                uint32_t rq = len == 12 ? console_load_be32(payload + 8) : 0;
                uint64_t tk = 0;
                if (!b->capture.tap || bm_broker_tap_begin_console_propose(b->capture.tap, rows, cols, ep, rq, &tk))
                    (void)apply_size_ticket(b, rows, cols, false, tk, true);
                else sync_attached_pane_size(b, c, false);
            }
        } else if (type == CONSOLE_FRAME_STREAM || type == CONSOLE_FRAME_NO_TERMINAL) {
            *(type == CONSOLE_FRAME_STREAM ? &c->stream : &c->no_terminal) = true;
            if (type == CONSOLE_FRAME_NO_TERMINAL && len == 1 && *payload == CONSOLE_PANE)
                c->pane = c->pane_start = c->needs_repaint = true;
        } else if (type == CONSOLE_FRAME_EOF) {
            if (b->ep.pty) {
                backmux_broker_send_eof(b->ep.in_fd, &b->eof_echo, &b->eof_echo_got);
            } else if (b->ep.in_fd >= 0) {
                b->inq_eof = true; /* once what is queued has gone in */
                flush_program_input(b);
            }
        } else if (type == CONSOLE_FRAME_INTERRUPT) {
            /* Empty: Ctrl-C for a program on pipes. One byte: a signal a
             * launch passes on (SIGTERM), for either kind of program. */
            int sig = len == 1 ? payload[0] : SIGINT;
            bool ok = len == 1 ? (sig == SIGTERM || sig == SIGINT) : !b->ep.pty;
            if (ok && !b->target_done && b->target > 0) (void)kill(-b->target, sig);
        } else if (type == CONSOLE_FRAME_DETACH) {
            /* The detach keys let go of the innermost attach first: with an
             * attach client at the front of this terminal they are its, and
             * ours stays. */
            if (!forward_detach(b)) return 1;
        }
        memmove(c->pending, c->pending + frame_len, c->pending_len - frame_len);
        c->pending_len -= frame_len;
    }
    return 0;
}

/* Until CONSOLE_ATTACH_MAGIC_LEN bytes decide the mode, input is buffered; a
 * magic prefix selects framed mode, anything else replays as raw passthrough.
 * Returns nonzero to drop the client (1 = clean detach frame). */
static int process_attach_input(struct broker *b, struct attach_client *c, const unsigned char *buf, size_t n) {
    if (n == 0) {
        return 0;
    }
    if (c->decided && !c->framed) {
        return attach_input(b, buf, n);
    }
    if (c->pending_len + n > sizeof(c->pending)) {
        if (c->decided) {
            errno = EOVERFLOW;
            return -1;
        }
        c->decided = true;
        if (c->pending_len > 0 && attach_input(b, c->pending, c->pending_len) != 0) {
            return -1;
        }
        c->pending_len = 0;
        return attach_input(b, buf, n);
    }
    memcpy(c->pending + c->pending_len, buf, n);
    c->pending_len += n;
    if (!c->decided) {
        size_t cmp = c->pending_len < CONSOLE_ATTACH_MAGIC_LEN ? c->pending_len : CONSOLE_ATTACH_MAGIC_LEN;
        bool split = b->split_output && memcmp(c->pending, CONSOLE_ATTACH_SPLIT, cmp) == 0;
        if (memcmp(c->pending, CONSOLE_ATTACH_MAGIC, cmp) != 0 && !split) {
            c->decided = true;
            if (attach_input(b, c->pending, c->pending_len) != 0) {
                return -1;
            }
            c->pending_len = 0;
            return 0;
        }
        if (c->pending_len < CONSOLE_ATTACH_MAGIC_LEN) {
            return 0;
        }
        c->decided = true;
        c->framed = true;
        c->split_output = split;
        c->pending_len -= CONSOLE_ATTACH_MAGIC_LEN;
        memmove(c->pending, c->pending + CONSOLE_ATTACH_MAGIC_LEN, c->pending_len);
    }
    return process_framed(b, c);
}

static int emit_chat(void *context, const void *bytes, size_t len) {
    struct attach_client *c = context;
    return backmux_console_emit_output(c->output, c->split_output || c->pane_v2,
                                       BACKMUX_OUTPUT_TERMINAL, bytes, len);
}

static int send_frame(struct broker *b, struct attach_client *c, int64_t now) {
    b->frame_ms = now;
    return chat_render(b->chat, now, c, emit_chat);
}

/* Only the first pipe client receives output logged before it attached. */
static int replay_attach(struct broker *b, struct attach_client *c) {
    if (b->replayed) return 0;
    b->replayed = true;
    bool framed = c->split_output || c->pane_v2;
    if (backmux_console_replay_output(c->output, framed, b->log_path, b->log_start) != 0) return -1;
    return backmux_broker_replay_pending(c->output, framed, b->log_mask, b->ep.pty);
}

/* The screen as a repaint for a raw attach client. */
static int repaint_raw(struct broker *b, struct attach_client *c) {
    struct backmux_snapshot snap;
    if (take_snapshot(b, &snap) != 0) return -1;
    char *buf = NULL;
    size_t len = 0, cap = 0;
    int rc = backmux_snapshot_repaint(&snap, &buf, &len, &cap);
    backmux_snapshot_free(&snap);
    if (rc == 0) rc = backmux_console_emit_output(c->output, c->split_output || c->pane_v2, BACKMUX_OUTPUT_TERMINAL, buf, len);
    free(buf);
    return rc;
}

static int repaint_attach(struct broker *b, struct attach_client *c) {
    if (!b->ep.pty || c->stream) return replay_attach(b, c);
    struct backmux_screen_modes modes;
    backmux_screen_modes(b->screen, &modes);
    if (c->pane && modes.alt_screen &&
        backmux_console_emit_output(c->output, c->split_output || c->pane_v2, BACKMUX_OUTPUT_TERMINAL, "\033[?1049h", 8) != 0)
        return -1;
    if (b->chat) {
        int rows = 0, cols = 0;
        int64_t now = now_ms();
        backmux_screen_size(b->screen, &rows, &cols);
        chat_attached(b->chat, rows, cols, now);
        return send_frame(b, c, now);
    }
    return repaint_raw(b, c);
}

/* ---- control clients: one request, one reply ---------------------------- */

enum control_phase { CTL_SNIFF = 0, CTL_READING, CTL_WAITING, CTL_MSG, CTL_NESTED, CTL_EXEC };

struct wait_request {
    int64_t start_ms;
    int64_t deadline_ms; /* 0 = no timeout */
    uint32_t idle_ms;    /* 0 = no idle condition */
    bool has_since;
    uint64_t since;
    bool want_exit;
    bool has_match;
    bool match_regex;
    char *match;         /* literal text, or the regex source */
    regex_t re;
    bool re_ok;
};

struct control_client {
    int output;
    int fd; /* -1 = free slot */
    enum control_phase phase;
    int64_t accepted_ms;
    int64_t active_ms; /* CTL_READING: when its last bytes arrived */
    uint64_t gen;   /* distinguishes reuses of this slot */
    pid_t peer_pid; /* 0 = unknown */
    unsigned char *buf;
    size_t len, cap;
    struct wait_request wait;
    unsigned char nest_keys[BACKMUX_TERM_DETACH_MAX_KEYS]; /* CTL_NESTED: that client's detach keys */
    size_t nest_nkeys;
};

static void drop_control(struct control_client *c) {
    if (c->fd >= 0) {
        if (c->output != c->fd) close(c->output);
        close(c->fd);
    }
    free(c->buf);
    free(c->wait.match);
    if (c->wait.re_ok) regfree(&c->wait.re);
    memset(c, 0, sizeof(*c));
    c->fd = -1;
}

/* Reply = be32 length + (header text [+ binary body]); the client is then closed. */
static void control_reply_parts(struct control_client *c, const char *header, const void *body, size_t body_len,
                                const void *extra, size_t extra_len) {
    size_t hl = strlen(header);
    unsigned char len[4];
    console_store_be32(len, (uint32_t)(hl + body_len + extra_len));
    if (backmux_console_write_wait(c->output, len, 4) == 0 && backmux_console_write_wait(c->output, header, hl) == 0 &&
        (!body_len || backmux_console_write_wait(c->output, body, body_len) == 0) && extra_len)
        (void)backmux_console_write_wait(c->output, extra, extra_len);
    drop_control(c);
}

static void control_reply(struct control_client *c, const char *header, const void *body, size_t body_len) {
    control_reply_parts(c, header, body, body_len, NULL, 0);
}

static void control_replyf(struct control_client *c, const char *fmt, ...) {
    char msg[512];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(msg, sizeof(msg), fmt, ap);
    va_end(ap);
    control_reply(c, msg, NULL, 0);
}

static void pump_shell_exec(struct broker *b) {
    struct backmux_shell_result result;
    backmux_shell_exec_pump(b->shell_exec);
    if (!backmux_shell_exec_result(b->shell_exec, &result)) return;
    struct control_client *c = result.client;
    if (!c || c->fd < 0 || c->gen != result.generation) return;
    if (result.error) control_replyf(c, "error %s\n", result.error);
    else {
        char header[80];
        snprintf(header, sizeof(header), "ok status=%d stdout=%zu\n", result.status, result.out_size);
        control_reply_parts(c, header, result.out, result.out_size, result.err, result.err_size);
    }
}

/* "nested keys=<hex>": an attach client running in this process's terminal (it
 * must be in our program's session) is attached to some other process. The
 * connection is kept, unanswered, until that client goes. */
static void handle_nested(struct broker *b, struct control_client *c, const char *args) {
    const char *v = backmux_console_kv_get(args, "keys");
    size_t n = 0;
    for (; v && n < sizeof(c->nest_keys) && backmux_console_hex_value((unsigned char)v[2 * n]) >= 0 &&
           backmux_console_hex_value((unsigned char)v[2 * n + 1]) >= 0; n++)
        c->nest_keys[n] = (unsigned char)(backmux_console_hex_value((unsigned char)v[2 * n]) << 4 | backmux_console_hex_value((unsigned char)v[2 * n + 1]));
    pid_t ours = b->target > 0 ? getsid(b->target) : -1;
    if (n == 0 || c->peer_pid <= 0 || ours <= 0 || getsid(c->peer_pid) != ours) {
        drop_control(c);
        return;
    }
    c->nest_nkeys = n;
    c->phase = CTL_NESTED;
}

/* An attach client nested in this terminal, and at the front of it (in the
 * PTY's foreground process group, so what is typed is its to read): type
 * its detach keys, and it detaches from the process it is attached to. False
 * when there is none. */
static bool forward_detach(struct broker *b) {
    /* Nesting needs a terminal to be nested in: only a PTY has a front. */
    if (!b->ctl || b->target_done || !b->ep.pty || b->ep.in_fd < 0) return false;
    pid_t front = tcgetpgrp(b->ep.in_fd);
    struct control_client *pick = NULL;
    for (int i = 0; i < BROKER_MAX_CONTROL; i++) {
        struct control_client *c = &b->ctl[i];
        if (c->fd < 0 || c->phase != CTL_NESTED) continue;
        /* (where the PTY will not say who is in front, the newest one is) */
        if (front > 0 ? getpgid(c->peer_pid) == front : (!pick || c->gen > pick->gen)) pick = c;
    }
    if (!pick) return false;
    (void)backmux_write_all(b->ep.in_fd, pick->nest_keys, pick->nest_nkeys);
    return true;
}

static void handle_peek(struct broker *b, struct control_client *c, const char *args) {
    bool alt = strstr(args, "alt=1") != NULL;
    unsigned char *blob = alt ? b->last_alt : NULL;
    size_t blob_len = alt ? b->last_alt_len : 0;
    if (!alt) {
        struct backmux_snapshot snap;
        if (take_snapshot(b, &snap) == 0) {
            int rc = backmux_snapshot_serialize(&snap, &blob, &blob_len);
            backmux_snapshot_free(&snap);
            if (rc != 0) blob = NULL;
        }
    }
    if (!blob) {
        control_replyf(c, alt ? "error no completed alternate-screen snapshot is available\n" : "error out of memory\n");
        return;
    }
    bus_activity(b->store, b->run_id, NULL, b->fifo_writer >= 0 ? b->attached->peer_pid : -1);
    control_reply(c, "ok\n", blob, blob_len);
    if (!alt) free(blob);
}

static void handle_send(struct broker *b, struct control_client *c, char *ops) {
    b->last_send_ms = now_ms();
    uint64_t seq = b->output_seq;
    bool mouse_off = false, mouse_clamped = false;
    struct bus_mouse mouse = {0};
    if (b->target_done) {
        control_replyf(c, "error the process has ended\n");
        return;
    }
    if (b->inq_len >= 3u * BACKMUX_CONSOLE_MAX_REQUEST) {
        control_replyf(c, "error the process input queue is full\n");
        return;
    }
    for (char *line = ops; line && *line;) {
        char *nl = strchr(line, '\n');
        if (nl) *nl = '\0';
        char *arg = strchr(line, ' ');
        if (arg) *arg++ = '\0';
        if (!strcmp(line, "text") || !strcmp(line, "paste")) {
            ssize_t n = arg ? backmux_console_hex_decode(arg) : -1;
            if (n < 0) {
                control_replyf(c, "error malformed %s\n", line);
                return;
            }
            if (line[0] == 'p') {
                backmux_screen_send_paste(b->screen, arg, (size_t)n);
                flush_screen_output(b);
            } else if (n > 0 && program_write(b, arg, (size_t)n) != 0) {
                control_replyf(c, "error could not queue input: %s\n", strerror(errno));
                return;
            }
        } else if (!strcmp(line, "key")) {
            if (!arg || backmux_screen_send_key(b->screen, arg) != 0) {
                control_replyf(c, "error unknown key '%s'\n", arg ? arg : "");
                return;
            }
            flush_screen_output(b);
        } else if (!strcmp(line, "mouse")) {
            char action[32];
            int button = 1, row = 0, col = 0;
            if (!arg || sscanf(arg, "%31s %d %d %d", action, &button, &row, &col) != 4) {
                control_replyf(c, "error malformed mouse\n");
                return;
            }
            int mr = backmux_screen_send_mouse(b->screen, action, button, row, col);
            if (mr < 0) {
                control_replyf(c, "error unknown mouse action '%s'\n", action);
                return;
            }
            if (mr == 1) mouse_off = true;
            if (mr == 2) mouse_clamped = true;
            bus_mouse_add(&mouse, action, col, row);
            b->have_mouse = true;
            b->mouse_row = (uint16_t)(row < 0 ? 0 : row);
            b->mouse_col = (uint16_t)(col < 0 ? 0 : col);
            flush_reports(b, true);
        } else if (*line) {
            control_replyf(c, "error unknown send operation '%s'\n", line);
            return;
        }
        line = nl ? nl + 1 : NULL;
    }
    bus_activity(b->store, b->run_id, &mouse, b->fifo_writer >= 0 ? b->attached->peer_pid : -1);
    control_replyf(c, "ok seq=%" PRIu64 "%s%s\n", seq, mouse_off ? " mouse=off" : "",
                   mouse_clamped ? " mouse=clamped" : "");
}

static void handle_resize(struct broker *b, struct control_client *c, const char *args) {
    const char *r = backmux_console_kv_get(args, "rows"), *k = backmux_console_kv_get(args, "cols");
    int rows = r ? atoi(r) : 0, cols = k ? atoi(k) : 0;
    if (b->target_done) {
        control_replyf(c, "error the process has ended\n");
        return;
    }
    if (!backmux_term_size_valid(cols, rows)) {
        control_replyf(c, "error size must be 1-%d columns and rows\n", BACKMUX_TERM_MAX_DIM);
        return;
    }
    uint64_t tk = 0;
    bool need_apply = !b->capture.tap || bm_broker_tap_begin_fixed_resize(b->capture.tap, (uint16_t)rows, (uint16_t)cols, &tk);
    if (need_apply && apply_size_ticket(b, rows, cols, true, tk, false) != 0)
        control_replyf(c, "error cannot resize the terminal: %s\n", strerror(errno));
    else {
        b->size_by_agent = true;
        if (!need_apply) sync_attached_pane_size(b, b->attached, false);
        control_replyf(c, "ok rows=%d cols=%d\n", rows, cols);
    }
}

static void handle_signal(struct broker *b, struct control_client *c, const char *args) {
    const char *err = backmux_broker_signal_target(args, b->relay, b->target, b->target_done);
    control_replyf(c, "%s", err ? err : "ok\n");
}

static char *screen_text(struct broker *b) {
    struct backmux_snapshot snap;
    if (backmux_screen_snapshot(b->screen, &snap) != 0) return NULL;
    char *text = backmux_snapshot_search_text(&snap);
    backmux_snapshot_free(&snap);
    return text;
}

static bool text_matches(const char *text, struct wait_request *w) {
    if (!text) return false;
    return w->match_regex ? (w->re_ok && regexec(&w->re, text, 0, NULL, 0) == 0) : strstr(text, w->match) != NULL;
}

static bool screen_matches(struct broker *b, struct wait_request *w) {
    char *text = screen_text(b);
    bool hit = text_matches(text, w);
    free(text);
    if (!hit && b->pipe_lines) {
        char *pending = backmux_broker_pipe_pending_text(b->pipe_lines, b->secret_masker);
        hit = text_matches(pending, w);
        free(pending);
    }
    return hit;
}

static void handle_wait(struct control_client *c, const char *args) {
    struct wait_request *w = &c->wait;
    memset(w, 0, sizeof(*w));
    w->start_ms = now_ms();
    const char *v;
    if ((v = backmux_console_kv_get(args, "idle"))) w->idle_ms = (uint32_t)strtoul(v, NULL, 10);
    if ((v = backmux_console_kv_get(args, "timeout"))) {
        long t = strtol(v, NULL, 10);
        if (t > 0) w->deadline_ms = w->start_ms + t;
    }
    if ((v = backmux_console_kv_get(args, "since"))) {
        w->has_since = true;
        w->since = strtoull(v, NULL, 10);
    }
    if ((v = backmux_console_kv_get(args, "exit"))) w->want_exit = *v == '1';
    if ((v = backmux_console_kv_get(args, "regex"))) w->match_regex = *v == '1';
    if ((v = backmux_console_kv_get(args, "match"))) {
        size_t vl = strcspn(v, " \n");
        w->match = strndup(v, vl);
        if (!w->match || backmux_console_hex_decode(w->match) < 0) {
            control_replyf(c, "error malformed match\n");
            return;
        }
        w->has_match = true;
        if (w->match_regex) {
            int rc = regcomp(&w->re, w->match, REG_EXTENDED | REG_NOSUB | REG_NEWLINE);
            if (rc != 0) {
                char err[128];
                regerror(rc, &w->re, err, sizeof(err));
                control_replyf(c, "error invalid regular expression: %s\n", err);
                return;
            }
            w->re_ok = true;
        }
    }
    c->phase = CTL_WAITING;
}

static int64_t quiet_since(const struct broker *b, const struct wait_request *w) {
    /* Without --since, silence counts only from when the wait began, so a
     * reply to input sent just before the wait is still awaited. */
    if (w->has_since || b->last_output_ms > w->start_ms) return b->last_output_ms;
    return w->start_ms;
}

/* Check one waiter; replies (and frees the slot) when a condition holds. */
static void check_wait(struct broker *b, struct control_client *c, int64_t now) {
    struct wait_request *w = &c->wait;
    /* With --since, a match counts only on a screen changed after SEQ:
     * text that was already there is not an answer to what was just sent. */
    bool match_fresh = !w->has_since || b->output_seq > w->since;
    if (w->has_match && match_fresh && screen_matches(b, w)) {
        control_replyf(c, "ok reason=match seq=%" PRIu64 "\n", b->output_seq);
        return;
    }
    if (b->target_done) {
        bool asked = w->want_exit || (!w->has_match && !w->idle_ms);
        control_replyf(c, "%s reason=exit seq=%" PRIu64 " exit_code=%d\n", asked ? "ok" : "ended", b->output_seq,
                       exit_code_of(b->target_status));
        return;
    }
    if (w->idle_ms) {
        /* Settled means drawn, then quiet: silence before the program's first
         * output (or, with --since, before fresh output) never counts. */
        bool fresh = w->has_since ? b->output_seq > w->since : b->output_seq > 0;
        if (fresh && now - quiet_since(b, w) >= (int64_t)w->idle_ms) {
            control_replyf(c, "ok reason=idle seq=%" PRIu64 "\n", b->output_seq);
            return;
        }
    }
    if (w->deadline_ms && now >= w->deadline_ms) {
        control_replyf(c, "timeout seq=%" PRIu64 "\n", b->output_seq);
    }
}

/* Milliseconds until this waiter could next change state by time alone. */
static int64_t wait_due_in(const struct broker *b, const struct control_client *c, int64_t now) {
    const struct wait_request *w = &c->wait;
    int64_t due = INT64_MAX;
    bool fresh = w->has_since ? b->output_seq > w->since : b->output_seq > 0;
    if (w->idle_ms && fresh) due = quiet_since(b, w) + w->idle_ms - now;
    if (w->deadline_ms && w->deadline_ms - now < due) due = w->deadline_ms - now;
    return due < 0 ? 0 : due;
}

static void handle_msg(struct broker *b, struct control_client *c, const char *args, char *body) {
    if (b->target_done) {
        control_replyf(c, "error the process has ended\n");
        return;
    }
    int64_t now = now_ms();
    int recent = 0;
    for (int i = 0; i < BROKER_MSG_RATE; i++)
        if (b->sent_ms[i] && now - b->sent_ms[i] < 60000) recent++;
    if (recent >= BROKER_MSG_RATE) {
        control_replyf(c, "error rate limit: %d messages a minute to one process\n", BROKER_MSG_RATE);
        return;
    }
    int slot = -1;
    for (int i = 0; i < BROKER_MAX_MSGS && slot < 0; i++)
        if (!b->msgs[i].used) slot = i;
    if (slot < 0) {
        control_replyf(c, "error too many undelivered messages\n");
        return;
    }
    char *nl = strchr(body, '\n');
    if (nl) *nl = '\0';
    ssize_t blen = backmux_console_hex_decode(body);
    if (blen < 0) {
        control_replyf(c, "error malformed message\n");
        return;
    }
    struct pending_msg *m = &b->msgs[slot];
    memset(m, 0, sizeof(*m));
    const char *v = backmux_console_kv_get(args, "from");
    if (v) {
        size_t vl = strcspn(v, " ");
        if (vl > 0 && vl < sizeof(m->claim)) {
            memcpy(m->claim, v, vl);
            m->claim[vl] = '\0';
            /* Only an id, a process name, or either @machine (over a link)
             * counts as a claim: anything else (spaces, newlines, control
             * bytes) would end up in the .msgs log and the typed header,
             * where it could forge a line. */
            ssize_t cl = backmux_console_hex_decode(m->claim);
            m->has_claim = cl > 0 && (size_t)cl == strlen(m->claim) &&
                           (backmux_valid_id_prefix(m->claim) || backmux_valid_alias(m->claim) || backmux_valid_at_machine(m->claim));
            if (!m->has_claim) m->claim[0] = '\0';
        }
    }
    /* op=1: the sender runs outside any process and its replies go to an inbox
     * under this name (runtime/inbox.c). Only a process name's shape is taken:
     * the header shows it and a reply addresses it. A sender on another
     * machine is addressed the same way, by its name@machine. */
    m->operator = m->has_claim && (backmux_valid_at_machine(m->claim) ||
                                   ((v = backmux_console_kv_get(args, "op")) && *v == '1' && backmux_valid_alias(m->claim)));
    m->text = malloc((size_t)blen + 1);
    if (!m->text) {
        control_replyf(c, "error out of memory\n");
        return;
    }
    memcpy(m->text, body, (size_t)blen);
    m->len = backmux_strip_controls(m->text, (size_t)blen);
    m->text[m->len] = '\0';
    m->used = true;
    m->submit = !((v = backmux_console_kv_get(args, "submit")) && *v == '0');
    m->safe = ((v = backmux_console_kv_get(args, "safe")) && *v == '1');
    m->start_ms = now;
    m->waiter = c;
    m->waiter_gen = c->gen;
    b->sent_ms[b->sent_idx] = now;
    b->sent_idx = (b->sent_idx + 1) % BROKER_MSG_RATE;
    c->phase = CTL_MSG;
}

/* Root brokers preserve the log owner on sidecar files. */

/* <id>.msgs beside <id>.log: one line per delivered message, "ID UNIXTIME
 * FROMCALL SENDER HEXTEXT" - the process's message history (backmux msg
 * --received). FROMCALL is 1 when the sender is a process. */
static int record_received(struct broker *b, const struct pending_msg *m, const char *from, char id[7]) {
    size_t ll = b->log_path ? strlen(b->log_path) : 0;
    if (ll < 5 || strcmp(b->log_path + ll - 4, ".log") != 0) return EINVAL;
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%.*s.msgs", (int)(ll - 4), b->log_path) != 0) return ENAMETOOLONG;
    size_t len = 0;
    char *line = backmux_broker_format_msg_line(b->secret_masker, "000000", from != NULL, from, m->text, m->len, &len);
    if (!line) return EIO;
    int fd = open(path, O_RDWR | O_APPEND | O_CREAT | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK, 0600);
    int err = errno;
    if (fd >= 0) {
        backmux_broker_own_like_log(b->logfd, fd);
        err = bm_terminal_message_append(&b->msg_history, fd, line, len);
        if (!err) {
            memcpy(id, line, 6);
            id[6] = '\0';
        }
    }
    free(line);
    return err;
}

static void reply_msg_waiter(struct pending_msg *m, const char *id, const char *kind) {
    struct control_client *w = m->waiter;
    if (w && w->fd >= 0 && w->gen == m->waiter_gen && w->phase == CTL_MSG)
        control_replyf(w, "ok %s id=%s\n", kind ? kind : "delivered", id);
    m->waiter = NULL;
}
static void msg_fail(struct pending_msg *m, int err) {
    struct control_client *w = m->waiter;
    if (w && w->fd >= 0 && w->gen == m->waiter_gen && w->phase == CTL_MSG)
        control_replyf(w, "error cannot record message: %s\n", strerror(err));
    free(m->text); memset(m, 0, sizeof(*m));
}
static void sync_queued_badge(const struct broker *b) {
    if (!b->typing || !b->store || !b->run_id) {
        return;
    }
    uint16_t n = 0;
    for (int i = 0; i < BROKER_MAX_MSGS; i++) {
        if (b->msgs[i].used && b->msgs[i].recorded && n < UINT16_MAX) {
            n++;
        }
    }
    bm_pty_queued_sync(b->store->console_dir, b->run_id, n);
}
static void msg_done(struct broker *b, struct pending_msg *m, const char *id, const char *kind) {
    reply_msg_waiter(m, id, kind); free(m->text); memset(m, 0, sizeof(*m)); sync_queued_badge(b);
}
static bool msg_is_inbox(const struct broker *b, const struct pending_msg *m) {
    return !b->chat && m->safe && !backmux_agent_accepts_input(b->ep.pty ? b->ep.in_fd : -1, b->target);
}

static bool foreground_agy(struct broker *b) {
    char name[AGENT_NAME_MAX];
    return b->ep.pty && b->ep.in_fd >= 0 &&
           backmux_agent_in_foreground(b->ep.in_fd, b->target, name, sizeof(name)) &&
           (!strcmp(name, "agy") || !strcmp(name, "antigravity"));
}

static void agy_redraw(struct broker *b) {
    char *text = screen_text(b);
    bool send = bm_agy_update(&b->agy_delivery, text);
    free(text);
    if (send && foreground_agy(b) && backmux_screen_send_key(b->screen, "M-m") == 0)
        flush_screen_output(b);
}

static void deliver_msg(struct broker *b, struct pending_msg *m, const char *from, const char *sender_id) {
    char id[7], header[600];
    bool inbox = msg_is_inbox(b, m);
    struct backmux_screen_modes modes = {0};
    if (!b->chat && !inbox) backmux_screen_modes(b->screen, &modes);
    size_t flen = 0;
    char *full = (!b->chat && !inbox)
        ? backmux_msg_format_pty(b->store, b->run_id, from, m->text, m->len, modes.bracketed_paste, header, sizeof(header), &flen)
        : NULL;
    int err = (!b->chat && !inbox && !full) ? ENOMEM : 0;
    if (!err) err = m->recorded ? (memcpy(id, m->recorded_id, sizeof(id)), 0) : record_received(b, m, from, id);
    if (err) { free(full); msg_fail(m, err); return; }
    if (b->chat || inbox) {
        if (b->chat) chat_inbound(b->chat, from ? sender_id : NULL, from, m->operator, m->text, m->len);
        msg_done(b, m, id, inbox ? "inbox" : "delivered");
        return;
    }
    if (modes.bracketed_paste) {
        backmux_screen_send_paste(b->screen, full, flen);
        flush_screen_output(b);
    } else (void)program_write(b, full, flen);
    free(full);
    /* Enter: a carriage return on a PTY (its terminal makes it a newline), the
     * newline itself for a program on pipes. */
    if (m->submit && program_write(b, b->ep.pty ? "\r" : "\n", 1) == 0 && foreground_agy(b)) {
        char *text = screen_text(b);
        bm_agy_update(&b->agy_delivery, NULL);
        if (text) b->agy_delivery = bm_agy_submit(header, text);
        free(text);
    }
    msg_done(b, m, id, "delivered");
}

static struct pending_msg *oldest_msg(struct broker *b) {
    struct pending_msg *oldest = NULL;
    for (int i = 0; i < BROKER_MAX_MSGS; i++)
        if (b->msgs[i].used && (!oldest || b->msgs[i].start_ms < oldest->start_ms)) oldest = &b->msgs[i];
    return oldest;
}
static void pump_msgs(struct broker *b, int64_t now) {
    struct pending_msg *oldest = oldest_msg(b);
    if (!oldest || b->target_done) return;
    /* Name the sender at delivery: by now a just-launched sender's record
     * exists. If it still has none, give it up to 2 s before deciding. */
    const char *dir = b->store ? b->store->record_dir : NULL;
    char label[BACKMUX_AT_MACHINE_MAX] = "", sender_id[BACKMUX_AT_MACHINE_MAX] = "";
    int found = 0;
    if (oldest->operator) {
        /* an operator has no record to look up: its name is its address */
        found = 1;
        snprintf(label, sizeof(label), "%.*s", (int)sizeof(label) - 1, oldest->claim);
        snprintf(sender_id, sizeof(sender_id), "%.*s", (int)sizeof(sender_id) - 1, oldest->claim);
    } else if (oldest->has_claim) {
        found = backmux_broker_resolve_sender(dir, oldest->claim, label, sizeof(label), sender_id);
    }
    if (found == -1 && now - oldest->start_ms < BROKER_MSG_SENDER_GRACE_MS) {
        if (b->sender_fd < 0 && (b->sender_fd = backmux_broker_sender_watch_fd(&b->sender_watch, dir)) >= 0)
            found = backmux_broker_resolve_sender(dir, oldest->claim, label, sizeof(label), sender_id); /* armed, then looked again */
        b->sender_due = oldest->start_ms + BROKER_MSG_SENDER_GRACE_MS;
        if (found == -1) return;
    }
    if (b->sender_fd >= 0) backmux_event_watch_close(&b->sender_watch);
    b->sender_fd = -1;
    b->sender_due = 0;
    if (b->typing && !msg_is_inbox(b, oldest) && bm_pty_typing_delay_ms(b->typing, now, b->pty_msg_hold_ms) > 0) {
        if (!oldest->recorded) {
            int err = record_received(b, oldest, found == 1 ? label : NULL, oldest->recorded_id);
            if (!err) oldest->recorded = true, reply_msg_waiter(oldest, oldest->recorded_id, "queued"), sync_queued_badge(b);
            else msg_fail(oldest, err);
        }
        return;
    }
    deliver_msg(b, oldest, found == 1 ? label : NULL, sender_id);
}

static int64_t msgs_due_in(struct broker *b, int64_t now) {
    struct pending_msg *oldest = oldest_msg(b);
    if (!oldest) return INT64_MAX;
    if (!b->sender_due) {
        if (b->typing && !msg_is_inbox(b, oldest)) return bm_pty_typing_delay_ms(b->typing, now, b->pty_msg_hold_ms);
        return 0;
    }
    int64_t due = b->sender_due - now;
    if (b->sender_fd < 0 && due > 50) due = 50;
    return due < 0 ? 0 : due;
}

static void dispatch_control(struct broker *b, struct control_client *c) {
    char *req = (char *)c->buf + 4;
    char *nl = strchr(req, '\n');
    char *rest = nl ? nl + 1 : req + strlen(req);
    if (nl) *nl = '\0';
    char *args = strchr(req, ' ');
    if (args) *args++ = '\0';
    else args = req + strlen(req);
    if (!strcmp(req, "peek")) handle_peek(b, c, args);
    else if (!strcmp(req, "send")) handle_send(b, c, rest);
    else if (!strcmp(req, "resize")) handle_resize(b, c, args);
    else if (!strcmp(req, "size_state")) { backmux_broker_reply_size_state(b->capture.tap, c->output); drop_control(c); }
    else if (!strcmp(req, "signal")) handle_signal(b, c, args);
    else if (!strcmp(req, "msg")) handle_msg(b, c, args, rest);
    else if (!strcmp(req, "nested")) handle_nested(b, c, args);
    else if (!strcmp(req, "input_source")) control_replyf(c, "ok send_age=%lld attach_age=%lld\n", (long long)(b->last_send_ms ? now_ms() - b->last_send_ms : -1), (long long)(b->last_attach_ms ? now_ms() - b->last_attach_ms : -1));
    else if (!strcmp(req, "exec")) {
        const char *error = b->inq_len ? "shell input is pending" :
            backmux_shell_exec_submit(b->shell_exec, b->target, b->ep.in_fd, type_into_shell, b, !strcmp(args, "detach"), rest, c, c->gen);
        if (error) control_replyf(c, "error %s\n", error);
        else c->phase = CTL_EXEC;
    } else if (!strcmp(req, "run")) { /* the helper backmux exec typed into the shell */
        char *reply = backmux_shell_exec_control(b->shell_exec, args, rest);
        if (reply) control_reply(c, reply, NULL, 0);
        free(reply);
        pump_shell_exec(b); /* a status ends the execution: reply to exec now */
    } else if (!strcmp(req, "wait")) { handle_wait(c, args); if (c->fd >= 0) check_wait(b, c, now_ms()); }
    else control_replyf(c, "error unknown request '%s'\n", req);
}

/* Read what is available; dispatch once the length-prefixed request is whole. */
static void read_control(struct broker *b, struct control_client *c) {
    if (c->phase == CTL_WAITING || c->phase == CTL_MSG || c->phase == CTL_NESTED || c->phase == CTL_EXEC) {
        char sink[256];
        ssize_t n = read(c->fd, sink, sizeof(sink));
        if (n == 0 || (n < 0 && errno != EAGAIN && errno != EINTR)) drop_control(c);
        return;
    }
    /* Drain readable data because macOS FIFO wakeups can miss partial writes. */
    for (;;) {
        if (c->cap - c->len < 4096) {
            size_t cap = c->cap ? c->cap * 2 : 8192;
            unsigned char *p = realloc(c->buf, cap + 1);
            if (!p) {
                drop_control(c);
                return;
            }
            c->buf = p;
            c->cap = cap;
        }
        ssize_t n = read(c->fd, c->buf + c->len, c->cap - c->len);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0 && errno == EAGAIN) return;
        if (n <= 0) {
            drop_control(c);
            return;
        }
        c->len += (size_t)n;
        c->active_ms = now_ms();
        if (c->len < 4) continue;
        uint32_t want = console_load_be32(c->buf);
        if (want > BACKMUX_CONSOLE_MAX_REQUEST) {
            control_replyf(c, "error request too large\n");
            return;
        }
        if (c->len < 4 + (size_t)want) continue;
        c->buf[4 + want] = '\0';
        dispatch_control(b, c);
        return;
    }
}

/* Recall's initial input (a rebuilt shell's environment source and workload)
 * is typed once the shell is at its prompt: when its line editor takes the
 * terminal out of canonical mode (bash, zsh, fish), or after a moment for a
 * shell that reads lines in canonical mode (dash, sh). Why wait: input typed
 * ahead in canonical mode is cut at the line discipline's limit (4095 bytes
 * on Linux), so a long workload would arrive cut. */
static void deliver_initial_input(struct broker *b, int64_t now) {
    if (!b->initial_input) return;
    struct termios t;
    bool raw = b->ep.pty && tcgetattr(b->ep.in_fd, &t) == 0 && !(t.c_lflag & ICANON);
    if (!raw && now < b->initial_due_ms) return;
    if (program_write(b, b->initial_input, strlen(b->initial_input)) != 0) {
        char message[256];
        snprintf(message, sizeof(message), "Backmux could not submit terminal restoration input. %s\n", strerror(errno));
        backmux_broker_log_write(b->logfd, b->output_index, &b->capture, b->secret_masker, &b->log_mask[1], BACKMUX_OUTPUT_STDERR, message, strlen(message));
    }
    b->initial_input = NULL;
}

/* ---- the last full-screen frame -------------------------------------------- */

static void keep_alt_frame(void *context) {
    struct broker *b = context;
    struct backmux_snapshot snap;
    unsigned char *blob = NULL;
    size_t len = 0;
    if (take_snapshot(b, &snap) != 0 ||
        backmux_broker_serialize_snapshot(&snap, b->secret_masker, &blob, &len) != 0) return;
    free(b->last_alt);
    b->last_alt = blob;
    b->last_alt_len = len;
}

static void feed_screen(void *context, const char *buf, size_t n) {
    struct broker *b = context;
    backmux_broker_feed_screen(b->screen, b->ep.pty, buf, n);
}

/* ---- the final frame ----------------------------------------------------- */

/* <id>.screen beside <id>.log: the last screen, for backmux screenshot after exit;
 * <id>.altscreen: the last full-screen frame, for backmux screenshot --last-alt. */
static void write_final_screen(struct broker *b) {
    struct backmux_snapshot snap;
    unsigned char *blob = NULL;
    size_t blob_len = 0;
    if (take_snapshot(b, &snap) != 0) return;
    if (backmux_broker_serialize_snapshot(&snap, b->secret_masker, &blob, &blob_len) == 0)
        backmux_broker_write_beside_log(b->store, b->run_id, b->log_path, b->logfd, ".screen", blob, blob_len);
    free(blob);
    if (b->last_alt)
        backmux_broker_write_beside_log(b->store, b->run_id, b->log_path, b->logfd, ".altscreen", b->last_alt, b->last_alt_len);
}

/* ---- the one serve loop ------------------------------------------------- */

/* A client that reaches a closed console reads the process's state from its record. Everything
 * named after the endpoint is removed here, once: a restart's broker reuses the path (socket.c). */
static void close_console(struct broker *b) {
    backmux_test_console_close_delay();
    if (b->sock_path && *b->sock_path) {
        backmux_remove_fifo_exchanges(b->sock_path); /* clients that died mid-handshake */
        unlink(b->sock_path);
    }
    b->sock_path = NULL;
    if (b->listener >= 0) close(b->listener);
    if (b->fifo_writer >= 0) close(b->fifo_writer);
    b->listener = b->fifo_writer = -1;
    backmux_test_console_close_delay();
}

static void reap_target(struct broker *b, bool block) {
    if (b->target_done || b->target <= 0) return;
    int st = 0;
    pid_t got;
    do {
        got = waitpid(b->target, &st, block ? 0 : WNOHANG);
    } while (got < 0 && errno == EINTR);
    if (got == b->target) {
        b->target_done = true;
        b->target_status = st;
    }
    if (got == b->target || (got < 0 && errno == ECHILD)) {
        b->target = -1;
        g_broker_forward_target = 0;
    }
}

/* A newer attach replaces the current client without stopping the program.
 * Keep nested attaches active: the terminal still has an attached client.
 * Returns false after releasing the previous connection. */
static bool console_taken(struct broker *b, struct attach_client *cl) {
    if (cl->fd < 0) return false;
    bm_broker_tap_console_detach(b->capture.tap);
    if (cl->output != cl->fd) close(cl->output);
    close(cl->fd);
    if (b->chat) chat_detached(b->chat);
    if (b->typing) bm_pty_typing_on_detach(b->typing);
    memset(cl, 0, sizeof(*cl));
    cl->fd = -1;
    return false;
}

/* Route a freshly accepted connection once its first bytes are readable:
 * control magic -> control request; anything else -> the attach client. */
static void sniff_connection(struct broker *b, struct control_client *c, struct attach_client *cl) {
    unsigned char head[CONSOLE_CONTROL_MAGIC_LEN];
    ssize_t n = recv(c->fd, head, sizeof(head), MSG_PEEK);
    if (n == 0 || (n < 0 && errno != EAGAIN && errno != EINTR)) {
        drop_control(c);
        return;
    }
    if (n <= 0) return;
    size_t cmp = (size_t)n < CONSOLE_CONTROL_MAGIC_LEN ? (size_t)n : CONSOLE_CONTROL_MAGIC_LEN;
    if (memcmp(head, CONSOLE_CONTROL_MAGIC, cmp) == 0) {
        if ((size_t)n < CONSOLE_CONTROL_MAGIC_LEN) return; /* the rest is coming */
        if (read(c->fd, head, sizeof(head)) != (ssize_t)sizeof(head)) {
            drop_control(c);
            return;
        }
        c->phase = CTL_READING;
        read_control(b, c);
        return;
    }
    (void)console_taken(b, cl); /* a newer attach takes the console */
    memset(cl, 0, sizeof(*cl));
    cl->fd = c->fd;
    cl->output = c->output;
    cl->peer_pid = c->peer_pid;
    cl->needs_repaint = true;
    bm_broker_tap_console_attach(b->capture.tap, NULL, NULL, NULL, NULL, NULL);
    c->fd = -1;
    drop_control(c);
}

/* b->target is our child: waitpid lifecycle, killed on cleanup. Never returns. */
static void broker_serve(struct broker *b) {
    /* The serve loop always ends in _exit, so no handler save/restore. */
    signal(SIGPIPE, SIG_IGN);

    static struct attach_client cl;
    memset(&cl, 0, sizeof(cl));
    cl.fd = -1;
    b->attached = &cl;
    /* Keep control slots stable while operations are pending. */
    static struct control_client ctl[BROKER_MAX_CONTROL];
    memset(ctl, 0, sizeof(ctl));
    for (int i = 0; i < BROKER_MAX_CONTROL; i++) ctl[i].fd = -1;
    b->ctl = ctl;
    b->last_output_ms = now_ms();
    backmux_event_watch_init(&b->sender_watch);
    b->sender_fd = -1;
    /* The program's exit wakes the loop (a pidfd, or a kqueue on macOS), armed before the first look. */
    struct backmux_event_watch ew;
    backmux_event_watch_init(&ew);
    bool capacity_waiters = false, exit_watched = b->target > 0 && backmux_event_watch_add_pid(&ew, b->target);
    while (1) {
        if (!b->target_done) reap_target(b, false);

        struct pollfd pfds[10 + BROKER_MAX_CONTROL + CHAT_MAX_OUTBOUND + 2];
        int ctl_idx[BROKER_MAX_CONTROL];
        nfds_t nfds = 0;
        pfds[nfds++] = (struct pollfd){.fd = b->eof_ms ? -1 : b->ep.out_fd, .events = POLLIN};
        pfds[nfds++] = (struct pollfd){.fd = b->ep.err_fd, .events = POLLIN};
        if (bm_broker_tap_backpressured(b->capture.tap)) pfds[0].fd = pfds[1].fd = -1;
        nfds_t listener_idx = nfds;
        pfds[nfds++] = (struct pollfd){.fd = b->listener, .events = POLLIN};
        nfds_t exit_idx = nfds, sender_idx = nfds + 1;
        bool watch_exit = exit_watched && !b->target_done && b->target > 0;
        pfds[nfds++] = (struct pollfd){.fd = !watch_exit ? -1 : ew.pid_fd >= 0 ? ew.pid_fd : ew.watch_fd, .events = POLLIN};
        pfds[nfds++] = (struct pollfd){.fd = b->sender_fd, .events = POLLIN};
        int client_idx = -1;
        if (cl.fd >= 0) {
            /* Poll for disconnects after the client closes its input. */
            client_idx = (int)nfds;
            /* (not read while its earlier input still waits for the program) */
            bool backmux_client = b->inq_len >= BROKER_INQ_HIGH;
            pfds[nfds++] = cl.input_closed ? (struct pollfd){.fd = cl.output, .events = 0}
                                           : (struct pollfd){.fd = cl.fd, .events = backmux_client ? 0 : POLLIN};
        }
        int inq_idx = -1;
        if (b->inq_len > 0 && b->ep.in_fd >= 0) {
            if (b->ep.pty && pfds[0].fd == b->ep.in_fd) {
                pfds[0].events |= POLLOUT;
                inq_idx = 0;
            } else {
                inq_idx = (int)nfds;
                pfds[nfds++] = (struct pollfd){.fd = b->ep.in_fd, .events = POLLOUT};
            }
        }
        int tap_idx = -1;
        int tap_fd = bm_broker_tap_fd(b->capture.tap);
        if (tap_fd >= 0) {
            tap_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = tap_fd, .events = b->inq_len >= BROKER_INQ_HIGH ? 0 : POLLIN};
        }
        int64_t now = now_ms();
        int64_t timeout = b->target_done || (!watch_exit && b->target > 0) ? 1000 : INT64_MAX;
        int64_t sync_due = backmux_screen_sync_due(b->screen, now);
        if (sync_due >= 0 && sync_due < timeout) timeout = sync_due;
        if (b->eof_ms && b->eof_ms + BROKER_SNIFF_MS - now < timeout) timeout = b->eof_ms + BROKER_SNIFF_MS - now;
        int64_t msg_due = msgs_due_in(b, now);
        if (msg_due < timeout) timeout = msg_due;
        /* Watch for the prompt: no event reports a terminal leaving canonical mode. */
        if (b->initial_input && timeout > 50) timeout = 50;
        for (int i = 0; i < BROKER_MAX_CONTROL; i++) {
            ctl_idx[i] = -1;
            /* One change wakes every client waiting for a free slot. */
            if (capacity_waiters && ctl[i].fd < 0) {
                (void)utimensat(AT_FDCWD, b->sock_path, NULL, AT_SYMLINK_NOFOLLOW);
                capacity_waiters = false;
            }
            if (ctl[i].fd < 0) continue;
            ctl_idx[i] = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = ctl[i].fd, .events = POLLIN};
            if (ctl[i].phase == CTL_WAITING) {
                int64_t due = wait_due_in(b, &ctl[i], now);
                if (due < timeout) timeout = due;
            } else if (ctl[i].phase == CTL_SNIFF || ctl[i].phase == CTL_READING) {
                int64_t due = ctl[i].phase == CTL_SNIFF ? ctl[i].accepted_ms + BROKER_READ_MS - now
                                                        : ctl[i].active_ms + BROKER_READ_MS - now;
#if defined(__APPLE__)
                /* macOS does not report a FIFO readable again while its writer
                 * is blocked mid-write: a request partly read is probed soon
                 * (the quiet pass below), not once a second. */
                if (b->fifo_writer >= 0 && ctl[i].phase == CTL_READING && ctl[i].len > 0 && due > 5) due = 5;
#endif
                if (due < timeout) timeout = due < 0 ? 0 : due;
            }
        }

        /* A backmux shell: its sends in flight, its timers, and the next frame
         * when one is owed sooner than the frame rate allows. */
        nfds_t chat_idx = nfds;
        int chat_nfds = 0;
        if (b->chat) {
            chat_nfds = chat_poll_fds(b->chat, pfds + nfds, CHAT_MAX_OUTBOUND + 2);
            nfds += (nfds_t)chat_nfds;
            int64_t due = chat_due_in(b->chat, now);
            if (due < timeout) timeout = due;
            if (cl.fd >= 0 && chat_wants_frame(b->chat)) {
                due = b->frame_ms + BROKER_FRAME_MS - now;
                if (due < timeout) timeout = due < 0 ? 0 : due;
            }
        }

        timeout = backmux_shell_exec_timeout(b->shell_exec, timeout);
#if defined(__APPLE__)
        if (b->fifo_writer >= 0 && timeout > 1000) timeout = 1000; /* FIFO hang-ups: the quiet pass below */
#endif
        int pr = poll(pfds, nfds, timeout < 0 ? 0 : timeout > INT_MAX ? -1 : (int)timeout);
        if (pr < 0) {
            if (errno == EINTR) {
                continue;
            }
            break;
        }
        if (sync_due > 0) (void)backmux_screen_sync_due(b->screen, now_ms());
        pump_shell_exec(b);
        bool quiet = pr == 0;
        if (pr > 0 && pfds[exit_idx].revents) reap_target(b, true); /* it has exited: no wait */
        if (pr > 0 && pfds[sender_idx].revents) (void)backmux_event_watch_drain(&b->sender_watch);
        if (b->chat) {
            if (pr > 0) chat_poll_done(b->chat, pfds + chat_idx, chat_nfds, now_ms());
            chat_tick(b->chat, now_ms());
        }
#if defined(__APPLE__)
        /* macOS poll() never reports end-of-file on a FIFO: on a quiet pass,
         * let the FIFO clients' (non-blocking) reads find out who hung up. */
        if (pr == 0 && b->fifo_writer >= 0) {
            for (int i = 0; i < BROKER_MAX_CONTROL; i++)
                if (ctl_idx[i] >= 0) pfds[ctl_idx[i]].revents = POLLIN;
            if (client_idx >= 0) pfds[client_idx].revents = POLLIN;
            pr = 1;
        }
#endif

        if (pr > 0 && (pfds[listener_idx].revents & POLLIN)) {
            bool fifo = b->fifo_writer >= 0;
            int output = -1;
            char kind = 0;
            uid_t fifo_uid = (uid_t)-1;
            pid_t fifo_pid = 0;
            int next = fifo ? backmux_fifo_accept(b->listener, b->sock_path, &kind, &output, &fifo_uid, &fifo_pid)
                            : accept(b->listener, NULL, NULL);
            if (!fifo) output = next;
#ifdef __APPLE__
            /* A full Unix accept queue can refuse a connect on macOS. */
            if (!fifo && next >= 0) capacity_waiters = true;
#endif
            if (next >= 0 && fifo && !uid_allowed(b, fifo_uid)) {
                (void)!write(output, "D", 1);
                close(output);
                close(next);
                next = -1;
            }
            if (next >= 0) {
                int slot = -1;
                for (int i = 0; i < BROKER_MAX_CONTROL && slot < 0; i++)
                    if (ctl[i].fd < 0) slot = i;
                if (fifo && kind == 'A') {
                    bool available = !console_taken(b, &cl);
                    char ack[16];
                    int ack_len = available ? snprintf(ack, sizeof(ack), "R")
                                            : snprintf(ack, sizeof(ack), "B%010ld", (long)(cl.peer_pid > 0 ? cl.peer_pid : 0));
                    if (write(output, ack, (size_t)ack_len) == ack_len && available) {
                        memset(&cl, 0, sizeof(cl));
                        cl.fd = next;
                        cl.output = output;
                        cl.peer_pid = fifo_pid;
                        cl.needs_repaint = true;
                        bm_broker_tap_console_attach(b->capture.tap, NULL, NULL, NULL, NULL, NULL);
                    } else {
                        close(output);
                        close(next);
                    }
                } else if (!fifo && (set_fd_nonblocking(next) != 0 || !authorize_client(b, next))) {
                    close(next);
                } else if (slot < 0) {
                    capacity_waiters = true;
                    backmux_control_busy(next, output);
                } else {
                    /* Every connection starts undecided; its first bytes
                     * route it to control or attach (polled next pass). */
                    memset(&ctl[slot], 0, sizeof(ctl[slot]));
                    ctl[slot].fd = next;
                    ctl[slot].output = output;
                    ctl[slot].phase = fifo ? CTL_READING : CTL_SNIFF;
                    ctl[slot].accepted_ms = ctl[slot].active_ms = now_ms();
                    ctl[slot].gen = ++b->next_gen;
                    if (fifo) {
                        ctl[slot].peer_pid = fifo_pid; /* verified: it holds the request FIFO open */
                        if (write(output, "R", 1) != 1) drop_control(&ctl[slot]);
                    } else if (backmux_console_peer_pid(next, &ctl[slot].peer_pid) != 0) ctl[slot].peer_pid = 0;
                }
            }
        }

        for (int i = 0; pr > 0 && i < BROKER_MAX_CONTROL; i++) {
            struct control_client *c = &ctl[i];
            if (c->fd < 0 || ctl_idx[i] < 0 || !(pfds[ctl_idx[i]].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL)))
                continue;
            if (c->phase == CTL_SNIFF) sniff_connection(b, c, &cl);
            else read_control(b, c);
        }

        if (client_idx >= 0 && cl.fd >= 0 && cl.input_closed) {
            /* Gone: the connection hung up - or, where poll does not say so
             * (macOS reports no hangup that was not asked for, and cannot
             * tell a closed socket from a half-closed one; nor a FIFO's end),
             * the client's process no longer exists. Looked at on every
             * pass, so the next client to knock finds the console free. */
            if ((pfds[client_idx].revents & (POLLHUP | POLLERR | POLLNVAL)) ||
                (cl.peer_pid > 0 && kill(cl.peer_pid, 0) != 0 && errno == ESRCH))
                drop_attach(b, &cl);
        } else if (client_idx >= 0 && cl.fd >= 0 &&
            (pfds[client_idx].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL))) {
            unsigned char buf[4096];
            ssize_t n = read(cl.fd, buf, sizeof(buf));
            if (n > 0) {
                if (process_attach_input(b, &cl, buf, (size_t)n) != 0) {
                    drop_attach(b, &cl);
                }
            } else if (n == 0) {
                if (!cl.decided && cl.pending_len > 0) {
                    (void)attach_input(b, cl.pending, cl.pending_len);
                    cl.pending_len = 0;
                }
                cl.decided = true;
                cl.input_closed = true;
            } else if (errno != EAGAIN && errno != EINTR) {
                drop_attach(b, &cl);
            }
        }
        if (cl.fd >= 0 && cl.needs_repaint && cl.decided && !cl.pane_start) {
            cl.needs_repaint = false;
            if (repaint_attach(b, &cl) != 0) drop_attach(b, &cl);
        }

        if (tap_idx >= 0 && pr > 0 && (pfds[tap_idx].revents & POLLIN)) {
            uint8_t ak = 0, abuf[4096];
            uint16_t aa = 0, ab = 0;
            size_t alen = 0;
            while (b->inq_len < BROKER_INQ_HIGH &&
                   bm_broker_tap_peek_action(b->capture.tap, &ak, &aa, &ab, abuf, sizeof(abuf), &alen) == 1) {
                if (ak == BM_TAP_INPUT) {
                    if (alen > 0 && attach_input(b, abuf, alen) != 0) break;
                    if (alen > 0 && b->typing) bm_pty_typing_on_input(b->typing, abuf, alen, now_ms());
                    bm_broker_tap_consume_action(b->capture.tap, alen);
                } else {
                    if (ak == BM_TAP_RESIZE) {
                        uint64_t tk = 0;
                        if (alen >= 8) memcpy(&tk, abuf, 8);
                        bool by_agent = alen >= 9 && abuf[8] != 0;
                        (void)apply_size_ticket(b, (int)aa, (int)ab, by_agent, tk, false);
                    } else if (ak == BM_TAP_SIZE_STATE) sync_attached_pane_size(b, &cl, false);
                    else if (ak == BM_TAP_SIGNAL && !b->target_done && b->target > 0) (void)kill(-b->target, (int)aa);
                    bm_broker_tap_consume_action(b->capture.tap, 0);
                }
            }
        }
        if (inq_idx >= 0 && (pfds[inq_idx].revents & (POLLOUT | POLLERR | POLLHUP | POLLNVAL))) flush_program_input(b);
        for (int stream = 0; pr > 0 && stream < 2; stream++) {
            if (!(pfds[stream].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL))) continue;
            unsigned channel = b->ep.pty ? BACKMUX_OUTPUT_TERMINAL : BACKMUX_OUTPUT_STDOUT + (unsigned)stream;
            char buf[BACKMUX_OUTPUT_BLOCK_SIZE];
            ssize_t n = backmux_term_pump_master_filtered(pfds[stream].fd, buf, sizeof(buf),
                                                       b->eof_echo ? strip_eof_echo : NULL, b);
            if (n > 0) {
                backmux_broker_log_write(b->logfd, b->output_index, &b->capture, b->secret_masker,
                                         &b->log_mask[stream], channel, buf, (size_t)n);
                b->output_seq += (uint64_t)n;
                b->last_output_ms = now_ms();
                const char *reset = backmux_shell_restore(b->shell_exec, b->ep.in_fd, b->target, b->screen);
                if (reset) feed_screen(b, reset, strlen(reset));
                if (b->ep.pty) feed_screen(b, buf, (size_t)n);
                else backmux_broker_pipe_push(&b->pipe_lines, b->screen, b->capture.tap, b->secret_masker, channel, buf, (size_t)n);
                char *clip = NULL;
                size_t clip_len = 0;
                if (b->chat) {
                    /* The broker answers screen queries in a composited shell. */
                    flush_screen_output(b);
                    if (backmux_screen_take_clipboard(b->screen, &clip, &clip_len)) {
                        backmux_console_copy_external(cl.fd >= 0 && !cl.needs_repaint && !cl.no_terminal ? cl.output : -1,
                                                      clip, clip_len);
                        free(clip);
                    }
                    chat_screen_changed(b->chat);
                } else {
                    if (backmux_screen_take_clipboard(b->screen, &clip, &clip_len)) free(clip);
                    if (cl.fd >= 0 && !cl.no_terminal) backmux_screen_discard_output(b->screen);
                    else flush_screen_output(b);
                    if (b->agy_delivery) agy_redraw(b);
                    if (cl.fd >= 0 && !cl.needs_repaint) {
                        bool framed = cl.split_output || cl.pane_v2;
                        if ((reset && !cl.stream && backmux_console_emit_output(cl.output, framed, channel, reset, strlen(reset))) ||
                            backmux_console_emit_output(cl.output, framed, channel, buf, (size_t)n)) drop_attach(b, &cl);
                    }
                }
            } else if (n == 0) {
                backmux_broker_log_flush(b->logfd, b->output_index, &b->capture, &b->log_mask[stream], channel);
                if (!b->ep.pty) {
                    backmux_broker_pipe_flush(b->pipe_lines, b->screen, b->capture.tap, b->secret_masker, channel);
                    close(pfds[stream].fd);
                    *(stream ? &b->ep.err_fd : &b->ep.out_fd) = -1;
                }
                if (b->ep.pty || (b->ep.out_fd < 0 && b->ep.err_fd < 0)) b->eof_ms = now_ms();
            }
        }

        now = now_ms();
        pump_msgs(b, now);
        deliver_initial_input(b, now);
        bool arriving = (pfds[listener_idx].revents & POLLIN) != 0; /* a request on its way in */
        for (int i = 0; i < BROKER_MAX_CONTROL; i++) {
            if (ctl[i].fd >= 0 && ctl[i].phase == CTL_WAITING) check_wait(b, &ctl[i], now);
            else if (ctl[i].fd >= 0 && ctl[i].phase == CTL_READING && now - ctl[i].active_ms >= BROKER_READ_MS)
                drop_control(&ctl[i]);
            else if (ctl[i].fd >= 0 && ctl[i].phase == CTL_SNIFF && now - ctl[i].accepted_ms >= BROKER_READ_MS)
                drop_control(&ctl[i]);
            arriving = arriving || (ctl[i].fd >= 0 && (ctl[i].phase == CTL_SNIFF || ctl[i].phase == CTL_READING));
        }
        if (cl.fd >= 0 && cl.needs_repaint && cl.decided && !cl.pane_start) {
            cl.needs_repaint = false;
            if (repaint_attach(b, &cl) != 0) drop_attach(b, &cl);
        }
        if (b->chat && cl.fd >= 0 && cl.decided && !cl.needs_repaint && chat_wants_frame(b->chat) &&
            now - b->frame_ms >= BROKER_FRAME_MS && send_frame(b, &cl, now) != 0) {
            drop_attach(b, &cl);
        }
        if ((quiet && b->target_done) || (b->eof_ms && (!arriving || now - b->eof_ms >= BROKER_SNIFF_MS))) {
            break;
        }
    }

    /* No more output can come; save the screen and reap on exit event (<=500ms). */
    backmux_screen_end_sync(b->screen);
    if (!b->target_done) write_final_screen(b);
    backmux_event_watch_close(&b->sender_watch);
    bool armed = b->target > 0 && backmux_event_watch_add_pid(&ew, b->target); /* armed before the check */
    reap_target(b, false);
    for (int64_t until = now_ms() + 500; armed && !b->target_done && b->target > 0 && now_ms() < until;) {
        if (backmux_event_watch_wait(&ew, (int)(until - now_ms())) & (BACKMUX_EVENT_PID | BACKMUX_EVENT_TIMEOUT | BACKMUX_EVENT_ERROR)) armed = false;
        reap_target(b, false);
    }
    backmux_event_watch_close(&ew);
    /* A program that closed its terminal and runs on (or exits with no exit event) can show nothing more: the console
     * closes and lets go of the attach and every request but a wait for the exit (its client reads the last screen and record). */
    if (!b->target_done && b->target > 0) {
        close_console(b);
        if (cl.fd >= 0) drop_attach(b, &cl);
        for (int i = 0; i < BROKER_MAX_CONTROL; i++)
            if (ctl[i].fd >= 0 && !(ctl[i].phase == CTL_WAITING && ctl[i].wait.want_exit)) drop_control(&ctl[i]);
    }

    reap_target(b, true);
    backmux_broker_pipe_close(&b->pipe_lines, b->screen, b->capture.tap, b->secret_masker);
    backmux_screen_end_sync(b->screen);
    write_final_screen(b);
    backmux_broker_log_flush_all(b->logfd, b->output_index, &b->capture, b->log_mask, b->ep.pty);
    if (b->capture.tap && !bm_broker_tap_push_exit(b->capture.tap, exit_code_of(b->target_status)))
        (void)backmux_capture_gap(b->log_path, ".pinot", 0);
    backmux_recorder_close(&b->rec, b->screen, b->target_done, b->target_status);
    close(b->output_index);
    b->output_index = -1;
    if (b->target_done && b->store && b->run_id && *b->run_id) {
        int status = b->relay && WIFSIGNALED(b->target_status) ? BACKMUX_STATUS_LOST : b->target_status;
        (void)backmux_mark_run_finished(b->store, b->run_id, status, b->program_pid);
    }
    close_console(b); /* after the exit is recorded */
    /* Pending waiters learn the outcome: their condition may still hold on
     * the final screen, else they see the exit. */
    int64_t now = now_ms();
    for (int i = 0; i < BROKER_MAX_CONTROL; i++) {
        if (ctl[i].fd < 0) continue;
        if (ctl[i].phase == CTL_WAITING) check_wait(b, &ctl[i], now);
        /* A connection not yet known to be control may be an attach client
         * arriving as the process ends: a control reply would be printed as
         * the program's output. Closing it says the process is over. */
        else if (ctl[i].phase != CTL_SNIFF) control_replyf(&ctl[i], "error the process has ended\n");
        if (ctl[i].fd >= 0) drop_control(&ctl[i]);
    }
    for (int i = 0; i < BROKER_MAX_MSGS; i++) free(b->msgs[i].text);
    if (cl.fd >= 0) drop_attach(b, &cl);
    broker_cleanup_and_exit(b, 0);
}

/* ---- entry point --------------------------------------------------------- */

void backmux_run_console_broker(int parent_pipe,
                               int target_pid_fd, int record_ready_fd,
                               const struct backmux_store *store,
                               const char *run_id,
                               const char *log_path,
                               const char *sock_path,
                               uid_t owner_uid,
                               bool have_allowed_peer_uid,
                               uid_t allowed_peer_uid,
                               int argc,
                               char **argv,
                               const char *exec_path,
                               const struct backmux_console_options *options) {
    unsigned short init_rows = options && options->rows ? options->rows : BACKMUX_TERM_DEFAULT_ROWS;
    unsigned short init_cols = options && options->cols ? options->cols : BACKMUX_TERM_DEFAULT_COLS;
    struct broker b = {
        .store = store,
        .run_id = run_id,
        .log_path = log_path,
        .sock_path = sock_path,
        .parent_pipe = parent_pipe,
        .listener = -1,
        .fifo_writer = -1,
        .ep = {.in_fd = -1, .out_fd = -1, .err_fd = -1},
        .logfd = -1, .output_index = -1,
        .target = -1,
        .owner_uid = owner_uid,
        .have_allowed_peer_uid = have_allowed_peer_uid,
        .allowed_peer_uid = allowed_peer_uid,
        .secret_masker = options ? options->secret_masker : NULL,
    };
    if (argc <= 0 || !argv || !argv[0]) {
        broker_fail_errno(&b, EINVAL);
    }
    b.screen = backmux_screen_new(init_rows, init_cols);
    if (!b.screen) {
        broker_fail_errno(&b, ENOMEM);
    }
    backmux_screen_before_alt_exit(b.screen, keep_alt_frame, &b);
    if (options && options->start_row > 0) {
        /* Inline: the model's cursor starts where the person's is, so the
         * model and their terminal scroll together and a repaint paints
         * exactly what is on their screen. */
        char at[32];
        int n = snprintf(at, sizeof(at), "\033[%u;%uH", (unsigned)options->start_row,
                         (unsigned)(options->start_col ? options->start_col : 1));
        backmux_screen_feed(b.screen, at, (size_t)n);
        backmux_screen_discard_output(b.screen);
    }
    backmux_wait_console_released(sock_path);
    b.listener = backmux_make_console_listener(sock_path, &b.fifo_writer);
    if (b.listener < 0) {
        broker_fail_errno(&b, errno);
    }
    b.logfd = open(log_path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (b.logfd < 0) {
        broker_fail_errno(&b, errno);
    }
    /* "alive", for shells that cannot see our pid - only when the fallback
     * was selected (our listener is a FIFO); the socket broker is untouched. */
    if (b.fifo_writer >= 0) backmux_supervisor_lock_log(log_path);

    struct backmux_term_spawn spawn = {
        .prepare_child = backmux_prepare_shell, .context = &(struct backmux_shell_child){&b.secret_masker,
            options && !options->program && !options->pipe && backmux_argv_is_hosting_shell(argc, argv)},
        .argv = argv, .exec_path = exec_path, .rows = init_rows, .cols = init_cols,
    };
    int master = -1;
    b.log_start = lseek(b.logfd, 0, SEEK_END);
    if (b.log_start < 0 || (b.output_index = backmux_output_index_for_writer(log_path, b.logfd)) < 0)
        broker_fail_errno(&b, errno);
    (void)flock(b.output_index, LOCK_SH | LOCK_NB);
    b.capture = (struct backmux_log_capture){.path = log_path, .offset = (uint64_t)b.log_start};
    if (options && options->pipe) {
        int in_w = -1, out_r = -1, err_r = -1;
        b.split_output = options->split_output;
        if (backmux_term_pipe_spawn(&spawn, &in_w, &out_r, b.split_output ? &err_r : NULL, &b.target) != 0)
            broker_fail_errno(&b, errno);
        int fl = fcntl(in_w, F_GETFL);
        if (fl >= 0) (void)fcntl(in_w, F_SETFL, fl | O_NONBLOCK);
        b.ep = (struct program_endpoint){.in_fd = in_w, .out_fd = out_r, .err_fd = err_r};
    } else {
        b.shell_exec = backmux_shell_exec_prepare(argc, argv, run_id);
        if (backmux_term_pty_spawn(&spawn, &master, &b.target) != 0) broker_fail_errno(&b, errno);
        b.ep = (struct program_endpoint){.in_fd = master, .out_fd = master, .err_fd = -1, .pty = true};
        if (!(options && options->chat)) b.typing = bm_pty_typing_open(), b.pty_msg_hold_ms = bm_pty_msg_hold_ms();
        if ((!options || !options->chat) && set_fd_nonblocking(master) != 0) broker_fail_errno(&b, errno);
    }
    backmux_broker_unset_secret_env(options);
    if (options && options->chat) {
        struct chat_host host = {
            .screen = b.screen,
            .master = b.ep.in_fd,
            .store = store,
            .run_id = run_id,
            .lead = options->lead_key,
            .detach_key = options->detach_key,
            .key = options->chat_key,
            .program = options->program,
        };
        b.chat = chat_new(&host);
        if (!b.chat) broker_fail_errno(&b, ENOMEM);
    }
    /* Report the target PID before closing the launch handshake. */
    b.program_pid = b.target;
    b.relay = options && options->relay;
    if (!b.relay) {
        b.capture.tap = backmux_broker_tap_open_for(store, run_id, init_rows, init_cols, b.ep.pty);
        b.rec = backmux_recorder_open(log_path, b.logfd, b.screen, b.ep.pty, b.split_output, b.capture.tap);
    }
    if (target_pid_fd >= 0) {
        if (backmux_write_all(target_pid_fd, &b.target, sizeof(b.target)) != 0) {
            broker_fail_errno(&b, errno);
        }
        close(target_pid_fd);
    }
    close(parent_pipe);
    b.parent_pipe = -1;
    backmux_wait_record_ready(record_ready_fd);
    if (options && options->initial_input && options->initial_input[0]) {
        b.initial_input = options->initial_input;
        b.initial_due_ms = now_ms() + BROKER_INITIAL_INPUT_MS;
    }

    /* Forward a TERM aimed at the broker to the held group (no SA_RESTART so
     * the serve loop's poll/waitpid see EINTR). The handler is async-signal-
     * safe and also unblocks a TERM arriving during the final blocking waitpid. */
    g_broker_forward_target = b.target;
    struct sigaction term_sa;
    memset(&term_sa, 0, sizeof(term_sa));
    term_sa.sa_handler = broker_forward_term;
    sigemptyset(&term_sa.sa_mask);
    (void)sigaction(SIGTERM, &term_sa, NULL);

    broker_serve(&b);
}
