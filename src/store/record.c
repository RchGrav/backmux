#include <stddef.h>

#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/store.h"
#include "backmux/core.h"
#include "store_internal.h"

/* The record schema, as one field table. The private writer walks it below,
 * the strict reader walks it in record_read.c; a field added here is written,
 * read, and presence-tracked without further code. Keys are snake_case. */

#define F(key, type, flags, memb) \
    { key, type, flags, 0, offsetof(struct backmux_run_record, memb), RF_ALWAYS }
#define FH(key, type, flags, memb, has) \
    { key, type, flags, 0, offsetof(struct backmux_run_record, memb), offsetof(struct backmux_run_record, has) }
#define S(key, flags, memb) \
    { key, RF_STR, flags, sizeof(((struct backmux_run_record *)0)->memb), offsetof(struct backmux_run_record, memb), RF_ALWAYS }
#define SH(key, flags, memb, has) \
    { key, RF_STR, flags, sizeof(((struct backmux_run_record *)0)->memb), offsetof(struct backmux_run_record, memb), offsetof(struct backmux_run_record, has) }

const struct backmux_record_field backmux_record_fields[] = {
    F("saved", RF_BOOL, 0, saved),               /* backmux save: protected from sweeps */
    FH("protected", RF_BOOL, 0, protected, has_protected),
    F("dynamic_home", RF_BOOL, 0, dynamic_home),
    S("effective_home", RF_ABS, effective_home),
    F("auto_remove", RF_BOOL, 0, auto_remove),    /* --rm; absent = false */
    F("pid_ns", RF_U64, 0, pid_ns),               /* launching PID namespace; absent = 0 = unknown */
    F("liveness_lock", RF_BOOL, 0, liveness_lock), /* lifetime lock on the log; absent = false */
    F("log_start", RF_I64, 0, log_start),         /* offset in the stored log */
    F("split_output", RF_BOOL, 0, recipe.split_output),
    F("compressed_output", RF_BOOL, 0, recipe.compressed_output),
    FH("broker_pid", RF_PID, 0, broker_pid, has_broker), /* a TTY process's console broker */
    FH("size_cols", RF_INT, 0, recipe.size_cols, recipe.has_size), /* --size */
    FH("size_rows", RF_INT, 0, recipe.size_rows, recipe.has_size),
    FH("chat_key", RF_INT, 0, recipe.chat_key, recipe.has_chat_key), /* backmux shell: lead key, then this */
    FH("lead_key", RF_INT, 0, recipe.lead_key, recipe.has_keys),     /* backmux shell: keys its broker reads */
    FH("detach_key", RF_INT, 0, recipe.detach_key, recipe.has_keys),
    SH("working", RF_ABS, recipe.working, recipe.has_working), /* recall working directory; absent = current directory */
    F("explicit_working", RF_BOOL, 0, recipe.explicit_working),
    F("explicit_command", RF_BOOL, 0, recipe.explicit_command),
    SH("executable", RF_ABS, recipe.executable, recipe.has_executable),
    F("version", RF_INT, RF_REQ, version),
    S("id", RF_REQ, id),
    S("execution_id", 0, execution_id),
    S("execution_results", 0, execution_results),
    S("run_id", RF_WRONLY, run_id),               /* reader defaults run_id <- id */
    F("pid", RF_PID, RF_REQ, pid),
    F("pgid", RF_PID, RF_REQ, pgid),
    F("sid", RF_PID, RF_REQ, sid),
    F("start_unix_ns", RF_I64, 0, start_unix_ns),
    F("created_unix_ns", RF_I64, 0, created_unix_ns), /* reader defaults <- start */
    SH("name", RF_ALIAS, name, has_name),
    SH("started_at", 0, started_at, has_started_at),
    SH("created_at", 0, created_at, has_created_at), /* reader defaults <- started_at */
    SH("ended_at", 0, ended_at, has_ended_at),
    SH("state", 0, state, has_state),
    FH("exit_code", RF_INT, 0, exit_code, has_exit_code),
    FH("term_signal", RF_INT, 0, term_signal, has_term_signal),
    SH("launch_error", 0, launch_error, has_launch_error),
    SH("console_sock", RF_ABS, console_sock, has_console),
    SH("restart", RF_NONEMPTY, recipe.restart_policy, recipe.has_restart_policy),
    SH("env_source", RF_ABS, recipe.env_source, recipe.has_env_source), /* the environment source (set NAME source=FILE) */
    SH("shell", RF_ABS, recipe.shell, recipe.has_shell), /* Shell on: the shell the program is typed into (set NAME shell=) */
    SH("host", RF_ALIAS, recipe.host, recipe.has_host), /* --host: the remote machine it runs on */
    F("sandbox", RF_BOOL, 0, recipe.sandbox),
    F("sandbox_explicit", RF_BOOL, 0, recipe.sandbox_explicit),
    F("sandbox_read_only", RF_BOOL, 0, recipe.sandbox_read_only),
    SH("sandbox_network", RF_NONEMPTY, recipe.sandbox_network, recipe.has_sandbox_network),
    SH("policy", RF_NONEMPTY, recipe.policy, recipe.has_policy),
    SH("sandbox_dir", RF_NONEMPTY, sandbox_dir, has_sandbox_dir),
    FH("acp_broker", RF_BOOL, 0, acp_broker, has_acp_broker),
    FH("restart_delay_seconds", RF_INT, 0, recipe.restart_delay_seconds, recipe.has_restart_delay),
    FH("invoked_by_uid", RF_UID, 0, invoked_by_uid, has_invocation),
    FH("invoked_by_gid", RF_GID, 0, invoked_by_gid, has_invocation),
    SH("invoked_by_user", 0, invoked_by_user, has_invocation),
    FH("invoked_via_sudo", RF_BOOL, 0, invoked_via_sudo, has_invocation),
    F("uid", RF_UID, RF_REQ, uid),
    F("gid", RF_GID, RF_REQ, gid),
    SH("log_path", 0, log_path, has_log),
    SH("boot_id", 0, boot_id, has_boot),
    F("proc_starttime_ticks", RF_U64, RF_REQ, proc_starttime_ticks),
    F("exe_dev", RF_U64, RF_REQ, exe_dev),
    F("exe_ino", RF_U64, RF_REQ, exe_ino),
};
const size_t backmux_record_field_count = sizeof(backmux_record_fields) / sizeof(backmux_record_fields[0]);

