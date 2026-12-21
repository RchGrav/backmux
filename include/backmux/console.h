#pragma once
#ifndef BACKMUX_CONSOLE_H
#define BACKMUX_CONSOLE_H

#include "backmux/config.h"
#include "backmux/types.h"
int backmux_play_line(const char *path, uint64_t run, uint64_t at, const char *text);
int backmux_play_recording(const char *path, uint64_t run);
int backmux_open_record_manager(const struct backmux_store *store);

/* Public console entry points used by the runtime/CLI layers. The frame, replay
 * and broker internals live in console_internal.h.
 *
 * The broker serves one interactive attach client at a time. A new attachment
 * replaces the previous client; control requests use separate connections. */
int backmux_format_console_sock_path(const struct backmux_store *store,
                             const char *id,
                             char *out,
                             size_t n);
int backmux_console_set_detach_keys(const unsigned char *keys, size_t len);
/* Broker options. The launcher resolves rows/cols before the program starts.
 * When chat is enabled, the broker composites a chat overlay and routes
 * messages to its inbox. Current CLI launches use the attach client's chat
 * overlay instead. */
#define BACKMUX_LEAD_KEY_DEFAULT 0x00   /* Ctrl-Space (NUL): the prefix */
/* The prefix then ] detaches. Why ]: Ctrl-] is how telnet, virsh console
 * and machinectl leave a terminal without ending what runs in it, which is
 * what detach does; q, the key before, reads as quit. */
#define BACKMUX_DETACH_KEY_DEFAULT ']'
#define BACKMUX_CHAT_KEY_DEFAULT 'c'    /* the prefix then c: chat */
struct bm_masker;
struct backmux_snapshot;
/* Borrow both arguments for the call. Replace matching cells in place. */
int backmux_mask_snapshot(struct backmux_snapshot *snap, struct bm_masker *masker);
struct backmux_console_options {
    unsigned short rows, cols;
    /* A fresh launch on the person's terminal starts inline: the screen
     * model's cursor starts where theirs is (1-based; 0 = top, as before). */
    unsigned short start_row, start_col;
    bool chat;
    /* The program on pipes, not a PTY (backmux -i): its input is relayed by
     * the broker, so it can be cut and reconnected and the program never
     * holds a person's terminal. */
    bool pipe;
    bool split_output;
    bool program; /* program, rather than shell, in broker-chat hints */
    /* The program is the relay for a process on a remote machine
     * (runtime/shim_relay.c). It records the terminal itself: the broker
     * writes the output log, not the recording. end and kill reach it as
     * SIGUSR1 (for SIGHUP) and SIGUSR2 (for SIGKILL), since a SIGHUP means
     * its terminal is gone and a SIGKILL could pass nothing on. It dies by
     * a signal only when it cannot learn how the process ended: the record
     * is then stamped Lost. */
    bool relay;
    /* Broker-chat keys: prefix, detach, and chat toggle. */
    unsigned char lead_key, detach_key, chat_key;
    /* Typed into the program once it runs (NULL: nothing): how recall
     * rebuilds a shell's workload inside the shell. */
    const char *initial_input;
    /* Write-time secret masker for --secret launches (owned by broker once started),
     * plus the ENV=NAME specs so the broker unsets them from its own environ after spawn. */
    struct bm_masker *secret_masker;
    char *const *secret_specs;
    int secret_spec_count;
};
/* The detach sequence (--detach-keys, otherwise Ctrl-Space ]): copies up to
 * cap bytes and returns the full sequence length. */
size_t backmux_console_get_detach_keys(unsigned char *out, size_t cap);
/* Broker-composited mode: the attach client forwards keys for the broker
 * to interpret. */
void backmux_console_set_composited(bool on);
/* The process about to be attached runs on pipes (backmux -i): the attach keeps
 * the terminal's lines (no alternate screen), edits each line itself, and
 * turns Ctrl-C into an interrupt and Ctrl-D into end of input. */
void backmux_console_set_line_mode(bool on, bool split_output);
/* A launch attaching to the program it just started, from a script (not a
 * terminal): ask for the run's output as a stream rather than a screen
 * repaint. backmux attach keeps its repaint of the live screen. */
void backmux_console_set_stream(bool on);
void backmux_console_set_no_stdin(bool on);
/* A launch's own attach: SIGTERM to backmux is passed on to the program. */
void backmux_console_set_forward_term(bool on);
/* A fresh launch attaching where the person's cursor is: no alternate
 * screen (the screen is painted from the model, which starts on the
 * cursor's row), nothing reprinted when it ends - it is all there already. */
void backmux_console_set_inline(bool on);
bool backmux_console_was_inline(void);
/* Whether the last attach stopped because its stdout reader went away. */
bool backmux_console_reader_gone(void);
/* The broker consumes record_ready_fd after closing the exec handshake.
 * It publishes the final screen and exit only after the record is ready.
 * target_pid_fd: -1 = do not report; otherwise the broker writes its forked
 * target pid exactly once after exec-handshake success, then closes the fd. The
 * write precedes closing parent_pipe so a pid-write failure still reaches the
 * parent's handshake read as an errno; the ordering also guarantees that
 * handshake EOF at the parent implies the pid was already written (or the broker
 * died), so the parent's unbounded pid read cannot deadlock. */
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
                        const struct backmux_console_options *options);
