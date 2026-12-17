#include "backmux/config.h"
#include "backmux/link.h"
#include "backmux/platform.h"
#include "shim_relay.h"
#include "backmux_ffi.h"
#include <pthread.h>

/* runtime/shim_oauth.c - scans remote terminal output (SHIM_REC_OUTPUT) for
 * valid https:// OAuth loopback URLs and bridges SHIM_TCP_* frames to
 * crate `backmux`'s local OAuth loopback relay (bm_oauth_relay_*).
 *
 * Background threads in crate `backmux` invoke on_open/on_data/on_close; this
 * module marshals those events through a bounded mutex-protected queue and
 * non-blocking pipe wakeup back onto shim_relay.c's single-threaded poll() loop. */

#define OAUTH_TCP_CHUNK 65536u
#define OAUTH_SCAN_CAP 4096u

enum oauth_esc_state {
    OAUTH_ESC_NONE = 0,
    OAUTH_ESC_START,
    OAUTH_ESC_CSI,
    OAUTH_ESC_OSC,
    OAUTH_ESC_OSC_ESC,
};

struct oauth_frame_node {
    struct oauth_frame_node *next;
    unsigned char type;
    uint32_t channel;
    size_t len;
    unsigned char data[];
};

struct shim_oauth_state {
    bm_oauth_relay_t *relay;
    int wake[2];
    pthread_mutex_t mu;
    struct oauth_frame_node *head;
    struct oauth_frame_node *tail;
    size_t queued_bytes;
    char scan[OAUTH_SCAN_CAP];
    size_t scan_len;
    enum oauth_esc_state scan_esc;
    char active_url[OAUTH_SCAN_CAP];
    bool opened_once;
    bool pending_approval;
    char pending_url[OAUTH_SCAN_CAP];
    shim_oauth_approve_fn approve_fn;
    void *approve_ctx;
    bool failed;
    char fail_msg[256];
};

static void drain_wake(struct shim_oauth_state *st) {
    unsigned char drain_buf[64];
    while (read(st->wake[0], drain_buf, sizeof(drain_buf)) > 0) continue;
}

static void clear_queue(struct shim_oauth_state *st, struct remote_link *flush_closes) {
    drain_wake(st);
    pthread_mutex_lock(&st->mu);
    struct oauth_frame_node *cur = st->head;
    st->head = st->tail = NULL;
    st->queued_bytes = 0;
    pthread_mutex_unlock(&st->mu);
    while (cur) {
        struct oauth_frame_node *next = cur->next;
        if (flush_closes && cur->type == SHIM_TCP_CLOSE)
            (void)remote_link_send(flush_closes, SHIM_TCP_CLOSE, cur->channel, NULL, 0, NULL, 0);
        free(cur);
        cur = next;
    }
}

static bool enqueue_frame(struct shim_oauth_state *st, unsigned char type, uint32_t channel, const void *data,
                          size_t len) {
    struct oauth_frame_node *node = malloc(sizeof(*node) + len);
    if (!node) return false;
    node->next = NULL;
    node->type = type;
    node->channel = channel;
    node->len = len;
    if (len && data) memcpy(node->data, data, len);

    pthread_mutex_lock(&st->mu);
    if (type != SHIM_TCP_CLOSE && st->queued_bytes + len > SHIM_OAUTH_QUEUE_MAX) {
        pthread_mutex_unlock(&st->mu);
        free(node);
        return false;
    }
    if (st->tail) st->tail->next = node;
    else st->head = node;
    st->tail = node;
    st->queued_bytes += len;
    pthread_mutex_unlock(&st->mu);

    unsigned char b = 1;
    (void)!write(st->wake[1], &b, 1);
    return true;
}

static void abort_channel(struct shim_oauth_state *st, uint32_t conn_id) {
    if (st->relay) bm_oauth_relay_close_conn(st->relay, conn_id);
    (void)enqueue_frame(st, SHIM_TCP_CLOSE, conn_id, NULL, 0);
}

static void cb_on_open(void *ctx, uint32_t conn_id, uint16_t port) {
    struct shim_oauth_state *st = ctx;
    unsigned char p[2];
    remote_put_u16(p, port);
    if (!enqueue_frame(st, SHIM_TCP_OPEN, conn_id, p, sizeof(p))) abort_channel(st, conn_id);
}