void backmux_record_continue(struct backmux_run_record *next, const struct backmux_run_record *prior) {
    next->saved = prior->saved;
    next->recipe.allow_multi = prior->recipe.allow_multi;
    next->dynamic_home = prior->dynamic_home;
    next->has_name = prior->has_name;
    snprintf(next->name, sizeof(next->name), "%s", prior->has_name ? prior->name : "");
    int signal = prior->has_term_signal ? prior->term_signal : 0;
    int code = prior->has_exit_code ? prior->exit_code : signal ? 128 + signal : -1;
    if (!bm_execution_remember(prior->execution_id, prior->execution_results, code, signal,
                               next->execution_results, sizeof(next->execution_results)))
        memcpy(next->execution_results, prior->execution_results, sizeof(next->execution_results));
}

bool backmux_same_execution(const struct backmux_run_record *a, const struct backmux_run_record *b) {
    if (strcmp(a->id, b->id) != 0) return false;
    if (*a->execution_id || *b->execution_id) return strcmp(a->execution_id, b->execution_id) == 0;
    /* Records written before execution IDs can only identify the observed process. */
    return a->start_unix_ns == b->start_unix_ns && a->pid == b->pid &&
           a->proc_starttime_ticks == b->proc_starttime_ticks && !strcmp(a->boot_id, b->boot_id);
}

bool backmux_execution_code(const struct backmux_run_record *current, const struct backmux_run_record *wanted, int *code) {
    if (strcmp(current->id, wanted->id) != 0) return false;
    if (!backmux_same_execution(current, wanted))
        return bm_execution_exit(wanted->execution_id, current->execution_results, code);
    if (!current->has_exit_code && !current->has_term_signal) return false;
    *code = current->has_exit_code ? current->exit_code : 128 + current->term_signal;
    return true;
}

