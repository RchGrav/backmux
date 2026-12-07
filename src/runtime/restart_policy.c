#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime_internal.h"

/* runtime/restart_policy.c - what a --restart policy (no, always,
 * unless-stopped, on-failure[:N]) decides after the program exits. */

bool backmux_restart_policy_enabled(const char *policy) {
    return policy && *policy && strcmp(policy, "no") != 0;
}

bool backmux_restart_status_failed(int status) {
    if (WIFEXITED(status)) return WEXITSTATUS(status) != 0;
    return WIFSIGNALED(status);
}

bool backmux_restart_should_run_again(const char *policy, int status, int failures) {
    if (!policy || !*policy || strcmp(policy, "no") == 0) return false;
    if (strcmp(policy, "always") == 0 || strcmp(policy, "unless-stopped") == 0) return true;
    if (!strncmp(policy, "on-failure", 10) && (policy[10] == '\0' || policy[10] == ':')) {
        if (!backmux_restart_status_failed(status)) return false;
        if (policy[10] == ':' && policy[11]) {
            /* on-failure:N caps retries; an unparsable N means no cap. */
            char *end = NULL;
            long max_retries = strtol(policy + 11, &end, 10);
            if (end && !*end && max_retries >= 0 && max_retries <= INT_MAX && failures > max_retries) return false;
        }
        return true;
    }
    return false;
}
