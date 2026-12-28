/* Non-ACP message input validation, sender routing, and received-message history. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux_ffi.h"
#include "process_adapter.h"
#include "backmux/remote.h"

bool backmux_msg_stdin_size(const char *text, size_t *length) {
    const char *expected = getenv("BACKMUX_API_MSG_SIZE");
    if (expected) {
        char size[32];
        snprintf(size, sizeof(size), "%zu", *length);
        if (!strcmp(size, expected)) {
            return true;
        }
        fputs("backmux: incomplete message input\n", stderr);
        return false;
    }
    while (*length && (text[*length - 1] == '\n' || text[*length - 1] == '\r')) {
        (*length)--;
    }
    return true;
}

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

/* Peer delivery already has an authenticated remote sender. Only resolve
 * the local destination, without claiming an inbox for the server. */
static int message_destination(const struct backmux_store *store, const char *target, char *inbox) {
    if (!strcmp(target, ":user")) {
        if (backmux_operator_name_peek(store, true, inbox, ALIAS_MAX_LEN + 1) ||
            !backmux_inbox_live(store, inbox)) {
            return ENOENT;
        }
    } else if (backmux_inbox_target(store, &target)) {
        snprintf(inbox, ALIAS_MAX_LEN + 1, "%s", target);
    }
    return 0;
}

int backmux_prepare_message(const struct backmux_store *store, const char *as, const char *target,
                            bool embedded, bool wait_reply, struct bm_message_route *route) {
    memset(route, 0, sizeof(*route));
    char peer[BACKMUX_AT_MACHINE_MAX] = "", sender[ID_STR_LEN] = "";
    bool linked = backmux_linked_sender(store, peer, sizeof(peer));
    if (!linked && backmux_message_sender(store, as, embedded, sender)) {
        return EACCES;
    }
    const char *id = linked ? NULL : sender[0] ? sender : getenv("BACKMUX_ID");
    const char *name = linked ? peer : sender[0] ? NULL : getenv("BACKMUX_NAME");
    bool outside = !(id && *id) && !(name && *name);
    if (wait_reply && !outside) {
        return EINVAL;
    }
    if (outside && backmux_operator_name(store, true, route->operator_name, sizeof(route->operator_name),
                                         &route->made) != 0) {
        if (wait_reply) {
            return errno ? errno : EIO;
        }
        route->operator_name[0] = '\0';
    }
    if (id && *id && backmux_checked_snprintf(route->id, sizeof(route->id), "%s", id)) {
        return EINVAL;
    }
    const char *from = id && *id ? id : name && *name ? name : route->operator_name;
    if (backmux_checked_snprintf(route->console_from, sizeof(route->console_from), "%s", from)) {
        return EINVAL;
    }
    resolve_sender_label(store, id, name, route->operator_name, linked, route->label, sizeof(route->label),
                         &route->is_operator, &route->reply);
    return message_destination(store, target, route->inbox);
}

int bm_message_destination(const char *user_dir, const char *target, char inbox[65]) {
    struct backmux_store user;
    if (!user_dir || !target || !inbox || backmux_init_user_store_dir(user_dir, &user)) return EINVAL;
    inbox[0] = 0;
    return message_destination(&user, target, inbox);
}

int bm_message_prepare(const char *user_dir, const char *session, const char *target,
                       struct bm_message_route *route) {
    struct backmux_store user;
    if (!user_dir || !target || !route || backmux_init_user_store_dir(user_dir, &user)) {
        return EINVAL;
    }
    return backmux_prepare_message(&user, session, target, true, false, route);
}

int bm_message_inbox(const char *user_dir, const char *inbox, const char *from, const char *text,
                     size_t length) {
    struct backmux_store user;
    if (!user_dir || !inbox || !from || !text || backmux_init_user_store_dir(user_dir, &user)) {
        return EINVAL;
    }
    if (!backmux_inbox_deliver(&user, inbox, from, text, length)) {
        return 0;
    }
    return errno ? errno : EIO;
}

struct msg_print_ctx {
    const char *want;
    struct backmux_secret_masker *masker;
    bool found;
    char *single;
    size_t single_len;
    int failed;
    bm_message_emit emit;
    void *context;
};

