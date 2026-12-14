#pragma once
/* runtime/remote_internal.h - what the remote_*.c and shim_*.c files
 * share: the transport (remote_connect.c) and what a machine is
 * (remote_probe.c). */
#include "backmux/remote.h"
#include "backmux_core.h"

struct backmux_remote;
struct backmux_event_watch;

/* The transport (remote_connect.c): the machine's command line with one more
 * word, a shell command to run there; its stdin and stdout are the link,
 * its stderr says why it failed. own_session: in a session of its own, so
 * the signals that end a relay's process group do not cut its connection
 * before the relay passes them on; ssh then cannot ask for a password, and
 * is passed -o BatchMode=yes to fail at once instead. */
struct transport {
    pid_t pid;
    int in, out, err; /* our ends: write to in, read out and err */
};
int transport_start(struct transport *t, char **command, const char *script, bool own_session);
void transport_stop(struct transport *t);
/* Sign-in (remote_signin.c). Whether a command word runs ssh. */
bool remote_is_ssh(const char *word);
/* Why ssh's error line SAID means the machine refused to sign in, or NULL
 * for any other failure. */
const char *remote_signin_reason(const char *said);
/* A link's state for its error line: "needs sign-in: ..." or
 * "unreachable: ...". */
void remote_failure_status(const char *said, char *out, size_t n);
/* The last line the transport's stderr (fd) holds, waiting up to a second
 * for ssh to finish writing it. false when it wrote none. */
bool remote_last_error(int fd, char *line, size_t n);
/* The shell command that runs the shim there if a copy of this build's
 * is there, and otherwise asks for one (REMOTE_NEED_PREFIX OS ARCH). */
int transport_shim_script(char *out, size_t n);
/* Copies the shim for that OS and machine there, from the relay (in a
 * session of its own); 0, or -1 with why. */
int transport_upload(char **command, const char *os, const char *arch, char *why, size_t wn);
/* Reads what the machine prints before the shim's first frame, a byte at a
 * time so no frame byte is taken: 1 at the shim's banner, 0 when it asks
 * for a copy (os, arch: 16 bytes each), -1 with why. */
int transport_preamble(struct transport *t, char *why, size_t wn, char *os, char *arch);

/* What a remote machine is (remote_probe.c). */
enum remote_kind { REMOTE_KIND_SSH, REMOTE_KIND_SHIM, REMOTE_KIND_INSTALLED };
struct remote_system {
    enum remote_kind kind;
    char os[16], arch[16]; /* as uname -s and uname -m said; empty when it did not */
    unsigned protocol;     /* of a backmux installed there; 0: none */
};
/* From the kept answer, else by asking the machine over transport. -1 with
 * why when the machine cannot be reached; -2 with the reason when it
 * refused to sign in. batch: for an ssh command, without a terminal, so ssh
 * cannot ask for a password (remote check and remote link). */
int remote_identify(const char *home, const struct backmux_remote *m, char **transport, bool batch,
                    struct remote_system *out, char *why, size_t wn);
/* The kept answer only: 0, or -1 when there is none for the command as it is. */
int remote_remembered(const char *home, const struct backmux_remote *m, struct remote_system *out);
/* Drops the kept answer (the machine's command changed or it was removed). */
void remote_forget(const char *home, const char *name);
/* One word as POSIX sh reads it back, at dst + *at: plain when it is only
 * characters sh leaves alone, else in single quotes. 0, or -1 when it does
 * not fit. */
int remote_put_quoted(char *dst, size_t n, size_t *at, const char *word);
/* Writes path whole or not at all: a temporary file, then a rename. */
bool remote_write_whole(const char *path, const char *text, size_t n);

/* A shell command's start that finds backmux on the machine as the probe
 * does (remote_probe.c), in $b, or says that it is not installed there. */
#define REMOTE_FIND_BACKMUX                                                                                            \
    "b=$(command -v backmux 2>/dev/null); "                                                                            \
    "if [ -z \"$b\" ] && [ -x \"$HOME/.local/bin/backmux\" ]; then b=\"$HOME/.local/bin/backmux\"; fi; "             \
    "if [ -z \"$b\" ]; then echo 'backmux: error: backmux is not installed there' >&2; exit 127; fi; "

