#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/approvals.h"
#include "backmux/console.h"
#include "backmux/runtime.h"
#include "remote_internal.h"

/* runtime/remote_auth_approval.c - route `backmux remote agent-auth` OAuth
 * URLs to open Backmux terminal(s) via <store>/approvals/ and the bus. */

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

bool remote_auth_approve_url(void *vctx, const char *url, char *err, size_t err_n) {
    const struct remote_auth_approval *ctx = vctx;
    if (!ctx || !ctx->store || !url || !url[0]) return true;

    char bus_sock[BACKMUX_PATH_MAX];
    bool bus_present = !backmux_console_fallback_selected() &&
                       backmux_checked_snprintf(bus_sock, sizeof(bus_sock), "%s/bus/sock", ctx->store->base) == 0 &&
                       backmux_path_exists(bus_sock);

    char req_id[BACKMUX_APPROVAL_ID_MAX] = "";
    bool notified = false;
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
        if (backmux_approval_url_host(url, req.host, sizeof(req.host)) != 0)
            snprintf(req.host, sizeof(req.host), "unknown");
        snprintf(req.url, sizeof(req.url), "%s", url);
        req.created_ms = wall_ms();

        if (backmux_approval_write_req(ctx->store, &req) == 0) {
            char line[128];
            snprintf(line, sizeof(line), "approval_open %s", req_id);
            if (backmux_bus_tool_send(ctx->store, line)) {
                notified = true;
            } else {
                backmux_approval_cleanup(ctx->store, req_id);
            }
        }
    }

    if (!notified) {
        if (isatty(STDIN_FILENO)) return true;
        if (err && err_n)
            snprintf(err, err_n, "backmux: error: no Backmux terminal is open to approve this sign-in");
        return false;
    }

    int64_t deadline = mono_ms() + approval_timeout_ms();
    for (;;) {
        struct backmux_approval_decision dec;
        if (backmux_approval_read_decision(ctx->store, req_id, &dec) == 0) {
            backmux_approval_cleanup(ctx->store, req_id);
            if (!strcmp(dec.decision, "allow")) return true;
            if (err && err_n) {
                if (dec.by[0]) snprintf(err, err_n, "sign-in denied by %s", dec.by);
                else snprintf(err, err_n, "sign-in denied");
            }
            return false;
        }
        int64_t now = mono_ms();
        if (now >= deadline) {
            backmux_approval_cleanup(ctx->store, req_id);
            char done_line[128];
            snprintf(done_line, sizeof(done_line), "approval_done %s deny timeout", req_id);
            (void)backmux_bus_tool_send(ctx->store, done_line);
            if (err && err_n) snprintf(err, err_n, "sign-in approval timed out");
            return false;
        }
        int wait_ms = (deadline - now) < 50 ? (int)(deadline - now) : 50;
        if (ctx->sig_fd >= 0) {
            struct pollfd p = {.fd = ctx->sig_fd, .events = POLLIN};
            if (poll(&p, 1, wait_ms) > 0 && (p.revents & POLLIN)) {
                unsigned char sigs[16];
                ssize_t sn = read(ctx->sig_fd, sigs, sizeof(sigs));
                for (ssize_t i = 0; i < sn; i++) {
                    if (sigs[i] == SIGINT || sigs[i] == SIGTERM) {
                        backmux_approval_cleanup(ctx->store, req_id);
                        char done_line[128];
                        snprintf(done_line, sizeof(done_line), "approval_done %s deny canceled", req_id);
                        (void)backmux_bus_tool_send(ctx->store, done_line);
                        if (err && err_n) snprintf(err, err_n, "sign-in interrupted");
                        return false;
                    }
                }
            }
        } else {
            (void)poll(NULL, 0, wait_ms);
        }
    }
}