void backmux_record_init_running(struct backmux_run_record *r,
                              const char *id,
                              const char *log_path,
                              pid_t pid, pid_t pgid, pid_t sid,
                              int64_t start_unix_ns,
                              int64_t created_unix_ns) {
    memset(r, 0, sizeof(*r));
    r->version = 1;
    snprintf(r->id, sizeof(r->id), "%s", id);
    snprintf(r->run_id, sizeof(r->run_id), "%s", id);
    r->pid = pid;
    r->pgid = pgid;
    r->sid = sid;
    r->start_unix_ns = start_unix_ns;
    r->created_unix_ns = created_unix_ns;
    backmux_format_rfc3339_utc_from_ns(start_unix_ns, r->started_at, sizeof(r->started_at));
    r->has_started_at = true;
    backmux_format_rfc3339_utc_from_ns(created_unix_ns, r->created_at, sizeof(r->created_at));
    r->has_created_at = true;
    snprintf(r->state, sizeof(r->state), "running");
    r->has_state = true;
    r->uid = geteuid();
    r->gid = getegid();
    r->has_log = true;
    snprintf(r->log_path, sizeof(r->log_path), "%s", log_path);
}

void backmux_emit_kv(FILE *f, bool *first, const char *key) {
    fprintf(f, "%s  \"%s\": ", *first ? "" : ",\n", key);
    *first = false;
}

void backmux_emit_kv_str(FILE *f, bool *first, const char *key, const char *val) {
    backmux_emit_kv(f, first, key);
    fputc('"', f);
    backmux_json_escape(f, val);
    fputc('"', f);
}

static void emit_fields(FILE *f, bool *first, const struct backmux_run_record *r) {
    for (size_t i = 0; i < backmux_record_field_count; i++) {
        const struct backmux_record_field *fs = &backmux_record_fields[i];
        const char *p = (const char *)r + fs->off;
        if (fs->has_off != RF_ALWAYS && !*(const bool *)((const char *)r + fs->has_off)) {
            continue;
        }
        switch (fs->type) {
        case RF_STR: backmux_emit_kv_str(f, first, fs->key, p); break;
        case RF_BOOL: backmux_emit_kv(f, first, fs->key); fputs(*(const bool *)p ? "true" : "false", f); break;
        case RF_INT: backmux_emit_kv(f, first, fs->key); fprintf(f, "%d", *(const int *)p); break;
        case RF_I64: backmux_emit_kv(f, first, fs->key); fprintf(f, "%" PRId64, *(const int64_t *)p); break;
        case RF_U64: backmux_emit_kv(f, first, fs->key); fprintf(f, "%" PRIu64, *(const uint64_t *)p); break;
        case RF_PID: backmux_emit_kv(f, first, fs->key); fprintf(f, "%ld", (long)*(const pid_t *)p); break;
        case RF_UID: backmux_emit_kv(f, first, fs->key); fprintf(f, "%u", (unsigned)*(const uid_t *)p); break;
        case RF_GID: backmux_emit_kv(f, first, fs->key); fprintf(f, "%u", (unsigned)*(const gid_t *)p); break;
        }
    }
}

struct record_emit_ctx {
    const struct backmux_run_record *r;
    int argc;
    char **argv;
};

void backmux_record_initial_launch(struct backmux_run_record *r, int argc, char **argv, const char *cwd) {
    struct backmux_initial_launch *initial = &r->initial;
    *initial = (struct backmux_initial_launch){.argc = argc, .argv = argv, .envc = r->recipe.envc, .env = r->recipe.env,
                                            .interactive = r->recipe.mode_interactive, .tty = r->recipe.mode_tty,
                                            .detached = r->recipe.mode_detach, .auto_remove = r->auto_remove};
    snprintf(initial->executable, sizeof(initial->executable), "%s", r->recipe.executable);
    snprintf(initial->cwd, sizeof(initial->cwd), "%s", cwd);
    snprintf(initial->restart_policy, sizeof(initial->restart_policy), "%s", r->recipe.restart_policy);
}

