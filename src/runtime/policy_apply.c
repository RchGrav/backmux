/* runtime/policy_apply.c - load a named launch policy and inject built-in
 * harness skip-permission CLI flags when skip_permissions is enabled. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux_core.h"

#include <errno.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void pol_err(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    fputs("backmux: error: ", stderr);
    (void)vfprintf(stderr, fmt, ap);
    fputc('\n', stderr);
    va_end(ap);
}

void backmux_policy_plan_free(struct backmux_policy_plan *plan) {
    if (!plan) return;
    backmux_free_argv_alloc(plan->argv, plan->argc);
    plan->argv = NULL;
    plan->argc = 0;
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

int backmux_policy_apply(const struct backmux_invocation *inv,
                         const struct backmux_start_options *opts,
                         struct backmux_policy_plan *plan) {
    memset(plan, 0, sizeof(*plan));
    if (!opts || !opts->policy) return 0;

    if (!opts->policy[0]) {
        pol_err("--policy requires a non-empty policy name");
        return BACKMUX_EXIT_USAGE;
    }
    if (opts->host && opts->host[0]) {
        pol_err("--policy cannot be combined with --host yet");
        return BACKMUX_EXIT_USAGE;
    }

    char home_buf[BACKMUX_PATH_MAX] = "";
    const char *home = backmux_resolve_home(inv, home_buf, sizeof(home_buf)) == 0 ? home_buf : "";
    bm_policy_t *pol = NULL;
    char err[256] = {0};
    if (bm_policy_load(home, opts->policy, &pol, err, sizeof(err)) != BM_OK) {
        pol_err("%s", err[0] ? err : "failed to load policy");
        return BACKMUX_EXIT_USAGE;
    }

    bool allow_skip = pol->skip_permissions == 1;
    bm_policy_free(pol);

    if (allow_skip && inject_harness_skip_flags(opts, plan) != 0) {
        fprintf(stderr, "backmux: error: out of memory preparing harness flags\n");
        return 1;
    }
    return 0;
}

int backmux_policy_prepare_launch(const struct backmux_invocation *inv,
                                  const struct backmux_start_options *opts,
                                  int *argc_inout,
                                  char ***observed_out,
                                  char ***launch_out) {
    struct backmux_policy_plan pol = {0};
    int rc = backmux_policy_apply(inv, opts, &pol);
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
        fprintf(stderr, "backmux: failed to prepare argv\n");
        return 1;
    }
    backmux_policy_plan_free(&pol);
    return 0;
}

void backmux_recipe_free_launch_lists(struct backmux_recipe *r) {
    if (!r) return;
    backmux_free_argv_alloc(r->env, r->envc);
    backmux_free_argv_alloc(r->secrets, r->secretc);
    r->env = r->secrets = NULL;
    r->envc = r->secretc = 0;
}

int backmux_report_start_failure(const char *name, int err_no, const char *detail) {
    if (detail && detail[0]) {
        fprintf(stderr, "backmux: error: %s\n", detail);
        return (err_no == EACCES || err_no == ENOEXEC || err_no == EISDIR || err_no == EPERM) ? 126 : 1;
    }
    if (err_no == ENOENT) {
        fprintf(stderr, "backmux: cannot start '%s': command not found\n", name);
        return 127;
    }
    fprintf(stderr, "backmux: cannot start '%s': %s\n", name, strerror(err_no));
    return (err_no == EACCES || err_no == ENOEXEC || err_no == EISDIR || err_no == EPERM) ? 126 : 1;
}
