#pragma once
#ifndef BACKMUX_TERM_H
#define BACKMUX_TERM_H

/* term: the one PTY spawn engine and the one PTY-master pump. This layer
 * knows PTYs, processes-on-PTYs, and pumps — never records, sockets, or
 * commands (layer DAG: store -> term -> console). */

#include "backmux/config.h"

struct backmux_term_spawn {
    int (*prepare_child)(void *context);
    void *context;
    char *const *argv;     /* required: argv[0] non-NULL, NULL-terminated */
    const char *exec_path; /* pre-resolved binary => execv; NULL/"" => execvp(argv[0]) */
    const char *cwd;       /* chdir in the child before exec; NULL/"" => inherit */
    unsigned short rows;   /* initial PTY window size; 0x0 => 80x24 preset */
    unsigned short cols;
};

/* Spawns argv on a fresh PTY: opens the pair (nonzero winsize before exec),
 * forks, and in the child does setsid + TIOCSCTTY + dup2 x3 + exec, with any
 * pre-exec failure reported over the errno handshake (EOF = exec succeeded).
 * On success returns 0 with the PTY master and child pid; on any failure
 * returns -1 with errno set and nothing left open or unreaped. */
int backmux_term_pty_spawn(const struct backmux_term_spawn *spec,
                        int *master_out, pid_t *pid_out);

/* Spawns argv on pipes instead: its stdin reads from *in_w_out's pipe, its
 * stdout and stderr write to *out_r_out's, in a session of its own. For a
 * program whose input is relayed (backmux -i): the relay can be cut and
 * reconnected, and the program never holds a person's terminal. */
int backmux_term_pipe_spawn(const struct backmux_term_spawn *spec,
                         int *in_w_out, int *out_r_out, int *err_r_out, pid_t *pid_out);

/* THE CLOEXEC pipe: pipe2(O_CLOEXEC) where available, else pipe() + FD_CLOEXEC
 * serialized with backmux_fork_lock() so concurrent forks on macOS cannot
 * inherit an un-marked descriptor. Returns 0 with fds[0]=read, fds[1]=write,
 * or -1 with errno set and nothing left open. */
int backmux_cloexec_pipe(int fds[2]);
void backmux_fork_lock(void);
void backmux_fork_unlock(void);
void backmux_fork_reset_child(void);
/* Where the person's cursor is (1-based), asked of their terminal on stdin
 * and stdout (DSR 6): 0 when it does not answer within a moment. Keys typed
 * meanwhile are dropped with the answer - it takes a few milliseconds. */
void backmux_term_ask_cursor(unsigned short *row, unsigned short *col);

/* Read one block, optionally filtering it before capture and display.
 * The filter may add at most four bytes. Zero means the target closed.
 * A filter that removes the whole block returns EAGAIN. */
typedef size_t (*backmux_term_pump_filter)(void *ctx, const char *in, size_t n, char *out);
ssize_t backmux_term_pump_master_filtered(int master, char *buf, size_t n,
                                       backmux_term_pump_filter filter, void *ctx);

/* Decode a Ctrl shortcut byte or terminal key report. Return -1 for other input. */
int backmux_term_ctrl_key(const unsigned char *s, size_t n);
/* Decode a multi-byte CSI-u / modifyOtherKeys Ctrl chord to its control byte (0x00..0x1f), or -1. */
int backmux_term_ctrl_chord_byte(const unsigned char *s, size_t n);

/* Detach-key state machine (Ctrl-Space ] by default). The prefix is buffered
 * without a timeout. Completing the sequence reports *completed = 1 and
 * consumes it; repeating the prefix sends one prefix byte to the program.
 * Without command keys, unmatched input is forwarded in order. With command
 * keys, an unrecognized second key cancels the prefix and both are consumed.
 * A single-key detach sequence completes immediately. */
#define BACKMUX_TERM_DETACH_MAX_KEYS 8

struct backmux_term_detach {
    unsigned char keys[BACKMUX_TERM_DETACH_MAX_KEYS];
    size_t nkeys;
    unsigned char pending[BACKMUX_TERM_DETACH_MAX_KEYS];
    size_t pending_len;
    unsigned char intr; /* 0 = none; else this byte reports *completed = 2 */
    /* Command keys after the lead key (backmux's Ctrl-Space then a letter):
     * one reports *completed = 3 with it in command. With commands set, any
     * other key after the lead key cancels - both are dropped - and an
     * escape sequence (a mouse report) passes through while the lead key
     * goes on waiting. */
    unsigned char commands[32];
    size_t ncommands;
    unsigned char command;
    int esc_pass; /* 0 none, 1 after ESC, 2 inside CSI */
};