static void cb_on_data(void *ctx, uint32_t conn_id, const uint8_t *data, size_t len) {
    struct shim_oauth_state *st = ctx;
    size_t off = 0;
    while (off < len) {
        size_t piece = len - off > OAUTH_TCP_CHUNK ? OAUTH_TCP_CHUNK : len - off;
        if (!enqueue_frame(st, SHIM_TCP_DATA, conn_id, data + off, piece)) {
            abort_channel(st, conn_id);
            return;
        }
        off += piece;
    }
}

static void cb_on_close(void *ctx, uint32_t conn_id) {
    struct shim_oauth_state *st = ctx;
    (void)enqueue_frame(st, SHIM_TCP_CLOSE, conn_id, NULL, 0);
}

/* Only fixed event names may enter the MCP response. */
static void login_event(const char *event) {
    if (getenv("BACKMUX_MCP_AUTH")) (void)!write(STDOUT_FILENO, event, strlen(event));
}

static void cb_on_complete(void *ctx) {
    login_event("relay_completed\n");
    struct shim_oauth_state *st = ctx;
    unsigned char b = 2;
    (void)!write(st->wake[1], &b, 1);
}

void shim_oauth_init(struct shim_oauth *o) {
    memset(o, 0, sizeof(*o));
    struct shim_oauth_state *st = calloc(1, sizeof(*st));
    if (!st) return;
    st->wake[0] = st->wake[1] = -1;
    if (pipe(st->wake) != 0) {
        free(st);
        return;
    }
    for (int i = 0; i < 2; i++) {
        (void)fcntl(st->wake[i], F_SETFD, FD_CLOEXEC);
        (void)fcntl(st->wake[i], F_SETFL, fcntl(st->wake[i], F_GETFL) | O_NONBLOCK);
    }
    pthread_mutex_init(&st->mu, NULL);
    o->st = st;
}

void shim_oauth_set_approval(struct shim_oauth *o, shim_oauth_approve_fn fn, void *ctx) {
    if (!o || !o->st) return;
    o->st->approve_fn = fn;
    o->st->approve_ctx = ctx;
}

bool shim_oauth_failed(const struct shim_oauth *o, char *err, size_t err_n) {
    if (!o || !o->st || !o->st->failed) return false;
    if (err && err_n) snprintf(err, err_n, "%s", o->st->fail_msg);
    return true;
}

int shim_oauth_wake_fd(const struct shim_oauth *o) {
    return (o && o->st) ? o->st->wake[0] : -1;
}

uint16_t shim_oauth_active_port(const struct shim_oauth *o) {
    return (o && o->st && o->st->relay) ? bm_oauth_relay_port(o->st->relay) : 0;
}

void shim_oauth_on_disconnect(struct shim_oauth *o) {
    if (!o || !o->st) return;
    /* Keep st->relay listening across transient SSH blips; only drop queued
     * frames from the lost connection. */
    clear_queue(o->st, NULL);
}

void shim_oauth_stop(struct shim_oauth *o, struct remote_link *flush_closes) {
    if (!o || !o->st) return;
    struct shim_oauth_state *st = o->st;
    if (st->relay) {
        bm_oauth_relay_stop(st->relay);
        st->relay = NULL;
    }
    st->active_url[0] = '\0';
    st->scan_len = 0;
    st->scan_esc = OAUTH_ESC_NONE;
    clear_queue(st, flush_closes);
}

void shim_oauth_destroy(struct shim_oauth *o) {
    if (!o || !o->st) return;
    shim_oauth_stop(o, NULL);
    struct shim_oauth_state *st = o->st;
    if (st->wake[0] >= 0) close(st->wake[0]);
    if (st->wake[1] >= 0) close(st->wake[1]);
    pthread_mutex_destroy(&st->mu);
    free(st);
    o->st = NULL;
}