/* Largest control request the broker accepts. Text in send/msg/wait --match
 * travels hex-encoded, so about half of this is usable text. */
#define BACKMUX_CONSOLE_MAX_REQUEST (1u << 20)

/* One control request to a process's broker (backmux screenshot/send/wait/resize): the
 * reply (NUL-terminated, malloc'd) begins with a text status line; screenshot's
 * carries an HSNAP3 snapshot after it. -1 with errno on connect/IO failure
 * (EMSGSIZE: longer than BACKMUX_CONSOLE_MAX_REQUEST). */
int backmux_console_request(const char *sock_path, const char *request, size_t request_len,
                         unsigned char **reply, size_t *reply_len);

/* The application borrows this request context for one exchange.
 * A positive deadline uses the monotonic clock. A readable wake descriptor
 * cancels a blocked exchange. confirm checks identity after connection,
 * before sending any input. submitted means the entire request was written.
 * The broker may have acted even when reading the response failed. */
struct backmux_control {
    int wake;
    int64_t deadline;
    int (*confirm)(void *);
    void *context;
    bool submitted;
    bool queue_connect; /* Let an unbounded CLI call wait in the kernel accept queue. */
};
int backmux_console_exchange(const char *path, const char *request, size_t len, unsigned char **reply,
                             size_t *reply_len, struct backmux_control *control);

/* Whether backmux's fallback is selected: BACKMUX_CONSOLE_TRANSPORT=fifo, or Unix
 * sockets are denied. Only then do processes carry
 * the cross-shell machinery (supervisor lock, -d control FIFO); otherwise the
 * original broker and blocking waiter run untouched. */
bool backmux_console_fallback_selected(void);

/* Remove FIFO-console exchange directories ("<endpoint>.XXXXXX") left by
 * clients that died mid-handshake. */
void backmux_remove_fifo_exchanges(const char *endpoint_path);

/* THE client loop (console/client.c): attaching to a console and following a
 * log both run here. The output source is a console connection, or a log
 * file read as it grows (out_is_file; file_done returns enum
 * backmux_file_status and optionally sets *deadline_ms >= 0 to bound the wait;
 * NULL stops at EOF). Keys from in_fd go through *keys (the detach chord and,
 * when set, the interrupt byte); with keys NULL they go straight to on_input.
 * Hooks return <0 error, >0 stop, 0 go on; a missing on_detach or on_interrupt
 * stops. want_sigint makes SIGINT an interrupt instead of killing the client.
 * The caller owns the terminal's mode and, after a SIGNALED end, restores it
 * and calls backmux_term_reraise_stop(). */
struct backmux_term_detach;
enum backmux_client_end {
    BACKMUX_CLIENT_OUTPUT_ENDED, /* the source closed (or the followed process ended) */
    BACKMUX_CLIENT_STOPPED,      /* a hook asked to stop */
    BACKMUX_CLIENT_SIGNALED,     /* SIGTERM or SIGHUP */
    BACKMUX_CLIENT_ERROR,
};
enum backmux_file_status {
    BACKMUX_FILE_RUNNING  = 0, /* process still running; wait on output + exit events */
    BACKMUX_FILE_DONE     = 1, /* process ended (and stamped if applicable); stop */
    BACKMUX_FILE_STAMPING = 2, /* leader exited; wait on record_dir watch for exit stamp */
};
/* Kernel event sources for following a log file (out_is_file). When active,
 * backmux_client_run() arms watches via platform/event_wait.c and blocks in
 * poll() with no polling interval. */
struct backmux_file_events {
    int notify_fd;          /* >= 0: waiter-done pipe (EOF = drained + stamped); -1: unused */
    const char *out_path;   /* path of out_fd for Linux inotify (macOS watches out_fd directly) */
    const char *record_dir; /* record directory for atomic rename / unlink notifications */
    pid_t pid;              /* > 0: local process pid for pidfd / EVFILT_PROC exit events */
};

struct backmux_client {
    int out_fd;
    bool out_is_file;
    int (*file_done)(void *ctx, int *deadline_ms);
    const struct backmux_file_events *file_events;
    int (*on_output)(void *ctx, const char *buf, size_t n); /* NULL: to stdout */
    bool probe_fifo;
    int in_fd; /* -1: read no input */
    struct backmux_term_detach *keys;
    int (*on_input)(void *ctx, const unsigned char *bytes, size_t n);
    int (*on_detach)(void *ctx);
    int (*on_interrupt)(void *ctx);
    int (*on_input_end)(void *ctx);
    int (*on_resize)(void *ctx, const struct winsize *ws);
    int (*on_command)(void *ctx, unsigned char key); /* the lead key, then a command key */
    /* the keys read after a command that stopped the loop (the rest of
     * that read): whoever takes over has them */
    void (*on_rest)(void *ctx, const unsigned char *bytes, size_t n);
    bool want_sigint;
    void *ctx;
};
enum backmux_client_end backmux_client_run(const struct backmux_client *c);
/* The command for the scrollback's keys (Shift-PgUp, or the lead key then
 * PgUp), which are sequences and not one key: ESC, which no command key is. */
