/* runtime/policy_apply.c - load a named launch policy, merge its sandbox
 * defaults with explicit CLI flags, prepare the sandbox configuration, and
 * inject built-in harness skip-permission CLI flags for sandboxed terminal
 * launches. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/sandbox.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux_core.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void pol_err(char *err_out, size_t err_cap, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    if (err_out && err_cap > 0) {
        (void)vsnprintf(err_out, err_cap, fmt, ap);
    } else {
        fputs("backmux: error: ", stderr);
        (void)vfprintf(stderr, fmt, ap);
        fputc('\n', stderr);
    }
    va_end(ap);
}

void backmux_policy_plan_free(struct backmux_policy_plan *plan) {
    if (!plan) return;
    backmux_free_argv_alloc(plan->argv, plan->argc);
    plan->argv = NULL;
    plan->argc = 0;
}

static char **merge_str_lists(char *const *a, size_t na, char *const *b, int nb, int *out_n) {
    *out_n = 0;
    size_t total = na + (nb > 0 ? (size_t)nb : 0);
    if (total == 0) return NULL;
    char **merged = calloc(total + 1, sizeof(*merged));
    if (!merged) return NULL;
    size_t k = 0;
    for (size_t i = 0; i < na; i++) {
        merged[k] = strdup(a[i]);
        if (!merged[k]) {
            backmux_free_argv_alloc(merged, (int)k);
            return NULL;
        }
        k++;
    }
    for (int i = 0; i < nb; i++) {
        merged[k] = strdup(b[i]);
        if (!merged[k]) {
            backmux_free_argv_alloc(merged, (int)k);
            return NULL;
        }
        k++;
    }
    merged[k] = NULL;
    *out_n = (int)k;
    return merged;
}

static int reject_sandbox_opts_without_sandbox(const struct backmux_start_options *opts,
                                               char *err_out, size_t err_cap) {
    if (opts->sandbox_mountc > 0) {
        pol_err(err_out, err_cap,
                "Backmux is not containerized and does not mount or remap volumes; "
                "pass host paths directly or use --sandbox to enable isolation");
        return BACKMUX_EXIT_USAGE;
    }
    if (opts->sandbox_read_only) {
        pol_err(err_out, err_cap, "--read-only requires --sandbox; use --sandbox to enable isolation");
        return BACKMUX_EXIT_USAGE;
    }
    if (opts->sandbox_tmpfsc > 0) {
        pol_err(err_out, err_cap, "--tmpfs requires --sandbox; use --sandbox to enable isolation");
        return BACKMUX_EXIT_USAGE;
    }
    if (opts->sandbox_network && opts->sandbox_network[0]) {
        pol_err(err_out, err_cap, "--network requires --sandbox; use --sandbox to enable isolation");
        return BACKMUX_EXIT_USAGE;
    }
    if (opts->sandbox_portc > 0) {
        pol_err(err_out, err_cap,
                "Backmux is not containerized and does not publish or forward ports; "
                "listening ports are observed automatically and shown in `backmux ps` (use --sandbox to enable isolation)");
        return BACKMUX_EXIT_USAGE;
    }
    return 0;
}

static const char *prog_basename(const char *path) {
    if (!path) return "";
    const char *slash = strrchr(path, '/');
    return slash ? slash + 1 : path;
}

static bool should_skip_injection(const char *base, int argc, char *const *argv,
                                  const char *const *skip_args, size_t skip_count) {
    for (int i = 1; i < argc; i++) {
        const char *a = argv[i];
        if (!a) continue;
        if (!strcmp(a, "acp") || !strcmp(a, "--acp") ||
            !strcmp(a, "-h") || !strcmp(a, "--help") ||
            !strcmp(a, "-v") || !strcmp(a, "--version")) {
            return true;
        }
        if (bm_acp_harness_has_permission_flag(base, a)) {
            return true;
        }
        for (size_t j = 0; j < skip_count; j++) {
            if (!strcmp(a, skip_args[j])) return true;
        }
    }
    return false;
}

static int inject_harness_skip_flags(const struct backmux_start_options *opts,
                                     struct backmux_policy_plan *plan) {
    if (!opts || opts->argc <= 0 || !opts->argv || !opts->argv[0]) return 0;
    const char *base = prog_basename(opts->argv[0]);
    const char *const *skip_args = NULL;
    size_t skip_count = 0;
    if (!bm_acp_harness_skip_permissions_args(base, &skip_args, &skip_count) ||
        !skip_args || skip_count == 0) {
        return 0;
    }
    if (should_skip_injection(base, opts->argc, opts->argv, skip_args, skip_count)) {
        return 0;
    }

    int insert_at = 1;
    if (strcmp(base, "opencode") == 0 && opts->argc >= 2 && strcmp(opts->argv[1], "run") == 0) {
        insert_at = 2;
    }

    int new_argc = opts->argc + (int)skip_count;
    char **new_argv = calloc((size_t)new_argc + 1, sizeof(*new_argv));
    if (!new_argv) return 1;
    int k = 0;
    for (int i = 0; i < insert_at; i++) {
        new_argv[k] = strdup(opts->argv[i]);
        if (!new_argv[k]) {
            backmux_free_argv_alloc(new_argv, k);
            return 1;
        }
        k++;
    }
    for (size_t j = 0; j < skip_count; j++) {
        new_argv[k] = strdup(skip_args[j]);
        if (!new_argv[k]) {
            backmux_free_argv_alloc(new_argv, k);
            return 1;
        }
        k++;
    }
    for (int i = insert_at; i < opts->argc; i++) {
        new_argv[k] = strdup(opts->argv[i]);
        if (!new_argv[k]) {
            backmux_free_argv_alloc(new_argv, k);
            return 1;
        }
        k++;
    }
    new_argv[k] = NULL;
    plan->argc = new_argc;
    plan->argv = new_argv;
    return 0;
}

int backmux_policy_prepare_sandbox(const struct backmux_invocation *inv,
                                   const struct backmux_store *store,
                                   const struct backmux_start_options *opts,
                                   const char *cwd,
                                   bool *allow_skip_perms_out,
                                   struct backmux_sandbox_cfg **sandbox_out,
                                   char *err_out,
                                   size_t err_cap) {
    *sandbox_out = NULL;
    if (allow_skip_perms_out) *allow_skip_perms_out = true;
    if (!opts) return 0;

    struct backmux_start_options merged = *opts;
    bm_policy_t *pol = NULL;
    char **m_mounts = NULL, **m_tmpfs = NULL, **m_ports = NULL;
    int n_mounts = 0, n_tmpfs = 0, n_ports = 0;
    int rc = 0;

    if (opts->policy) {
        if (!opts->policy[0]) {
            pol_err(err_out, err_cap, "--policy requires a non-empty policy name");
            return BACKMUX_EXIT_USAGE;
        }
        if (opts->host && opts->host[0]) {
            pol_err(err_out, err_cap, "--policy cannot be combined with --host yet");
            return BACKMUX_EXIT_USAGE;
        }
        char home_buf[BACKMUX_PATH_MAX] = "";
        const char *home = backmux_resolve_home(inv, home_buf, sizeof(home_buf)) == 0 ? home_buf : "";
        char err[256] = {0};
        if (bm_policy_load(home, opts->policy, &pol, err, sizeof(err)) != BM_OK) {
            pol_err(err_out, err_cap, "%s", err[0] ? err : "failed to load policy");
            return BACKMUX_EXIT_USAGE;
        }
        if (bm_policy_wants_local_sandbox(opts->host && opts->host[0] ? 1 : 0,
                                          merged.sandbox ? 1 : -1, pol)) {
            merged.sandbox = true;
        }
        if (!merged.sandbox_read_only && pol->read_only == 1) merged.sandbox_read_only = true;
        if ((!merged.sandbox_network || !merged.sandbox_network[0]) && pol->network && pol->network[0]) {
            merged.sandbox_network = pol->network;
        }
        if (allow_skip_perms_out && pol->skip_permissions == 0) *allow_skip_perms_out = false;

        if (pol->volume_count > 0) {
            m_mounts = merge_str_lists(pol->volumes, pol->volume_count,
                                       opts->sandbox_mounts, opts->sandbox_mountc, &n_mounts);
            if (!m_mounts) { rc = 1; goto out; }
            merged.sandbox_mounts = m_mounts;
            merged.sandbox_mountc = n_mounts;
        }
        if (pol->tmpfs_count > 0) {
            m_tmpfs = merge_str_lists(pol->tmpfs, pol->tmpfs_count,
                                      opts->sandbox_tmpfs, opts->sandbox_tmpfsc, &n_tmpfs);
            if (!m_tmpfs) { rc = 1; goto out; }
            merged.sandbox_tmpfs = m_tmpfs;
            merged.sandbox_tmpfsc = n_tmpfs;
        }
        if (pol->port_count > 0) {
            m_ports = merge_str_lists(pol->ports, pol->port_count,
                                      opts->sandbox_ports, opts->sandbox_portc, &n_ports);
            if (!m_ports) { rc = 1; goto out; }
            merged.sandbox_ports = m_ports;
            merged.sandbox_portc = n_ports;
        }
        if (pol->exclude_section_count > 0) {
            merged.sandbox_exclude_sections = pol->exclude_sections;
            merged.sandbox_exclude_count = (int)pol->exclude_section_count;
        }
    }

    if (!merged.sandbox) {
        rc = reject_sandbox_opts_without_sandbox(&merged, err_out, err_cap);
        goto out;
    }

    rc = backmux_sandbox_prepare(inv, store, &merged, cwd, sandbox_out, err_out, err_cap);

out:
    backmux_free_argv_alloc(m_mounts, n_mounts);
    backmux_free_argv_alloc(m_tmpfs, n_tmpfs);
    backmux_free_argv_alloc(m_ports, n_ports);
    bm_policy_free(pol);
    return rc;
}

int backmux_policy_apply(const struct backmux_invocation *inv,
                         const struct backmux_store *store,
                         const struct backmux_start_options *opts,
                         const char *cwd,
                         struct backmux_policy_plan *plan,
                         struct backmux_sandbox_cfg **sandbox_out) {
    memset(plan, 0, sizeof(*plan));
    *sandbox_out = NULL;
    if (!opts) return 0;

    bool allow_skip_perms = true;
    int rc = backmux_policy_prepare_sandbox(inv, store, opts, cwd, &allow_skip_perms, sandbox_out, NULL, 0);
    if (rc != 0 || !*sandbox_out) return rc;

    if (allow_skip_perms) {
        if (inject_harness_skip_flags(opts, plan) != 0) {
            fprintf(stderr, "backmux: error: out of memory preparing harness flags\n");
            free(*sandbox_out);
            *sandbox_out = NULL;
            return 1;
        }
    }
    return 0;
}

int backmux_policy_prepare_launch(const struct backmux_invocation *inv,
                                  const struct backmux_store *store,
                                  const struct backmux_start_options *opts,
                                  const char *cwd,
                                  int *argc_inout,
                                  char ***observed_out,
                                  char ***launch_out,
                                  struct backmux_sandbox_cfg **sandbox_out) {
    struct backmux_policy_plan pol = {0};
    int rc = backmux_policy_apply(inv, store, opts, cwd, &pol, sandbox_out);
    if (rc != 0) return rc;
    int eff_argc = pol.argv ? pol.argc : opts->argc;
    char **eff_argv = pol.argv ? pol.argv : opts->argv;
    *argc_inout = eff_argc;
    if (backmux_copy_argv(observed_out, eff_argc, eff_argv) != 0 ||
        backmux_copy_argv(launch_out, eff_argc, eff_argv) != 0) {
        backmux_policy_plan_free(&pol);
        backmux_free_argv_alloc(*observed_out, eff_argc);
        backmux_free_argv_alloc(*launch_out, eff_argc);
        *observed_out = *launch_out = NULL;
        free(*sandbox_out);
        *sandbox_out = NULL;
        fprintf(stderr, "backmux: failed to prepare argv\n");
        return 1;
    }
    backmux_policy_plan_free(&pol);
    return 0;
}