/* Linked machines (linked_machines.c). */
struct backmux_store;
/* <store>/links/NAMESUFFIX, the folder made first: 0, or -1. */
int linked_path(const struct backmux_store *store, const char *name, const char *suffix, char *out, size_t n);
/* This machine's name on a machine linked to it (docs/linked-workspaces.md,
 * section 11, rule 3): the host name up to its first dot, each character a
 * name does not allow made '-', leading '-' removed, cut to fit; "host"
 * when that is not a valid name. */
void linked_host(char *out, size_t n);
/* The link to NAME (backmux remote _link NAME), until it is unlinked or
 * ended by SIGTERM; returns at once when another process holds it. */
int linked_run(const struct backmux_store *store, const char *home, const char *name);
/* backmux remote serve --link FROM: this machine's process records, sent
 * on standard output whenever they change, until standard input ends. */
int linked_serve(const struct backmux_store *store, const char *from);
#define LINKED_TOKEN_LEN 16 /* a store's ID, and a stream's token: hex digits */
/* The local reader adds a PID line when keeping the list as a store file. */
#define LINKED_LIST_MAX (MAX_RECORD_BYTES - 32)
/* Writes one complete list into LINKED_LIST_MAX bytes. Zero on identity failure. */
size_t linked_list_build(const struct backmux_store *store, const char *home, char *text);
/* A store keeps its ID in <store>/links/self. Two lists with one ID
 * represent one machine. */
int linked_self_id(const struct backmux_store *store, char out[LINKED_TOKEN_LEN + 1]);

/* Console streams (linked_streams.c). */
/* hexlen random hex digits and a NUL into out; 0, or -1. */
int linked_random_hex(char *out, size_t hexlen);
/* A Unix socket <store>/links/FILE, listening or connected. It is reached
 * from inside that folder, which becomes the working folder: a full path
 * can pass the 108 bytes of a socket's address. -1 with errno. */
int linked_socket(const struct backmux_store *store, const char *file, bool listening);
bool linked_valid_token(const char *t);
/* Whether verb is a command that runs on another machine for a target
 * NAME@MACHINE (remote_forward.c), and whether it needs a terminal. */
bool linked_verb_forwarded(const char *verb, bool *terminal);
/* Runs backmux VERB ARGS, with argv[target] as name, on machine, which
 * links this one (linked_commands.c); its exit status. */
int linked_command_back(const struct backmux_store *store, const char *machine, const char *verb, int argc, char **argv,
                        int target, const char *name);
/* Chat history across linked machines (linked_chat.c). The logs this
 * machine sent over one connection, and how far. */
/* This machine's layouts as the list's "y NAME LINE" lines into out
 * (linked_layouts.c); their length. */
size_t linked_layouts_list(const char *home, char *out, size_t cap);

#define LINKED_CHAT_LOGS 16
/* Move a renamed log with its original link key under the store lock. */
void linked_chat_rename(const struct backmux_store *store, const char *from, const char *to);
struct linked_chat_log {
    char key[ALIAS_MAX_LEN + 1];
    dev_t device;
    ino_t inode;
    off_t sent;
    off_t tail_end; /* the lines before it were there when the connection began: history */
};
struct linked_chat_feed {
    bool scanned, live; /* finish the initial history before sending new lines */
    bool pending; /* another batch is ready without a file change */
    int n;
    struct linked_chat_log logs[LINKED_CHAT_LOGS];
};
/* The new lines of this machine's chat logs, as "c" lines into out (at most
 * cap bytes; the rest the next time), "h" for those there when the
 * connection began: their length. */
size_t linked_chat_collect(const struct backmux_store *store, struct linked_chat_feed *f, char *out, size_t cap);
/* A "c" or "h" line from machine, whose store ID is peer_id: kept once. */
void linked_chat_keep(const struct backmux_store *store, const char *machine, const char *peer_id, const char *line);
/* One person on linked machines (linked_person.c): the chat name and chat
 * window as one link has sent them. collect: the "person", "chat taken" and
 * "draft" lines for the machine kept as keep_as, into out; their length.
 * line: acts on such a line from it (joins: this side ran remote link);
 * false for any other line. */
struct linked_person {
    char me[ALIAS_MAX_LEN + 1]; /* the chat name last sent */
    char active[64];            /* chat/NAME.active as last looked at */
    bool looked;
};
/* Arm local watches before reading the list, chat and held messages. */
bool linked_watch_paths(struct backmux_event_watch *w, const struct backmux_store *store,
                        const char *home, const char *name, const struct linked_person *person);