#define BACKMUX_MUX_CMD_SCROLLBACK 0x1b

/* Attach to a process console until it ends or the detach sequence is entered.
 * Pane, window, and overlay controls transfer display handling to mux.c.
 * The compositor can return to plain attach when only one pane remains
 * and no overlay is open. */
int backmux_run_native_console(const char *sock_path);
/* Compositor context: the store for pane and chat recipient selection, and
 * the user's chat inbox name. NULL disables compositor controls. */
void backmux_console_set_mux(const struct backmux_store *store, const char *chat_name);
/* A plain attach of process id is about to take its console: when a pane of
 * it is on the machine's map, the primary removes the pane
 * (docs/linked-workspaces.md, section 5, rule 7). Nothing happens when no
 * workspace runs. */
void backmux_console_tell_attached(const struct backmux_store *store, const char *id);
/* Tells this machine's primary that another machine let go of process id
 * at the end of the grace period: it returns to the place it left, if
 * that place is free (docs/linked-workspaces.md, section 9, rule 6). */
void backmux_console_tell_return(const struct backmux_store *store, const char *id);
/* One-shot tool message to the primary over <store>/bus/sock using the
 * `hello tool pid=<pid> v=<BUS_VERSION>` form so the tool never joins the
 * primary succession order. Waits up to 1000 ms for `tool_ok` ack.
 * Returns 1 if accepted, 0 if no compatible bus is reachable, -1 if refused
 * by the primary (with reason in err). */
int backmux_bus_tool_send_ex(const struct backmux_store *store, const char *line, char *err, size_t err_n);
bool backmux_bus_tool_send(const struct backmux_store *store, const char *line);
/* The console of the process this process runs inside (BACKMUX_ID), when it
 * has one: an attach started from here is nested in that process's terminal,
 * and says so to that process's broker for as long as it is attached. The
 * detach keys then let go of the innermost attach first - they reach the
 * outermost client, whose broker passes them inward instead of detaching -
 * and an attach left inside a terminal nobody is attached to any more lets
 * go by itself. "" or NULL: not inside a process. */
void backmux_console_set_enclosing(const char *sock_path);
/* Whether the last backmux_run_native_console was turned away because another
 * client has the console (*by its pid, 0 unknown). The function then returns
 * 3 and prints nothing itself: its caller knows the process's name. */
bool backmux_console_was_refused(pid_t *by);
/* Whether it found no console to connect to: the process's output had already
 * ended. Returns 3 and prints nothing then, as above. */
bool backmux_console_was_gone(void);
/* The person detached; names is the handed-back pane name ("" for the process alone). */
bool backmux_console_was_detached(const char **names);
void backmux_console_note_detached(const char *name);
/* Whether the last attach left directly from the compositor TUI. */
bool backmux_console_exited_tui(void);
/* Whether the last attach received anything from the broker. */
bool backmux_console_heard_output(void);

/* ---- agent harnesses (console/agents.c) ----------------------------------
 * Chat lists only agent harnesses; see agents.c for how one is told. */
#define AGENT_NAME_MAX 32
/* Names the person added with --agent (the config's "agents"), space-separated. */
void backmux_agents_set_extra(const char *list);
/* Whose config to read that list from (and again every few seconds). */
void backmux_agents_set_home(const char *home);
/* Whose config the compositor reads and writes (set with the agents' home). */
const char *backmux_console_home(void);
/* Whether the view slides when it moves (config slide; default on). */
void backmux_console_set_slide(bool on);
/* Whether a program name is a harness's; out gets the harness's name. */
bool backmux_agent_name(const char *word, char *out, size_t n);
/* A registry match alone never authorizes automatic message input. */
bool backmux_agent_input_name(const char *word);
bool backmux_agent_accepts_input(int pty_fd, pid_t root_pid);
bool backmux_agent_of_argv(char *const *argv, int argc, char *out, size_t n);
/* The name --agent records for a command: its program's, or its script's
 * when an interpreter runs it. */
bool backmux_agent_word(char *const *argv, int argc, char *out, size_t n);
/* A running process, its terminal's foreground job, or a child of either. */
bool backmux_agent_of_process(pid_t pid, char *out, size_t n);
/* A process record: the program it was started as, then (running) what runs now. */
bool backmux_agent_of_record(const struct backmux_run_record *r, char *out, size_t n);
/* Uncached check of whether a known agent harness holds the PTY's foreground pgrp. */
pid_t backmux_foreground_agent_pid(pid_t group, char *out, size_t n);
bool backmux_agent_in_foreground(int pty_fd, pid_t root_pid, char *out, size_t n);

/* The compositor takes the terminal from the start and keeps it - the bar,
 * chat open - instead of plain attach: backmux shell, the one launch meant
 * for a person rather than a script. */
void backmux_console_set_resident(bool on);
/* Tell running terminals over the bus that first-run setup was answered or disabled. */
void backmux_console_tell_setup_done(const struct backmux_store *store);

#endif /* BACKMUX_CONSOLE_H */