static void print_entry(void *vctx,
                        const char *id,
                        int64_t ts_secs,
                        const char *from,
                        const char *text,
                        size_t text_len) {
    struct msg_print_ctx *c = vctx;
    if (c->failed || (c->want && strcmp(id, c->want) != 0)) {
        return;
    }
    if (c->single) {
        c->failed = EEXIST;
        return;
    }
    uint8_t *masked = NULL;
    size_t masked_len = 0;
    const char *disp = text;
    size_t disp_len = text_len;
    int rc = backmux_secret_mask_buf(c->masker, text, text_len, &masked, &masked_len);
    if (rc < 0 || (rc > 0 && !masked)) {
        c->failed = EIO;
        return;
    }
    if (masked) {
        disp = (const char *)masked;
        disp_len = masked_len;
    }
    time_t tt = (time_t)ts_secs;
    struct tm tmv;
    char at[32] = "?";
    if (localtime_r(&tt, &tmv)) {
        strftime(at, sizeof(at), "%Y-%m-%d %H:%M:%S", &tmv);
    }
    const char *who = (from && *from) ? from : "-";
    char preview[64];
    char *rendered = NULL;
    size_t size = 0;
    struct bm_message_row row = {
        .id = id, .sender = from, .timestamp = ts_secs, .status = NULL,
        .text = disp, .length = disp_len, .fetched = false,
    };
    FILE *out = c->emit || c->want ? open_memstream(&rendered, &size) : stdout;
    if (!out) {
        c->failed = ENOMEM;
        goto done;
    }
    if (c->want) {
        fprintf(out, "id:   %s\nfrom: %s\nat:   %s\n\n",
                id, (from && *from) ? from : "(sender not recorded)", at);
        if (disp_len > 0) {
            (void)fwrite(disp, 1, disp_len, out);
        }
        fputc('\n', out);
    } else {
        size_t n = disp_len < 60 ? disp_len : 60;
        while (n > 0 && n < disp_len && ((unsigned char)disp[n] & 0xc0) == 0x80) {
            n--;
        }
        for (size_t i = 0; i < n; i++) {
            char ch = disp[i];
            preview[i] = (ch == '\n' || ch == '\r' || ch == '\t' || ch == '\0') ? ' ' : ch;
        }
        preview[n] = '\0';
        row.text = preview;
        row.length = n;
        row.truncated = n < disp_len;
        fprintf(out, "%s  %s  %-20s %s%s\n", id, at, who, preview, disp_len > n ? "..." : "");
    }
    if (c->emit || c->want) {
        bool failed = ferror(out);
        if (fclose(out) || failed) {
            c->failed = EIO;
        } else if (!c->emit) {
            c->single = rendered;
            c->single_len = size;
            rendered = NULL;
        } else {
            row.rendered = rendered;
            row.rendered_length = size;
            c->failed = c->emit(c->context, &row);
        }
        free(rendered);
    }
done:
    if (masked) {
        bm_bytes_free(masked, masked_len);
    }
    c->found = true;
}

static int hex_nibble(unsigned char c) {
    if (c >= '0' && c <= '9') {
        return c - '0';
    }
    if (c >= 'a' && c <= 'f') {
        return c - 'a' + 10;
    }
    if (c >= 'A' && c <= 'F') {
        return c - 'A' + 10;
    }
    return -1;
}