size_t linked_person_collect(const struct backmux_store *store, const char *home, const char *keep_as,
                             struct linked_person *p, char *out, size_t cap);
bool linked_person_line(const struct backmux_store *store, const char *home, const char *keep_as, bool joins,
                        const char *line);
/* backmux msg NAME@MACHINE (linked_msgs.c): argv as given to msg, with
 * argv[target] the target. Its exit status, or -2 when the generic
 * forward should run it (--received, --help, no text). */
int linked_msg(const struct backmux_store *store, const char *home, const char *machine, const char *name, int argc,
               char **argv, int target);
/* backmux remote _flush MACHINE: sends the messages held for machine, in
 * order, until one cannot be sent; and whether any are held. */
int linked_flush(const struct backmux_store *store, const char *home, const char *machine);
bool linked_queue_waiting(const struct backmux_store *store, const char *machine);
/* BACKMUX_LINK_SENDER: "LABEL HOST MACHINE-ID". */
#define LINKED_SENDER_MAX 192
/* Runs backmux WORDS on machine over the link, with sender (NULL: none) as
 * BACKMUX_LINK_SENDER there; its output on ours, or dropped when quiet.
 * Its exit status, or -1 when the link is down and nothing ran. */
int linked_words_back(const struct backmux_store *store, const char *machine, char **words, int n, const char *sender,
                      bool quiet);
/* backmux remote _run NAME TOKEN: runs the command that the terminal or
 * command on NAME waiting with TOKEN sends. */
int linked_run_back(const char *home, const char *name, const char *token);
/* A stream from machine NAME, which links this one: asks its link, through
 * <store>/links/NAME.sock, to send "open TOKEN ID GEN 0|1" (id and gen
 * given; 1: resume), "files TOKEN ID" (gen NULL), or "run TOKEN" (id NULL)
 * to NAME, and waits up to 20 seconds for NAME to connect. The stream, or
 * -1 with a message on standard error. */
int linked_back(const struct backmux_store *store, const char *name, const char *id, const char *gen, bool resume);
/* Copies bytes from a_in to b_out and from b_in to a_out until either side
 * ends (linked_streams.c). */
void linked_copy_both(int a_in, int a_out, int b_in, int b_out);
/* The recording of process ID, read from another machine (linked_files.c):
 * serve answers on in and out; exec is backmux remote _files NAME ID. */
#define LINKED_FILES_READ_MAX (1024 * 1024)
int linked_files_serve(const struct backmux_store *store, const char *id, int in, int out);
int linked_files_exec(const struct backmux_store *store, const char *home, const char *name, const char *id);
/* The copies of NAME's recordings kept here (console/link_files.h) go:
 * backmux remote rm NAME. */
void linked_files_forget(const struct backmux_store *store, const char *name);
/* backmux remote rename OLD NEW, for a machine that links this one
 * (linked_rename.c). The name is kept for its host name as the setting
 * LINKED_NAME_KEY HOST; LINKED_RENAMED, sent to <store>/links/OLD.sock,
 * ends the link's connection here, and the link connects again under the
 * new name. */
#define LINKED_NAME_KEY "linked-name."
#define LINKED_RENAMED "renamed\n"
/* The caller holds the returned descriptor until its listener and list
 * are removed. A socket alone cannot reserve a name on hosts without IPC. */
int linked_reserve_name(const struct backmux_store *store, const char *home, const char *from,
                        char keep[ALIAS_MAX_LEN + 1]);
int linked_rename(const struct backmux_store *store, const char *home, const char *old, const char *name);
/* backmux NAME typed in a pane a linked machine's terminal holds
 * (linked_open.c). held_by: whether a terminal on another machine holds
 * process id now, and its name for that machine in by. open_there: asks
 * that terminal to open what (a process ID, or @LAYOUT) as a new pane
 * beside from, name its name; the exit status. open_pane: backmux remote
 * _open MACHINE WHAT FROM NAME, there. */
bool linked_held_by(const struct backmux_store *store, const char *id, char *by, size_t n);
int linked_open_there(const struct backmux_store *store, const char *by, const char *what, const char *from, const char *name);
int linked_open_pane(const struct backmux_store *store, int argc, char **argv);
/* backmux remote rename OLD NEW for a machine added here (remote_rename.c).
 * claim: a machine now has this name, so it no longer names the machine it
 * was renamed from (<store>/links/NAME.renamed goes). */
