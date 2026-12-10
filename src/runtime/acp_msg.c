/* runtime/acp_msg.c - `backmux msg` delivery and `--received` queue listing
 * for durable ACP broker records (`backmux acp --serve`). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux_core.h"

/* Resolves the sender's current display label for an ACP broker message. */
static void resolve_sender_label(const struct backmux_store *user_store,
                                 const char *self_id,
                                 const char *self_name,
                                 const char *opname,
                                 bool linked,
                                 char *out,
                                 size_t out_cap,
                                 bool *out_operator,
                                 bool *out_reply) {
    out[0] = '\0';
    *out_operator = false;
    *out_reply = true;
    if (linked && self_name && *self_name) {
        snprintf(out, out_cap, "%s", self_name);
        *out_operator = true;
        return;
    }
    if (self_id && *self_id) {
        if (user_store && backmux_valid_id(self_id)) {
            struct backmux_run_record me;
            char mp[BACKMUX_PATH_MAX];
            if (backmux_load_record_by_id(user_store->record_dir, self_id, &me, mp, sizeof(mp)) == 0) {
                char display[ID_DISPLAY_HEX_LEN + 1];
                snprintf(out, out_cap, "%s",
                         me.has_name && me.name[0] ? me.name : backmux_run_id_display(me.id, display));
                backmux_free_run_record(&me);
                return;
            }
        }
        snprintf(out, out_cap, "%s", self_name && *self_name ? self_name : self_id);
        return;
    }
    if (self_name && *self_name) {
        snprintf(out, out_cap, "%s", self_name);
        return;
    }
    if (opname && *opname) {
        snprintf(out, out_cap, "%s", opname);
        *out_operator = true;
        return;
    }
    *out_operator = true;
    *out_reply = false;
}

int backmux_acp_msg_deliver(const struct backmux_store *target_store,
                            const struct backmux_store *user_store,
                            const char *target_id,
                            const char *target_label,
                            bool submit,
                            bool linked,
                            const char *self_id,
                            const char *self_name,
                            const char *opname,
                            const char *text,
                            size_t text_len) {
    if (!submit) {
        fprintf(stderr, "backmux: error: --no-enter is not supported for ACP broker %s\n", target_label);
        return BACKMUX_EXIT_USAGE;
    }
    char from_label[BACKMUX_AT_MACHINE_MAX] = "";
    bool is_operator = false, want_reply = true;
    resolve_sender_label(user_store, self_id, self_name, opname, linked, from_label, sizeof(from_label),
                         &is_operator, &want_reply);

    bm_acp_msg_req_t req = {
        .store_dir = target_store->base,
        .id = target_id,
        .text = text,
        .text_len = text_len,
        .from = from_label[0] ? from_label : NULL,
        .from_id = (self_id && *self_id) ? self_id : NULL,
        .is_operator = is_operator ? 1 : 0,
        .want_reply = want_reply ? 1 : 0,
        .payload_json = NULL,
    };
    bm_acp_msg_res_t res;
    memset(&res, 0, sizeof(res));
    char err[256] = {0};
    int rc = bm_acp_msg_send(&req, &res, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s: %s\n", target_label, err[0] ? err : "failed to deliver message");
        return 1;
    }
    if (res.status == BM_ACP_MSG_QUEUE_FULL) {
        fprintf(stderr, "backmux: %s: %s\n", target_label, err[0] ? err : "message queue full (64 messages)");
        return 1;
    }
    if (res.id[0]) {
        printf("%s\n", res.id);
        fflush(stdout);
    }
    if (res.status == BM_ACP_MSG_QUEUED) {
        if (res.reason[0]) {
            fprintf(stderr, "backmux: queued for %s (position %u; %s)\n",
                    target_label, res.position, res.reason);
        } else {
            fprintf(stderr, "backmux: queued for %s (position %u)\n", target_label, res.position);
        }
    } else if (res.status == BM_ACP_MSG_QUEUED_DOWN) {
        fprintf(stderr, "backmux: queued for %s (position %u; %s's broker is not running)\n",
                target_label, res.position, target_label);
    } else if (res.status == BM_ACP_MSG_QUEUED_TIMEOUT) {
        fprintf(stderr, "backmux: %s's broker did not answer within 10 s; the message is queued (position %u)\n",
                target_label, res.position);
    }
    return 0;
}

