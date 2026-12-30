#pragma once
#ifndef BACKMUX_PLATFORM_H
#define BACKMUX_PLATFORM_H

#include "backmux/config.h"
#include "backmux/types.h"

/* The ONLY home for OS-specific knowledge about processes, boot identity,
 * paths, and accounts. Everything /proc-shaped lives behind this API; no
 * other layer opens /proc. On platforms without /proc the observation
 * primitives fail or report nothing — never fabricate. */

enum group_liveness { GROUP_SCAN_ERROR = -1, GROUP_EMPTY = 0, GROUP_ZOMBIE_ONLY = 1, GROUP_LIVE = 2 };

struct backmux_passwd_entry {
    char name[128];
    char home[BACKMUX_PATH_MAX];
    char shell[BACKMUX_PATH_MAX];
};

bool backmux_current_boot_id(char *buf, size_t n);
const char *backmux_boot_id_or_null(char buf[128]);
enum group_liveness backmux_group_session_liveness(pid_t pgid, pid_t sid);
enum group_liveness backmux_session_liveness(pid_t sid);
int backmux_count_session_escapees(pid_t sid, pid_t expected_pgid);
int backmux_read_proc_stat_tokens(pid_t pid, char *state_out, uint64_t *starttime_out);
/* A process's parent pid and short name (at most 15 characters). */
int backmux_proc_parent_and_name(pid_t pid, pid_t *ppid_out, char *name, size_t n);
int backmux_read_proc_exe(pid_t pid, uint64_t *dev, uint64_t *ino);
int backmux_proc_exe_path(pid_t pid, char *out, size_t size);
bool backmux_leader_present(pid_t pid);
int backmux_group_exists(pid_t pgid);
int backmux_proc_read_ids(pid_t pid, pid_t *pgid_out, pid_t *sid_out, char *state_out);
int backmux_proc_read_cpu_rss(pid_t pid, uint64_t *cpu_ticks_out, uint64_t *rss_bytes_out);
int backmux_proc_fd_target(pid_t pid, int fd, char *out, size_t n);
int backmux_proc_terminal_size(pid_t pid, unsigned *rows, unsigned *cols);

/* A process's argument vector, NUL-separated as the kernel keeps it: *len
 * bytes in out (cut to n). How the compositor tells an agent harness from
 * any other program; a script's interpreter (node, python) shows in argv[0]
 * and the script in argv[1], which the name alone (comm) never says. */
int backmux_proc_cmdline(pid_t pid, char *out, size_t n, size_t *len);
/* A process's whole argument vector, allocated (backmux_free_argv_alloc), every
 * argument whole and empty ones kept: what rebuilding a program needs. */
int backmux_proc_argv(pid_t pid, char ***argv_out, int *argc_out);
/* The foreground process group of the terminal pid has as its controlling
 * terminal (what the person's keys reach): a shell's job, say. */
int backmux_proc_foreground_group(pid_t pid, pid_t *pgid_out);
/* A process's working directory, for a new terminal opened beside it. */
int backmux_proc_cwd(pid_t pid, char *out, size_t n);
/* cb(child, ctx) for pid's direct children; nonzero cb stops the walk. */
int backmux_proc_for_each_child(pid_t pid, int (*cb)(pid_t child, void *ctx), void *ctx);
/* The whole machine's CPU time so far, busy and in all (any unit, the same
 * for both), and its memory in bytes: total and available to programs. */
int backmux_system_cpu_times(uint64_t *busy, uint64_t *total);
int backmux_system_memory(uint64_t *total, uint64_t *available);

/* Read visible parent and group relationships in one process table walk.
 * The process name is borrowed until the callback returns. */
typedef void (*backmux_relation_fn)(void *ctx, pid_t pid, pid_t parent, pid_t group, pid_t session, const char *name);
int backmux_process_relations(backmux_relation_fn emit, void *ctx, bool *denied);
/* cb(pid, ctx) for every live (non-zombie) process in group (pgid, sid).
 * A nonzero callback or an unreadable process table returns -1.
 * *denied is set when a candidate's ids were unreadable. */
int backmux_for_each_group_process(pid_t pgid, pid_t sid, int (*cb)(pid_t pid, void *ctx), void *ctx,
                                bool *denied);

/* cb(pid, ctx) for every live (non-zombie) process in session sid.
 * Nonzero cb aborts with rc -1; an unreadable table reads as empty (rc 0).
 * *denied is set when a candidate's ids were unreadable. */
int backmux_for_each_session_process(pid_t sid, int (*cb)(pid_t pid, void *ctx), void *ctx,
                                     bool *denied);

/* Send sig to every live process in session sid (skipping pid <= 1, getpid(),
 * and processes in skip_pgid when skip_pgid > 0). Returns the number of
 * processes signaled; *eperm_out (when non-NULL) counts EPERM failures. */
int backmux_signal_session(pid_t sid, pid_t skip_pgid, int sig, int *eperm_out);

