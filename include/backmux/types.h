#pragma once
#ifndef BACKMUX_TYPES_H
#define BACKMUX_TYPES_H

/* Shared domain types crossing module boundaries. Definitions only, no code.
 * config.h supplies the fixed-width integer / POSIX types and the size macros
 * (BACKMUX_PATH_MAX, ID_STR_LEN, ALIAS_MAX_LEN, ...) used below. */
#include "backmux/config.h"

struct backmux_recipe {
    int argc;
    char **argv;
    char executable[BACKMUX_PATH_MAX];
    bool has_executable;
    int envc;
    char **env;
    int secretc;
    char **secrets; /* ENV=SECRET_NAME references only, never values */
    bool mode_interactive;
    bool mode_tty;
    bool mode_detach;
    bool mode_wait; /* a waiter records the exit code (-w; implied by foreground, --rm, --restart) */
    bool split_output;
    bool compressed_output;
    bool allow_multi;
    bool mode_chat;  /* retained broker-composited chat mode; current CLI launches leave this false */
    bool mode_shell; /* launched with backmux shell */
    int chat_key;    /* broker-chat toggle key following the prefix */
    bool has_chat_key;
    bool has_keys;   /* broker-interpreted prefix and detach keys are recorded */
    int lead_key, detach_key;
    char working[BACKMUX_PATH_MAX]; /* recall working directory; absent = current directory */
    bool has_working;
    bool explicit_working;
    bool explicit_command;
    bool has_size;   /* placed with --size: redial replays it */
    int size_cols, size_rows;
    char env_source[BACKMUX_PATH_MAX]; /* shell code sourced when recall rebuilds a hosting shell (set NAME source=FILE) */
    bool has_env_source;
    char shell[BACKMUX_PATH_MAX]; /* Shell on (set NAME shell=SHELL): the program is typed into this shell at launch */
    bool has_shell;
    char host[ALIAS_MAX_LEN + 1]; /* --host: the configured remote machine it runs on (store/remotes.c) */
    bool has_host;
    char restart_policy[64];
    int restart_delay_seconds;
    bool has_restart_policy;
    bool has_restart_delay;
    bool sandbox;
    bool sandbox_read_only;
    char sandbox_network[64];
    bool has_sandbox_network;
    int sandbox_mountc;
    char **sandbox_mounts; /* HOST:PATH[:ro] specs */
    int sandbox_tmpfsc;
    char **sandbox_tmpfs;  /* target paths */
    int sandbox_portc;
    char **sandbox_ports;  /* [HOSTIP:]HOSTPORT:PORT specs */
    char policy[65];
    bool has_policy;
    bool sandbox_explicit;
};

/* What a terminal process was doing when last observed (store/term_state.c):
 * the launch says how it started; this says where the person left it, so a
 * saved terminal can be rebuilt that way. */
struct backmux_term_state {
    int64_t observed_unix_ns;
    int argc;                      /* the program running now, read from the live process */
    char **argv;
    char exe[BACKMUX_PATH_MAX];        /* observed executable path, independent of argv[0] */
    bool hosting_shell;            /* that program is a shell hosting the person's commands */
    char cwd[BACKMUX_PATH_MAX];       /* its current directory */
    unsigned rows, cols;          /* zero when unavailable */
    int children;                  /* its live child processes, background jobs included */
    char foreground[16];           /* a hosting shell's: idle, workload, pipeline, unavailable */
    bool foreground_unread;        /* the latest look could not read it: foreground and workload are the last read */
    pid_t workload_pid;            /* workload, pipeline: the foreground group's leader */
    char workload_cwd[BACKMUX_PATH_MAX];
    int workload_argc;
    char **workload_argv;
};

struct backmux_initial_launch {
    char executable[BACKMUX_PATH_MAX], cwd[BACKMUX_PATH_MAX];
    char restart_policy[64];
    int argc, envc;
    char **argv, **env;
    bool interactive, tty, detached, auto_remove;
};