static void emit_initial(FILE *f, bool *first, const struct backmux_initial_launch *initial) {
    if (!initial->argc) return;
    backmux_emit_kv(f, first, "initial_launch");
    fputs("{", f);
    bool in = true;
    backmux_emit_kv_str(f, &in, "executable", initial->executable);
    backmux_emit_kv_str(f, &in, "cwd", initial->cwd);
    backmux_emit_kv_str(f, &in, "restart", initial->restart_policy);
    backmux_emit_kv(f, &in, "argv");
    backmux_write_json_argv(f, initial->argc, initial->argv);
    if (initial->envc) {
        backmux_emit_kv(f, &in, "env");
        backmux_write_json_argv(f, initial->envc, initial->env);
    }
    fprintf(f, ", \"tty\": %s, \"interactive\": %s, \"detach\": %s, \"auto_remove\": %s }",
            initial->tty ? "true" : "false", initial->interactive ? "true" : "false",
            initial->detached ? "true" : "false", initial->auto_remove ? "true" : "false");
}

static void emit_launch_details(FILE *f, bool *first, const struct backmux_run_record *r) {
    if (r->has_term) {
        const struct backmux_term_state *t = &r->term;
        backmux_emit_kv(f, first, "terminal");
        fprintf(f, "{ \"observed_unix_ns\": %" PRId64 ", \"argv\": ", t->observed_unix_ns);
        backmux_write_json_argv(f, t->argc, t->argv);
        fprintf(f, ", \"hosting_shell\": %s, \"children\": %d, \"cwd\": \"", t->hosting_shell ? "true" : "false",
                t->children);
        backmux_json_escape(f, t->cwd);
        fputc('"', f);
        if (t->exe[0]) {
            fprintf(f, ", \"exe\": \"");
            backmux_json_escape(f, t->exe);
            fputc('"', f);
        }
        if (t->rows && t->cols) fprintf(f, ", \"rows\": %u, \"cols\": %u", t->rows, t->cols);
        if (t->hosting_shell) {
            fprintf(f, ", \"foreground\": \"");
            backmux_json_escape(f, t->foreground);
            fputc('"', f);
            if (t->foreground_unread) fprintf(f, ", \"foreground_unread\": true");
            if (t->workload_argc > 0) {
                fprintf(f, ", \"workload\": { ");
                fprintf(f, "\"pid\": %ld, ", (long)t->workload_pid);
                fprintf(f, "\"argv\": ");
                backmux_write_json_argv(f, t->workload_argc, t->workload_argv);
                fprintf(f, ", \"cwd\": \"");
                backmux_json_escape(f, t->workload_cwd);
                fprintf(f, "\" }");
            }
        }
        fprintf(f, " }");
    }
    if (r->recipe.envc > 0 && r->recipe.env) {
        backmux_emit_kv(f, first, "env");
        backmux_write_json_argv(f, r->recipe.envc, r->recipe.env);
    }
    if (r->recipe.secretc > 0 && r->recipe.secrets) {
        backmux_emit_kv(f, first, "secrets");
        backmux_write_json_argv(f, r->recipe.secretc, r->recipe.secrets);
    }
    if (r->recipe.sandbox_mountc > 0 && r->recipe.sandbox_mounts) {
        backmux_emit_kv(f, first, "sandbox_mounts");
        backmux_write_json_argv(f, r->recipe.sandbox_mountc, r->recipe.sandbox_mounts);
    }
    if (r->recipe.sandbox_tmpfsc > 0 && r->recipe.sandbox_tmpfs) {
        backmux_emit_kv(f, first, "sandbox_tmpfs");
        backmux_write_json_argv(f, r->recipe.sandbox_tmpfsc, r->recipe.sandbox_tmpfs);
    }
    if (r->recipe.sandbox_portc > 0 && r->recipe.sandbox_ports) {
        backmux_emit_kv(f, first, "sandbox_ports");
        backmux_write_json_argv(f, r->recipe.sandbox_portc, r->recipe.sandbox_ports);
    }
    if (r->recipe.mode_interactive || r->recipe.mode_tty || r->recipe.mode_detach || r->recipe.mode_wait ||
        r->recipe.allow_multi || r->recipe.mode_chat || r->recipe.mode_shell) {
        backmux_emit_kv(f, first, "mode");
        const char *sep = "{";
        if (r->recipe.mode_interactive) { fprintf(f, "%s\"interactive\": true", sep); sep = ", "; }
        if (r->recipe.mode_tty) { fprintf(f, "%s\"tty\": true", sep); sep = ", "; }
        if (r->recipe.mode_detach) { fprintf(f, "%s\"detach\": true", sep); sep = ", "; }
        if (r->recipe.mode_wait) { fprintf(f, "%s\"wait\": true", sep); sep = ", "; }
        if (r->recipe.allow_multi) { fprintf(f, "%s\"allow_multi\": true", sep); sep = ", "; }
        if (r->recipe.mode_chat) { fprintf(f, "%s\"chat\": true", sep); sep = ", "; }
        if (r->recipe.mode_shell) { fprintf(f, "%s\"shell\": true", sep); sep = ", "; }
        fprintf(f, "}");
    }
}