static void start_relay_and_open(struct shim_oauth *o, struct remote_link *link, const char *url) {
    struct shim_oauth_state *st = o->st;
    char err[256] = {0};
    const char *no_browser = getenv("BACKMUX_OAUTH_NO_BROWSER");
    bool launch = !(no_browser && *no_browser && strcmp(no_browser, "0") != 0);
    shim_oauth_stop(o, link);
    bm_oauth_callbacks_t cbs = {
        .ctx = st,
        .on_open = cb_on_open,
        .on_data = cb_on_data,
        .on_close = cb_on_close,
        .on_complete = cb_on_complete,
    };
    st->relay = bm_oauth_relay_start(url, &cbs, 0, err, sizeof(err));
    if (st->relay) {
        st->opened_once = true;
        snprintf(st->active_url, sizeof(st->active_url), "%s", url);
        if (!launch) login_event("browser_suppressed\n");
        else if (backmux_open_url(url) != 0) login_event("opener_failed\n");
        else login_event("opener_started\n");
    }
}

void shim_oauth_approve_pending(struct shim_oauth *o, struct remote_link *link) {
    if (!o || !o->st || !o->st->pending_approval) return;
    struct shim_oauth_state *st = o->st;
    char url[OAUTH_SCAN_CAP];
    snprintf(url, sizeof(url), "%s", st->pending_url);
    st->pending_approval = false;
    st->pending_url[0] = '\0';
    start_relay_and_open(o, link, url);
}

static void maybe_start_url(struct shim_oauth *o, struct remote_link *link, const char *url, size_t len) {
    struct shim_oauth_state *st = o->st;
    if (len < 16 || len >= OAUTH_SCAN_CAP) return;
    char cand[OAUTH_SCAN_CAP];
    memcpy(cand, url, len);
    cand[len] = '\0';

    /* Strip trailing sentence punctuation only if the untrimmed URL fails. */
    while (len > 8 && (cand[len - 1] == '.' || cand[len - 1] == ',' || cand[len - 1] == ';')) {
        uint16_t port = 0;
        if (bm_oauth_validate_url(cand, &port, NULL, 0) == BM_OK) break;
        cand[--len] = '\0';
    }

    /* Validate candidate BEFORE touching any active relay. */
    uint16_t port = 0;
    char err[256] = {0};
    if (bm_oauth_validate_url(cand, &port, err, sizeof(err)) != BM_OK) return;
    /* Open at most one browser/relay URL per login run. */
    if (st->opened_once || st->pending_approval || st->failed) return;

    if (st->approve_fn) {
        st->fail_msg[0] = '\0';
        enum shim_oauth_decision dec = st->approve_fn(st->approve_ctx, cand, st->fail_msg, sizeof(st->fail_msg));
        if (dec == SHIM_OAUTH_DENY) {
            st->failed = true;
            shim_oauth_stop(o, link);
            return;
        }
        if (dec == SHIM_OAUTH_PENDING) {
            login_event("waiting_user\n");
            st->pending_approval = true;
            memcpy(st->pending_url, cand, len + 1);
            return;
        }
    }

    start_relay_and_open(o, link, cand);
}

void shim_oauth_on_port(struct shim_oauth *o, struct remote_link *link, uint16_t port) {
    if (!o || !o->st || port < 1024) return;
    struct shim_oauth_state *st = o->st;
    /* Never open a loopback tunnel if approval is required and not yet granted, or after denial. */
    if (st->failed || st->pending_approval || (st->approve_fn && !st->opened_once)) return;
    if (st->relay && bm_oauth_relay_port(st->relay) == port) return;
    if (st->relay) {
        bm_oauth_relay_stop(st->relay);
        st->relay = NULL;
        clear_queue(st, link);
    }
    char err[256] = {0};
    bm_oauth_callbacks_t cbs = {
        .ctx = st,
        .on_open = cb_on_open,
        .on_data = cb_on_data,
        .on_close = cb_on_close,
        .on_complete = cb_on_complete,
    };
    st->relay = bm_oauth_relay_start_port(port, &cbs, 0, err, sizeof(err));
}

static void scan_check_token(struct shim_oauth *o, struct remote_link *link) {
    struct shim_oauth_state *st = o->st;
    if (!st || st->scan_len < 8) return;
    st->scan[st->scan_len] = '\0';
    char *start = strstr(st->scan, "https://");
    if (!start) return;
    maybe_start_url(o, link, start, strlen(start));
}

