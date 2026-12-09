#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/approvals.h"
#include "backmux/console.h"
#include "backmux/runtime.h"
#include "shim_relay.h"
#include "remote_internal.h"

/* runtime/remote_auth_approval.c - non-blocking approval state machine for
 * `backmux remote agent-auth`. Writes <store>/approvals/<req_id>.json, notifies
 * open terminals over the bus, and polls for <req_id>.decision from
 * remote_agent.c's main poll() loop so the remote link stays serviced live. */

static int64_t wall_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static int64_t approval_timeout_ms(void) {
#ifdef BACKMUX_TESTING
    const char *env = getenv("BACKMUX_TEST_APPROVAL_TIMEOUT_MS");
    if (env && *env) {
        char *end = NULL;
        long long v = strtoll(env, &end, 10);
        if (end && *end == '\0' && v > 0) return (int64_t)v;
    }
#endif
    return BACKMUX_APPROVAL_TTL_MS;
}

enum shim_oauth_decision remote_auth_approve_start(void *vctx, const char *url, char *err, size_t err_n) {
    struct remote_auth_approval *ctx = vctx;
    if (!ctx || !ctx->store || !url || !url[0]) return SHIM_OAUTH_ALLOW;

    char url_host[BACKMUX_APPROVAL_HOST_MAX];
    if (backmux_approval_url_host(url, url_host, sizeof(url_host)) != 0) {
        if (err && err_n) snprintf(err, err_n, "unsafe sign-in URL");
        return SHIM_OAUTH_DENY;
    }

    char bus_sock[BACKMUX_PATH_MAX];
    bool bus_present = !backmux_console_fallback_selected() &&
                       backmux_checked_snprintf(bus_sock, sizeof(bus_sock), "%s/bus/sock", ctx->store->base) == 0 &&
                       backmux_path_exists(bus_sock);

    char req_id[BACKMUX_APPROVAL_ID_MAX] = "";
    int send_rc = 0;
    char bus_err[160] = "";
    if (bus_present && linked_random_hex(req_id, 16) == 0) {
        char own[ALIAS_MAX_LEN + 1] = "", to[ALIAS_MAX_LEN + 1] = "";
        if (ctx->home && backmux_settings_get(ctx->home, "chat-name", own, sizeof(own)) != 0) own[0] = '\0';
        if (backmux_person_chat_name(ctx->store, own, to, sizeof(to)) != 0) to[0] = '\0';

        struct backmux_approval_req req;
        memset(&req, 0, sizeof(req));
        snprintf(req.id, sizeof(req.id), "%s", req_id);
        snprintf(req.kind, sizeof(req.kind), "signin");
        snprintf(req.to, sizeof(req.to), "%s", to);
        snprintf(req.agent, sizeof(req.agent), "%s", ctx->harness ? ctx->harness : "");
        snprintf(req.machine, sizeof(req.machine), "%s", ctx->host ? ctx->host : "");
        snprintf(req.host, sizeof(req.host), "%s", url_host);
        snprintf(req.url, sizeof(req.url), "%s", url);
        req.created_ms = wall_ms();

        if (backmux_approval_write_req(ctx->store, &req) == 0) {
            char line[128];
            snprintf(line, sizeof(line), "approval_open %s", req_id);
            send_rc = backmux_bus_tool_send_ex(ctx->store, line, bus_err, sizeof(bus_err));
            if (send_rc != 1) backmux_approval_cleanup(ctx->store, req_id);
        }
    }

    if (send_rc == -1) {
        if (err && err_n) snprintf(err, err_n, "%s", bus_err[0] ? bus_err : "too many pending sign-in requests");
        return SHIM_OAUTH_DENY;
    }
    if (send_rc == 0) {
        if (isatty(STDIN_FILENO)) return SHIM_OAUTH_ALLOW;
        if (err && err_n)
            snprintf(err, err_n, "backmux: error: no Backmux terminal is open to approve this sign-in");
        return SHIM_OAUTH_DENY;
    }

    ctx->pending = true;
    snprintf(ctx->req_id, sizeof(ctx->req_id), "%s", req_id);
    ctx->deadline_ms = mono_ms() + approval_timeout_ms();
    return SHIM_OAUTH_PENDING;
}

enum shim_oauth_decision remote_auth_approve_poll(struct remote_auth_approval *ctx, char *err, size_t err_n) {
    if (!ctx || !ctx->pending) return SHIM_OAUTH_ALLOW;
    struct backmux_approval_decision dec;
    if (backmux_approval_read_decision(ctx->store, ctx->req_id, &dec) == 0) {
        backmux_approval_cleanup(ctx->store, ctx->req_id);
        ctx->pending = false;
        if (!strcmp(dec.decision, "allow")) return SHIM_OAUTH_ALLOW;
        if (err && err_n) {
            if (dec.by[0]) snprintf(err, err_n, "sign-in denied by %s", dec.by);
            else snprintf(err, err_n, "sign-in denied");
        }
        return SHIM_OAUTH_DENY;
    }
    if (mono_ms() >= ctx->deadline_ms) {
        char done_line[128];
        snprintf(done_line, sizeof(done_line), "approval_done %s deny timeout", ctx->req_id);
        backmux_approval_cleanup(ctx->store, ctx->req_id);
        ctx->pending = false;
        (void)backmux_bus_tool_send(ctx->store, done_line);
        if (err && err_n) snprintf(err, err_n, "sign-in approval timed out");
        return SHIM_OAUTH_DENY;
    }
    return SHIM_OAUTH_PENDING;
}

void remote_auth_approve_cancel(struct remote_auth_approval *ctx) {
    if (!ctx || !ctx->pending) return;
    char done_line[128];
    snprintf(done_line, sizeof(done_line), "approval_done %s deny canceled", ctx->req_id);
    backmux_approval_cleanup(ctx->store, ctx->req_id);
    ctx->pending = false;
    (void)backmux_bus_tool_send(ctx->store, done_line);
}