void remote_claim_name(const struct backmux_store *store, const char *name);
int remote_rename(const struct backmux_store *store, const char *home, const char *old, const char *name);
/* The link to machine name runs in the background as backmux remote _link
 * NAME, in a session of its own: start starts it; stop ends it and waits up
 * to 3 s for it to go (remote_cmd.c). */
void remote_link_start(const char *name);
void remote_link_stop(const struct backmux_store *store, const char *name);
/* backmux remote serve --console ID --from HOST --gen GEN [--resume]: that
 * process's console on standard input and output (linked_hold). ARGS
 * start at ID. */
int linked_serve_console(const struct backmux_store *store, int argc, char **argv);
/* backmux remote _console NAME ID GEN, for a terminal's pane: the stream
 * to process ID on machine NAME, for generation GEN, kept through a drop
 * for the grace period (linked_relay.c). */
int linked_console_exec(const struct backmux_store *store, const char *home, const char *name, const char *id,
                        const char *gen);
/* backmux remote _reverse NAME TOKEN ID GEN [--resume]: process ID's
 * console here, held for the terminal on NAME that waits with TOKEN
 * (serve --accept there). ARGS start at NAME. */
int linked_reverse(const struct backmux_store *store, const char *home, int argc, char **argv);
/* backmux remote serve --accept TOKEN: standard input and output to the
 * terminal here that waits with TOKEN. */
int linked_serve_accept(const struct backmux_store *store, const char *token);

/* The process's own machine's side of a stream (linked_held.c). */
#define LINKED_GRACE_MS 60000
#define LINKED_REFUSAL "backmux: console already attached\n"
/* LINKED_GRACE_MS, or BACKMUX_TEST_LINK_GRACE_MS when a test sets it. */
int64_t linked_grace_ms(void);
/* Copies between in/out, the stream to machine `by`, and the console of
 * process id, held for `by` and generation gen. A resume is admitted only
 * while `by` holds it for gen; otherwise LINKED_REFUSAL is sent. When the
 * stream drops, the process stays held for the grace period, then the
 * console is let go and the primary here is told to return the process to
 * the place it left. An exit status. */
int linked_hold(const struct backmux_store *store, const char *id, const char *by, const char *addr, const char *gen,
                bool resume, int in, int out);

/* Remote ACP harness deployment and OAuth login (remote_agent.c). */
int remote_agent_install(const char *home, const char *host, const char *harness);
int remote_agent_auth(const struct backmux_store *store, const char *home, const char *host, const char *harness,
                      int extra_argc, char **extra_argv);

#include "shim_relay.h"

struct remote_auth_approval {
    const struct backmux_store *store;
    const char *home;
    const char *host;
    const char *harness;
    bool pending;
    char req_id[64];
    int64_t deadline_ms;
};
enum shim_oauth_decision remote_auth_approve_start(void *vctx, const char *url, char *err, size_t err_n);
enum shim_oauth_decision remote_auth_approve_poll(struct remote_auth_approval *ctx, char *err, size_t err_n);
void remote_auth_approve_cancel(struct remote_auth_approval *ctx);

/* Durable ACP broker serve, sandbox launch, and record launch (remote_acp_serve.c, remote_acp_sandbox.c). */
int remote_acp_sandbox_spawn(void *vctx, const char *id, const char *cwd, const char *policy_name,
                             const char *mcp_bridge_dir,
                             const char *const *argv, size_t argc,
                             const char *const *env_pairs, size_t env_count,
                             bm_acp_sandbox_child_t *out, char *err, size_t err_cap);
int remote_acp_run_broker(const struct backmux_store *store, const char *host, const char *cwd,
                          const char *agent, const char *session_id, const char *role, bool use_vault, int argc, char **argv);
#define ACP_MAX_SECRET_REFS 64
int remote_acp_serve(const struct backmux_store *store, int argc, char **argv);
int remote_acp_serve_as_record(const struct backmux_store *store, const char *name, const char *host,
                               const char *cwd, const char *agent, const char *policy, const char *role,
                               const char *system_prompt,
                               int sandbox_mode, bool use_vault, const char *const *refs, int ref_count,
                               const char *const *add_dirs, int add_dir_count,
                               int argc, char **argv);