struct queued_print_ctx {
    const char *want;
    struct backmux_secret_masker *masker;
    bool *found;
};

static void print_queued_entry(void *vctx,
                               const char *id,
                               int64_t ts_secs,
                               const char *from,
                               const char *status,
                               const char *error_msg,
                               const char *text,
                               size_t text_len) {
    struct queued_print_ctx *c = vctx;
    if (c->want && strcmp(id, c->want) != 0) return;
    uint8_t *masked = NULL;
    size_t masked_len = 0;
    const char *disp = text;
    size_t disp_len = text_len;
    if (backmux_secret_mask_buf(c->masker, text, text_len, &masked, &masked_len) > 0 && masked) {
        disp = (const char *)masked;
        disp_len = masked_len;
    }
    time_t tt = (time_t)ts_secs;
    struct tm tmv;
    char at[32] = "?";
    if (localtime_r(&tt, &tmv)) strftime(at, sizeof(at), "%Y-%m-%d %H:%M:%S", &tmv);
    const char *who = (from && *from) ? from : "-";
    const char *st = (status && *status) ? status : "queued";
    if (c->want) {
        printf("id:   %s\nfrom: %s\nat:   %s\n",
               id, (from && *from) ? from : "(sender not recorded)", at);
        if (error_msg && *error_msg) printf("status: %s (%s)\n\n", st, error_msg);
        else printf("status: %s\n\n", st);
        if (disp_len > 0) (void)fwrite(disp, 1, disp_len, stdout);
        putchar('\n');
    } else {
        char preview[64];
        size_t n = disp_len < 60 ? disp_len : 60;
        for (size_t i = 0; i < n; i++) {
            char ch = disp[i];
            preview[i] = (ch == '\n' || ch == '\r' || ch == '\t' || ch == '\0') ? ' ' : ch;
        }
        preview[n] = '\0';
        if (error_msg && *error_msg) {
            printf("%s  %s  %-20s [%s: %s] %s%s\n", id, at, who, st, error_msg, preview, disp_len > 60 ? "..." : "");
        } else {
            printf("%s  %s  %-20s [%s] %s%s\n", id, at, who, st, preview, disp_len > 60 ? "..." : "");
        }
    }
    if (masked) bm_bytes_free(masked, masked_len);
    *c->found = true;
}

int backmux_acp_msg_show_queued(const struct backmux_store *target_store,
                                const struct backmux_store *user_store,
                                const struct backmux_run_record *r,
                                const char *target_label,
                                const char *want,
                                bool *found) {
    bool mask_err = false;
    struct backmux_secret_masker *masker = backmux_secret_masker_open(user_store, &mask_err);
    if (mask_err && r->recipe.secretc > 0) {
        fprintf(stderr, "backmux: error: refusing to print unmasked queued messages for process with secrets\n");
        return 1;
    }
    struct queued_print_ctx ctx = {.want = want, .masker = masker, .found = found};
    char err[256] = {0};
    int rc = 0;
    if (bm_acp_queue_for_each(target_store->base, r->id, print_queued_entry, &ctx, err, sizeof(err)) != BM_OK) {
        fprintf(stderr, "backmux: %s: cannot read its message queue: %s\n",
                target_label, err[0] ? err : "queue read error");
        rc = 1;
    }
    backmux_secret_masker_close(masker);
    return rc;
}

bool backmux_acp_msg_has_pending(const struct backmux_store *store,
                                 const struct backmux_run_record *r) {
    if (!store || !r || !backmux_record_is_acp_broker(r)) return false;
    return bm_acp_queue_has_pending(store->base, r->id) > 0;
}