/* Send SIGKILL to every remaining live process in session sid (skipping
 * getpid() and ignoring ESRCH). Returns the number of processes signaled. */
int backmux_kill_session_remaining(pid_t sid);

/* cb(inode, ctx) for each socket pid holds open: Linux inode or macOS opaque
 * socket handle, matching backmux_unix_socket_peers. Nonzero cb aborts with
 * rc -1. *denied is set for permission failures; other read errors return -1. */
int backmux_proc_socket_inodes(pid_t pid, int (*cb)(unsigned long long inode, void *ctx), void *ctx,
                            bool *denied);

/* cb(inode, peer, ctx) for connected Unix sockets: Linux sock_diag or macOS
 * libproc handles from readable processes (protected/other-user fd tables
 * are skipped). rc -1: read/truncation error, unsupported platform (ENOSYS),
 * or nonzero cb. Only observed kernel peer edges are emitted. */
int backmux_unix_socket_peers(int (*cb)(unsigned long long inode, unsigned long long peer, void *ctx), void *ctx);

/* A web address in the person's browser (platform/open_url.c): on WSL
 * through Windows by its full path, on macOS open, else xdg-open; no shell.
 * Only http and https addresses without blanks or quotes are opened
 * (backmux_url_openable); -1 with errno otherwise, ENOENT when no opener is
 * found. */
bool backmux_url_openable(const char *url);
int backmux_open_url(const char *url);

/* cb(pid, ctx) for each PID in the kernel snapshot (/proc on Linux, libproc
 * on macOS); nonzero cb stops the walk and is returned. rc -1 on read error
 * or truncation. Unsupported platforms have no PID entries. */
int backmux_for_each_pid(int (*cb)(pid_t pid, void *ctx), void *ctx);

/* Scan the kernel's socket tables (tcp/tcp6 LISTEN, bound unconnected
 * udp/udp6) for inodes listed in inodes[], reporting each match to cb as
 * "host:port/proto"; return 1 if cb stops the scan, -1 for an unreadable table, or 0. */
int backmux_scan_listening_sockets(const unsigned long long *inodes, size_t count,
                                int (*cb)(const char *entry, void *ctx), void *ctx);

/* resolve_*: realpath() spellings, for identity and privilege checks.
 * find_binary / absolute_existing: absolute but symlinks intact, for what a
 * program is launched as (argv[0], exec path, path arguments). */
/* Whether process pid holds the file (dev, ino) open: how a FIFO console
 * verifies the pid a client claims, as a socket's peer credentials would.
 * Linux scans /proc/<pid>/fd, macOS asks libproc; false where neither. */
bool backmux_pid_has_file_open(pid_t pid, uint64_t dev, uint64_t ino);
/* This process's PID namespace (the inode of /proc/self/ns/pid), 0 where there
 * are no PID namespaces (macOS) or it cannot be read. */
uint64_t backmux_current_pid_ns(void);
int backmux_resolve_binary_path(const char *argv0, char *out, size_t n);
int backmux_find_binary_path(const char *argv0, char *out, size_t n);
int backmux_absolute_existing_path_from_cwd(const char *token, const char *cwd, char *out, size_t n);
int backmux_resolve_existing_path_from_cwd(const char *token, const char *cwd, char *out, size_t n);
bool backmux_path_is_within_dir(const char *path, const char *dir);
int backmux_resolve_self_executable_path(const char *argv0, char *out, size_t n);
/* Capture and inspect an O_RDONLY|O_CLOEXEC fd to the running binary at
 * startup (macOS helper-spawn defense; no-op on Linux which uses /proc/self/exe). */
void backmux_capture_self_exe_fd(void);
int backmux_get_self_exe_fd(struct stat *startup_st);
int backmux_get_self_exe_errno(void);
bool backmux_self_exe_unchanged(void);
int backmux_lookup_passwd_by_uid(uid_t uid, struct backmux_passwd_entry *out);
/* Resolves the current effective user's absolute home directory: uses absolute
 * non-empty HOME when set (refusing empty or relative HOME), else falls back
 * to getpwuid(geteuid()) when HOME is unset. Returns 0 on success, -1 on error. */
int backmux_resolve_env_or_passwd_home(char *out, size_t cap);
/* Convenience wrapper returning out on success or NULL on error. */
const char *backmux_home_dir(char *out, size_t cap);
/* The shells a launch record's Shell setting offers, up to max: /etc/shells,
 * one per program name, then pwsh when it is on PATH; their count. resolve:
 * on (the login shell, $SHELL), a name among them, or a path or a program
 * on PATH, as an absolute path; -1 when none is found (platform/shells.c). */
int backmux_shells_list(char (*out)[BACKMUX_PATH_MAX], int max);
int backmux_shell_resolve(const char *value, char *out, size_t n);

/* Shared kernel event wait helper (platform/event_wait.c). Waits on any
 * combination of caller descriptors, process exit (Linux pidfd / macOS
 * EVFILT_PROC), and file or directory changes (Linux inotify / macOS
 * EVFILT_VNODE) with an exact deadline. Always arm watches BEFORE checking
 * the guarded state so changes between the check and the wait stay queued. */