void shim_oauth_scan_output(struct shim_oauth *o, struct remote_link *link, const unsigned char *data, size_t len) {
    if (!o || !o->st || !data || len == 0) return;
    struct shim_oauth_state *st = o->st;
    for (size_t i = 0; i < len; i++) {
        unsigned char c = data[i];
        if (st->scan_esc == OAUTH_ESC_START) {
            if (c == '[') st->scan_esc = OAUTH_ESC_CSI;
            else if (c == ']') st->scan_esc = OAUTH_ESC_OSC;
            else st->scan_esc = OAUTH_ESC_NONE;
            continue;
        }
        if (st->scan_esc == OAUTH_ESC_CSI) {
            if (c >= 0x40 && c <= 0x7e) st->scan_esc = OAUTH_ESC_NONE;
            continue;
        }
        if (st->scan_esc == OAUTH_ESC_OSC) {
            if (c == 0x07) st->scan_esc = OAUTH_ESC_NONE;
            else if (c == 0x1b) st->scan_esc = OAUTH_ESC_OSC_ESC;
            continue;
        }
        if (st->scan_esc == OAUTH_ESC_OSC_ESC) {
            st->scan_esc = (c == '\\') ? OAUTH_ESC_NONE : OAUTH_ESC_OSC;
            continue;
        }
        /* Skip ANSI escape sequences without resetting the accumulated URL so
         * colored or underlined URLs remain intact. */
        if (c == 0x1b) {
            st->scan_esc = OAUTH_ESC_START;
            continue;
        }
        if (c <= 0x20 || c == 0x7f || c == '"' || c == '\'' || c == '<' || c == '>' || c == '(' || c == ')' ||
            c == ']') {
            scan_check_token(o, link);
            st->scan_len = 0;
            continue;
        }
        if (st->scan_len + 1 < OAUTH_SCAN_CAP) {
            st->scan[st->scan_len++] = (char)c;
        } else {
            st->scan_len = 0;
        }
    }
}

void shim_oauth_scan_flush(struct shim_oauth *o, struct remote_link *link) {
    if (!o || !o->st) return;
    scan_check_token(o, link);
    o->st->scan_len = 0;
    o->st->scan_esc = OAUTH_ESC_NONE;
}

void shim_oauth_on_tcp(struct shim_oauth *o, struct remote_link *link, const struct remote_frame *f) {
    if (!o || !o->st || !o->st->relay || f->channel == 0) return;
    char err[256] = {0};
    if (f->type == SHIM_TCP_DATA) {
        if (bm_oauth_relay_send(o->st->relay, f->channel, f->payload, f->len, err, sizeof(err)) != BM_OK) {
            bm_oauth_relay_close_conn(o->st->relay, f->channel);
            if (link) (void)remote_link_send(link, SHIM_TCP_CLOSE, f->channel, NULL, 0, NULL, 0);
        }
    } else if (f->type == SHIM_TCP_CLOSE) {
        bm_oauth_relay_close_conn(o->st->relay, f->channel);
    }
}

void shim_oauth_drain(struct shim_oauth *o, struct remote_link *link) {
    if (!o || !o->st) return;
    struct shim_oauth_state *st = o->st;
    drain_wake(st);

    for (;;) {
        if (link && remote_link_queued(link) >= SHIM_OAUTH_QUEUE_MAX) return;
        pthread_mutex_lock(&st->mu);
        struct oauth_frame_node *cur = st->head;
        if (cur) {
            st->head = cur->next;
            if (!st->head) st->tail = NULL;
            st->queued_bytes = st->queued_bytes >= cur->len ? st->queued_bytes - cur->len : 0;
        }
        pthread_mutex_unlock(&st->mu);
        if (!cur) break;
        if (link) (void)remote_link_send(link, cur->type, cur->channel, cur->data, cur->len, NULL, 0);
        free(cur);
    }
}

int64_t shim_oauth_next_ms(const struct shim_oauth *o) {
    if (!o || !o->st || !o->st->relay) return -1;
    return bm_oauth_relay_remaining_ms(o->st->relay);
}

void shim_oauth_tick(struct shim_oauth *o, struct remote_link *link) {
    if (!o || !o->st || !o->st->relay) return;
    if (bm_oauth_relay_is_expired(o->st->relay)) shim_oauth_stop(o, link);
}