/* Sink for bytes the FSM releases; nonzero aborts the feed/flush with -1. */
typedef int (*backmux_term_detach_sink)(void *ctx, const unsigned char *bytes, size_t n);

void backmux_term_detach_init(struct backmux_term_detach *d, const unsigned char *keys, size_t nkeys);
void backmux_term_detach_set_commands(struct backmux_term_detach *d, const unsigned char *cmds, size_t n);
int backmux_term_detach_feed(struct backmux_term_detach *d, unsigned char c,
                          backmux_term_detach_sink sink, void *ctx, int *completed);
/* Send through whatever is held (the input has ended: no key will follow). */
int backmux_term_detach_flush(struct backmux_term_detach *d, backmux_term_detach_sink sink, void *ctx);
/* Also report this byte (Ctrl-C, 0x03) as an interrupt: *completed = 2, the
 * byte not forwarded. For a client whose program is not on a PTY, where a
 * typed Ctrl-C would otherwise be lost: the client turns it into a signal. A
 * held lead key is sent through first. 0 turns it off (the default). */
void backmux_term_detach_set_interrupt(struct backmux_term_detach *d, unsigned char intr);

/* ---- line editing for a program on pipes (term/line.c) -------------------- */

struct backmux_term_line {
    char buf[4096];
    size_t len;
    int echo_fd; /* where typed characters are echoed; -1 = nowhere */
    int esc;     /* inside an escape sequence (arrow keys): 0 no, 1 ESC, 2 CSI, 3 SS3 */
    bool after_cr; /* the last byte was a CR: a LF right after it is the same Enter */
};
void backmux_term_line_init(struct backmux_term_line *l, int echo_fd);
/* One key: printable keys and tab are echoed and kept; Enter sends the line
 * (with "\n") to sink; backspace and Ctrl-U erase; Ctrl-D sends what is typed,
 * or on an empty line sets *eof. Other control keys are ignored. */
int backmux_term_line_feed(struct backmux_term_line *l, unsigned char c, backmux_term_detach_sink sink, void *ctx,
                        bool *eof);
void backmux_term_line_discard(struct backmux_term_line *l); /* forget the typed line (Ctrl-C) */

/* ---- the person's terminal (term/tty.c) ----------------------------------- */

enum backmux_term_input_mode {
    BACKMUX_TERM_INPUT_AS_IS, /* leave it alone */
    BACKMUX_TERM_INPUT_RAW,   /* cfmakeraw: every byte through, the program's PTY does the rest */
    BACKMUX_TERM_INPUT_KEYS,  /* key by key, no echo, no key signals; output processing kept */
};

struct backmux_term_saved {
    struct termios t;
    int fd;
    bool saved;
};

/* Put fd (a terminal; anything else is left alone, returning 0) in mode,
 * remembering how it was. -1 when the terminal refused the change. */
int backmux_term_input_enter(int fd, enum backmux_term_input_mode mode, struct backmux_term_saved *saved);
/* Match the caller's newline handling while queued input belongs to it.
 * Pass false to resume raw input if the console stays open. */
void backmux_term_input_handoff(const struct backmux_term_saved *saved, bool leaving);
void backmux_term_input_restore(struct backmux_term_saved *saved);

/* Track SIGWINCH and SIGTERM/SIGHUP for the client loop, ignore SIGPIPE, and
 * optionally track SIGINT. Callers restore the terminal before re-raising
 * a stop signal. Signals already ignored by the caller remain ignored. */
struct backmux_term_signals {
    struct sigaction old_winch, old_pipe, old_term, old_hup, old_int;
    bool have_winch, have_pipe, have_term, have_hup, have_int;
    int sig_pipe[2];
    int prev_wake_fd;
};
void backmux_term_signals_install(struct backmux_term_signals *s, bool want_interrupt);
void backmux_term_signals_restore(struct backmux_term_signals *s);
/* Non-blocking self-pipe readable whenever SIGWINCH/SIGTERM/SIGHUP/SIGINT
 * arrives, eliminating the check-before-poll signal race (-1 if unavailable). */
int backmux_term_signal_fd(const struct backmux_term_signals *s);
void backmux_term_signal_drain(const struct backmux_term_signals *s);
bool backmux_term_take_resized(void);   /* since the last call (true once at install) */
int backmux_term_stop_signal(void);     /* SIGTERM/SIGHUP received, or 0 */
bool backmux_term_take_interrupt(void); /* SIGINT received since the last call */
void backmux_term_reraise_stop(void);   /* after restoring: die of the stop signal */
int backmux_term_size(struct winsize *ws); /* stdin's (else stdout's) window, -1 if none */

#endif /* BACKMUX_TERM_H */