/* Under BACKMUX_BRIDGE_SAFE_MSG=1 (set only by the host-side MCP bridge for
 * sandboxed brokers), terminal panes whose foreground program is not a known
 * agent harness must not have message text typed into their live PTY. Instead,
 * append to the pane's <id>.msgs log (readable via `backmux msg <pane> --received`).
 * Returns 1 if handled (with *rc_out set), 0 to proceed with normal pane typing. */
int backmux_bridge_safe_pane_msg(const struct backmux_store *user_store,
                                 const struct backmux_run_record *r,
                                 const char *label,
                                 const char *self_id,
                                 const char *self_name,
                                 const char *opname,
                                 const char *text,
                                 size_t len,
                                 int *rc_out) {
    const char *safe = getenv("BACKMUX_BRIDGE_SAFE_MSG");
    if (!safe || strcmp(safe, "1") != 0) return 0;
    if (!r || backmux_agent_of_record(r, NULL, 0)) return 0;

    char from[ALIAS_MAX_LEN + ID_STR_LEN + 1] = "-";
    bool from_call = false, is_op = false;
    resolve_sender_label(user_store, self_id, self_name, opname, false, from, sizeof(from), &is_op, &from_call);
    if (!from[0]) snprintf(from, sizeof(from), "%s", self_id && *self_id ? self_id : "agent");

    size_t ll = r->has_log ? strlen(r->log_path) : 0;
    char path[BACKMUX_PATH_MAX];
    if (ll < 5 || strcmp(r->log_path + ll - 4, ".log") != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s.msgs", (int)(ll - 4), r->log_path) != 0) {
        fprintf(stderr, "backmux: %s: cannot resolve message log path\n", label ? label : r->id);
        *rc_out = 1;
        return 1;
    }

    struct sha256_ctx h;
    unsigned char d[32];
    long long now = (long long)time(NULL);
    pid_t pid = getpid();
    backmux_sha256_init(&h);
    backmux_sha256_update(&h, &now, sizeof(now));
    backmux_sha256_update(&h, &pid, sizeof(pid));
    backmux_sha256_update(&h, text, len);
    backmux_sha256_final(&h, d);
    char mid[7];
    snprintf(mid, sizeof(mid), "%02x%02x%02x", d[0], d[1], d[2]);

    char head[ALIAS_MAX_LEN + ID_STR_LEN + 64];
    int hn = snprintf(head, sizeof(head), "%s %lld %d %s ", mid, now, (from_call && !is_op) ? 1 : 0, from);
    if (hn < 0 || (size_t)hn >= sizeof(head)) {
        *rc_out = 1;
        return 1;
    }
    char *line = malloc((size_t)hn + 2 * len + 2);
    if (!line) {
        *rc_out = 1;
        return 1;
    }
    memcpy(line, head, (size_t)hn);
    static const char hx[] = "0123456789abcdef";
    size_t o = (size_t)hn;
    for (size_t i = 0; i < len; i++) {
        line[o++] = hx[(unsigned char)text[i] >> 4];
        line[o++] = hx[(unsigned char)text[i] & 15];
    }
    line[o++] = '\n';

    int fd = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    int wrc = -1;
    if (fd >= 0) {
        (void)flock(fd, LOCK_EX);
        wrc = backmux_write_all(fd, line, o);
        (void)flock(fd, LOCK_UN);
        close(fd);
    }
    free(line);
    if (wrc != 0) {
        fprintf(stderr, "backmux: %s: cannot write inbox message: %s\n", label ? label : r->id, strerror(errno));
        *rc_out = 1;
        return 1;
    }
    printf("%s\n", mid);
    fflush(stdout);
    fprintf(stderr, "delivered to inbox (target pane is not an agent harness)\n");
    *rc_out = 0;
    return 1;
}