static int delivered_messages(const struct backmux_run_record *r, const char *target_label,
                              struct msg_print_ctx *ctx) {
    char path[BACKMUX_PATH_MAX];
    size_t ll = r->has_log ? strlen(r->log_path) : 0;
    FILE *mf = NULL;
    if (ll > 4 && !strcmp(r->log_path + ll - 4, ".log") &&
        backmux_checked_snprintf(path, sizeof(path), "%.*s.msgs", (int)(ll - 4), r->log_path) == 0) {
        int fd = backmux_open_owned_file_no_symlink(path, NULL);
        if (fd >= 0 && !(mf = fdopen(fd, "r"))) {
            int saved = errno;
            close(fd);
            errno = saved;
        }
        if (!mf && errno != ENOENT) {
            if (!ctx->emit) {
                fprintf(stderr, "backmux: %s: cannot read its message log %s: %s\n", target_label, path, strerror(errno));
            }
            return 1;
        }
    }
    const char *want = ctx->want;
    char *line = NULL;
    size_t line_cap = 0;
    ssize_t got;
    while (mf && (got = getline(&line, &line_cap, mf)) >= 0) {
        if (want && ctx->emit && (ctx->failed = ctx->emit(ctx->context, NULL))) {
            break;
        }
        if (got > 0 && line[got - 1] == '\n') {
            line[got - 1] = '\0';
        }
        char id[8], from[ALIAS_MAX_LEN + ID_STR_LEN + 1];
        long long when;
        int from_call, off = 0;
        _Static_assert(sizeof(from) == 78, "the %77s width below is sizeof(from) - 1");
        if (sscanf(line, "%7s %lld %d %77s %n", id, &when, &from_call, from, &off) == 4 && off > 0 &&
            (!want || !strcmp(id, want))) {
            char *hex = line + off;
            size_t n = strlen(hex) / 2;
            for (size_t k = 0; k < n; k++) {
                int hi = hex_nibble((unsigned char)hex[2 * k]);
                int lo = hex_nibble((unsigned char)hex[2 * k + 1]);
                unsigned v = 0;
                if (hi >= 0) {
                    v = lo >= 0 ? (unsigned)((hi << 4) | lo) : (unsigned)hi;
                }
                hex[k] = (char)v;
            }
            print_entry(ctx, id, when, strcmp(from, "-") ? from : NULL, hex, n);
            if (ctx->failed) {
                break;
            }
        }
    }
    free(line);
    if (!mf) {
        return 0;
    }
    bool error = ferror(mf);
    if (error && !ctx->emit) {
        fprintf(stderr, "backmux: %s: error reading its message log %s\n", target_label, path);
    }
    fclose(mf);
    return error ? 1 : 0;
}

static int read_history(const struct backmux_store *target_store,
                        const struct backmux_store *user_store,
                        const struct backmux_run_record *r,
                        const char *target_label,
                        const char *want, bm_message_emit emit, void *context) {
    (void)target_store;
    bool mask_err = false;
    struct backmux_secret_masker *masker = backmux_secret_masker_open(user_store, &mask_err);
    if (mask_err) {
        return EIO;
    }
    struct msg_print_ctx ctx = {.want = want, .masker = masker, .emit = emit, .context = context};
    int rc = delivered_messages(r, target_label, &ctx);
    backmux_secret_masker_close(masker);
    if (ctx.single && !rc && !ctx.failed &&
        fwrite(ctx.single, 1, ctx.single_len, stdout) != ctx.single_len) {
        ctx.failed = EIO;
    }
    free(ctx.single);
    if (ctx.failed) {
        if (!emit && ctx.failed == EEXIST) {
            fprintf(stderr, "backmux: %s: message ID %s is ambiguous. List messages with --received.\n", target_label, want);
        } else if (!emit) {
            fputs("backmux: cannot read the received messages\n", stderr);
        }
        return ctx.failed;
    }
    if (rc) {
        return EIO;
    }
    if (!emit && want && !ctx.found) {
        fprintf(stderr, "backmux: %s: no message %s in its message history\n", target_label, want);
        return ENOENT;
    }
    return 0;
}

int backmux_msg_history(const struct backmux_store *target_store,
                        const struct backmux_store *user_store,
                        const struct backmux_run_record *r,
                        const char *target_label,
                        const char *want) {
    return read_history(target_store, user_store, r, target_label, want, NULL, NULL) != 0;
}

int bm_process_messages(const struct bm_process_snapshot *s, const char *user_dir,
                        const char *want, bm_message_emit emit, void *context) {
    struct backmux_store user;
    if (!s || !user_dir || !emit) {
        return EINVAL;
    }
    if (backmux_init_user_store_dir(user_dir, &user)) {
        return EIO;
    }
    return read_history(&s->store, &user, &s->record, s->record.id, want, emit, context);
}