struct backmux_run_record {
    int version;
    char id[ID_STR_LEN];
    char execution_id[33];
    char execution_results[32 * 41]; /* 32 entries of at most 40 bytes and a separator */
    char run_id[ID_STR_LEN];
    char name[ALIAS_MAX_LEN + 1];
    char console_sock[BACKMUX_PATH_MAX];
    pid_t pid;
    pid_t pgid;
    pid_t sid;
    int64_t start_unix_ns;
    int64_t created_unix_ns;
    uid_t uid;
    gid_t gid;
    char log_path[BACKMUX_PATH_MAX];
    char boot_id[128];
    uint64_t proc_starttime_ticks;
    uint64_t exe_dev;
    uint64_t exe_ino;
    char cmdline[BACKMUX_PATH_MAX];
    char started_at[64];
    char created_at[64];
    char ended_at[64];
    char state[16];
    int exit_code;
    int term_signal;
    char launch_error[64];
    uid_t invoked_by_uid;
    gid_t invoked_by_gid;
    char invoked_by_user[128];
    bool invoked_via_sudo;
    bool has_log;
    bool has_boot;
    bool has_started_at;
    bool has_ended_at;
    bool has_state;
    bool has_exit_code;
    bool has_term_signal;
    bool has_launch_error;
    bool has_invocation;
    bool has_name;
    bool has_created_at;
    char effective_home[BACKMUX_PATH_MAX];
    bool dynamic_home;
    bool has_console;
    bool saved;
    bool protected, has_protected;
    bool auto_remove; /* --rm: removed as soon as it ends */
    int64_t log_start; /* where this run's output starts in the log (redials append) */
    uint64_t pid_ns;  /* Linux: the launching PID namespace (inode of /proc/self/ns/pid); 0 = unknown */
    bool liveness_lock; /* its supervisor holds a lifetime lock on the log (the fallback) */
    pid_t broker_pid;   /* a TTY process's console broker, a session leader: it speaks for the process */
    bool has_broker;
    char sandbox_dir[128]; /* per-launch sandbox proxy dir basename under <store>/sandbox/ */
    bool has_sandbox_dir;
    bool acp_broker;       /* true for durable ACP broker server records (`backmux acp --serve`) */
    bool has_acp_broker;
    struct backmux_recipe recipe;
    struct backmux_initial_launch initial;
    bool has_observed;
    char observed_exe[BACKMUX_PATH_MAX];
    char observed_cwd[BACKMUX_PATH_MAX];
    int observed_argc;
    char **observed_argv;
    bool has_term;
    struct backmux_term_state term;
};

enum run_state { STATE_RUNNING, STATE_EXITED, STATE_STALE, STATE_FAILED, STATE_UNKNOWN, STATE_CREATED };

enum store_kind { STORE_USER_LOCAL, STORE_SYSTEM_MANAGED };

struct backmux_store {
    enum store_kind kind;
    char base[BACKMUX_PATH_MAX];
    char record_dir[BACKMUX_PATH_MAX];
    char log_dir[BACKMUX_PATH_MAX];
    char public_dir[BACKMUX_PATH_MAX];
    char console_dir[BACKMUX_PATH_MAX];
};

struct backmux_invocation {
    bool euid_root;
    bool requested_system;
    bool quiet;
    bool docker_run; /* invoked via the Docker-shaped `run` verb: Docker-exact output */
    bool have_sudo_user;
    uid_t invoking_uid;
    gid_t invoking_gid;
    char invoking_user[128];
    char invoking_home[BACKMUX_PATH_MAX];
};

enum resolve_scope { RESOLVE_USER_LOCAL, RESOLVE_SYSTEM_MANAGED, RESOLVE_NOT_FOUND, RESOLVE_ERROR };

struct backmux_resolved_target {
    enum resolve_scope scope;
    char id[ID_STR_LEN];
    struct backmux_store store;
    bool requires_root;
};

struct backmux_public_index {
    char id[ID_STR_LEN];
    char name[ALIAS_MAX_LEN + 1];
    bool root_managed;
    bool has_name;
    char state_hint[16];
    char type[12];
    char started_at[64];
    char created_at[64];
    char finished_at[64];
    char observed_ports[BACKMUX_PATH_MAX]; /* live ports root last saw, ", "-joined */
    pid_t pid;
    pid_t pgid;
    pid_t sid;
    int exit_code;
    bool running;
    bool has_state;
    bool has_exit_code;
};

enum id_token_scope { ID_TOKEN_PLAIN, ID_TOKEN_USER, ID_TOKEN_SYSTEM, ID_TOKEN_INVALID };

#endif /* BACKMUX_TYPES_H */