#define BACKMUX_EVENT_WATCH_MAX_FDS 4
/* A link watches its directories, chat logs and inbox on macOS. */
#define BACKMUX_EVENT_WATCH_MAX_VNODES 40

enum backmux_event_mask {
    BACKMUX_EVENT_NONE    = 0,
    BACKMUX_EVENT_FD      = 1 << 0, /* a caller-added descriptor became ready / HUP */
    BACKMUX_EVENT_PATH    = 1 << 1, /* a watched file or directory changed */
    BACKMUX_EVENT_PID     = 1 << 2, /* a watched process exited */
    BACKMUX_EVENT_TIMEOUT = 1 << 3, /* timeout_ms expired */
    BACKMUX_EVENT_SIGNAL  = 1 << 4, /* interrupted by signal (EINTR) */
    BACKMUX_EVENT_ERROR   = 1 << 5, /* poll or watch setup error */
};

struct backmux_event_watch {
    int watch_fd;     /* inotify fd (Linux) or kqueue fd (macOS), -1 if unavailable */
    int pid_fd;       /* Linux pidfd, -1 if unavailable or already fired */
    int vnode_fds[BACKMUX_EVENT_WATCH_MAX_VNODES]; /* macOS O_EVTONLY fds */
    int nvnode_fds;
    int extra_fds[BACKMUX_EVENT_WATCH_MAX_FDS];    /* caller-owned pollable fds */
    short extra_revents[BACKMUX_EVENT_WATCH_MAX_FDS];
    int nextra_fds;
    /* Optional Linux filter for writes to existing files in one directory.
     * The context is borrowed until the watch is closed. */
    int filter_wd;
    bool (*accept_write)(const char *name, void *ctx);
    void *write_ctx;
    bool watching_path; /* at least one file or directory watch is active */
    bool paths_changed; /* directory watches may need to follow new paths */
    bool watching_pid;  /* process exit watch is currently armed */
    char subdir_name[32]; /* optional exact subdir name filter (Linux IN_ISDIR / macOS stat) */
    char subdir_path[BACKMUX_PATH_MAX]; /* full `<dir>/<subdir_name>` path for macOS filter */
};

void backmux_event_watch_init(struct backmux_event_watch *w);
/* Register a caller-owned fd (not closed by backmux_event_watch_close).
 * Returns its slot index (0..BACKMUX_EVENT_WATCH_MAX_FDS-1) or -1. */
int backmux_event_watch_add_fd(struct backmux_event_watch *w, int fd);
void backmux_event_watch_remove_fd(struct backmux_event_watch *w, int slot);
/* Watch a file for writes, truncation or deletion. Pass a null path to watch
 * a borrowed descriptor. Linux resolves that descriptor through /proc/self/fd. */
bool backmux_event_watch_add_file(struct backmux_event_watch *w, int fd, const char *path);
/* Watch for capacity notices and removal of a console endpoint. */
bool backmux_event_watch_add_endpoint(struct backmux_event_watch *w, const char *path);
/* Watch a directory for atomic rename, close-write, or unlink. Returns true if armed. */
bool backmux_event_watch_add_dir(struct backmux_event_watch *w, const char *dir_path);
/* Watch a directory for creation/rename/close-write/unlink (includes IN_CREATE). */
bool backmux_event_watch_add_dir_create(struct backmux_event_watch *w, const char *dir_path);
/* Watch directory entries and, on Linux, changes to file contents. Opening
 * a writable file for locking and closing it does not count as a change. */
bool backmux_event_watch_add_dir_updates(struct backmux_event_watch *w, const char *dir_path);
bool backmux_event_watch_add_filtered_dir(struct backmux_event_watch *w, const char *dir_path,
                                          bool (*accept)(const char *, void *), void *ctx);
/* Watch a parent directory ONLY for creation/rename of a specific subdirectory
 * (`target_subdir`, e.g. ".config" or "backmux"): on Linux, non-directory and
 * unrelated-name inotify events are discarded without waking callers. */
bool backmux_event_watch_add_dir_subdirs(struct backmux_event_watch *w, const char *dir_path,
                                         const char *target_subdir);
/* Watch a local process pid for exit. Automatically disarmed when it fires. */
bool backmux_event_watch_add_pid(struct backmux_event_watch *w, pid_t pid);
/* Block until any armed event fires or timeout_ms expires (< 0 = no timeout).
 * Automatically drains inotify/kqueue queues and closes a fired pidfd so
 * repeated calls never spin. Returns a bitmask of enum backmux_event_mask. */
unsigned backmux_event_watch_wait(struct backmux_event_watch *w, int timeout_ms);
/* Drain pending inotify/kqueue events when polling watch_fd in an external loop. */
unsigned backmux_event_watch_drain(struct backmux_event_watch *w);
void backmux_event_watch_close(struct backmux_event_watch *w);

#endif /* BACKMUX_PLATFORM_H */