static int emit_record_json(FILE *f, void *vctx) {
    const struct record_emit_ctx *c = vctx;
    const struct backmux_run_record *r = c->r;
    bool first = true;
    fprintf(f, "{\n");
    emit_fields(f, &first, r);
    backmux_emit_kv(f, &first, "argv");
    backmux_write_json_argv(f, c->argc, c->argv);
    emit_initial(f, &first, &r->initial);
    backmux_emit_kv(f, &first, "normalized");
    fprintf(f, "{ \"argv\": ");
    backmux_write_json_argv(f, c->argc, c->argv);
    fprintf(f, " }");
    if (r->has_observed) {
        backmux_emit_kv(f, &first, "observed");
        fprintf(f, "{ \"exe\": \"");
        backmux_json_escape(f, r->observed_exe);
        fprintf(f, "\", \"argv\": ");
        backmux_write_json_argv(f, r->observed_argc, r->observed_argv);
        fprintf(f, ", \"cwd\": \"");
        backmux_json_escape(f, r->observed_cwd);
        fprintf(f, "\" }");
    }
    emit_launch_details(f, &first, r);
    fprintf(f, "\n}\n");
    return 0;
}

int backmux_write_record_atomic(const char *dir, const struct backmux_run_record *r, int argc, char **argv, char *out_json_path, size_t out_n) {
    struct backmux_run_record rec = *r;
    char name[ID_STR_LEN + 8];
    /* Writer-side defaults, so the table can write every field verbatim. */
    if (!rec.run_id[0]) {
        snprintf(rec.run_id, sizeof(rec.run_id), "%s", rec.id);
    }
    if (rec.created_unix_ns == 0) {
        rec.created_unix_ns = rec.start_unix_ns;
    }
    struct record_emit_ctx ctx = { &rec, argc, argv };
    if (backmux_checked_snprintf(name, sizeof(name), "%s.json", rec.id) != 0) {
        return -1;
    }
    return backmux_atomic_write_json(dir, name, 0600, false, emit_record_json, &ctx, out_json_path, out_n);
}

const char *backmux_record_execution_type(const struct backmux_run_record *r) {
    if (r->recipe.mode_tty) return "Terminal";
    return r->has_console || (r->recipe.mode_interactive && !r->has_started_at) ? "Pipe" : "Service";
}

bool backmux_argv_is_acp_broker(int argc, char *const *argv) {
    if (!argv || argc < 3 || !argv[0] || !argv[1] || !argv[2]) return false;
    const char *base = strrchr(argv[0], '/');
    base = base ? base + 1 : argv[0];
    if (strncmp(base, "backmux", 7) != 0) return false;
    return strcmp(argv[1], "acp") == 0 && strcmp(argv[2], "_serve") == 0;
}

bool backmux_record_is_acp_broker(const struct backmux_run_record *r) {
    if (!r) return false;
    if (r->acp_broker) return true;
    return backmux_argv_is_acp_broker(r->recipe.argc, r->recipe.argv);
}
