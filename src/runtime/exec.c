#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/store.h"

static int show_reply(const char *token, unsigned char *reply, size_t len) {
    unsigned char *body = memchr(reply, '\n', len);
    if (body) *body++ = '\0';
    int status, end = 0;
    size_t out;
    if (!body || sscanf((const char *)reply, "ok status=%d stdout=%zu%n", &status, &out, &end) != 2 ||
        reply[end] || status < 0 || status > 255 || out > len - (size_t)(body - reply)) {
        const char *header = (const char *)reply;
        fprintf(stderr, "backmux exec: %s: %s\n", token,
                body && !strncmp(header, "error ", 6) ? header + 6 : "invalid reply from console broker");
        return 1;
    }
    if (getenv("BACKMUX_MCP_EXEC_RESULT") && backmux_write_all(STDOUT_FILENO, "exec", 5) != 0) return 1;
    if (backmux_write_all(STDOUT_FILENO, body, out) != 0 ||
        backmux_write_all(STDERR_FILENO, body + out, len - (size_t)(body - reply) - out) != 0)
        return 1;
    return status;
}

int backmux_cmd_exec_request(const struct backmux_invocation *inv, const struct backmux_store *user,
                          const struct backmux_store *system, const char *token, const char *body, size_t size) {
    if (size > BACKMUX_CONSOLE_MAX_REQUEST) {
        fprintf(stderr, "backmux exec: command exceeds the request size limit\n");
        return 1;
    }
    struct backmux_resolved_target target;
    bool found = false, loaded = false;
    int rc = backmux_resolve_single(inv, user, system, "inspect", "execute", token, &target, &found);
    if (!found) return rc ? rc : 1;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], boot[128];
    rc = backmux_load_target_record(&target, false, &r, path, sizeof(path), &loaded);
    if (!loaded) return rc;
    if (!r.recipe.mode_tty || !r.has_console || backmux_eval_state(&r, backmux_boot_id_or_null(boot)) != STATE_RUNNING) {
        fprintf(stderr, "backmux exec: %s: requires a running managed shell\n", token);
        rc = 1;
    } else {
        unsigned char *reply = NULL;
        size_t len = 0;
        if (backmux_console_request(r.console_sock, body, size, &reply, &len) != 0) {
            fprintf(stderr, "backmux exec: %s: console request failed: %s\n", token, strerror(errno));
            rc = 1;
        } else {
            rc = show_reply(token, reply, len);
        }
        free(reply);
    }
    backmux_free_run_record(&r);
    return rc;
}
