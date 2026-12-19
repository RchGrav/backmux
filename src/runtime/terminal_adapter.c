#include "backmux/config.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"
#include "process_adapter.h"
#include "screen_saved.h"

/* Validate the entire batch before the broker can apply the first key. */
int bm_terminal_keys(const char *const *keys, size_t count) {
    if (!count) return 0;
    struct backmux_screen *screen = backmux_screen_new(2, 2);
    if (!screen) return ENOMEM;
    int rc = 0;
    for (size_t i = 0; i < count; i++) {
        if (backmux_screen_send_key(screen, keys[i]) != 0) {
            rc = EINVAL;
            break;
        }
        backmux_screen_discard_output(screen);
    }
    backmux_screen_free(screen);
    return rc;
}

/* Recall can replace the listener at the same path. Check after connecting
 * and before writing. A later replacement cannot receive this connection. */
static int confirm_record(const struct backmux_store *store, const struct backmux_run_record *wanted,
                          enum run_state *state) {
    struct backmux_run_record current;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, wanted->id, &current, path, sizeof(path)))
        return ENOENT;
    bool same = backmux_same_execution(&current, wanted) && current.broker_pid == wanted->broker_pid &&
                current.has_console && !strcmp(current.console_sock, wanted->console_sock);
    if (same && state) {
        char boot[128];
        *state = backmux_eval_state(&current, backmux_boot_id_or_null(boot));
    }
    backmux_free_run_record(&current);
    return same ? 0 : ESTALE;
}

struct console_target {
    const struct backmux_store *store;
    const struct backmux_run_record *record;
};

static int confirm_console(void *context) {
    struct console_target *target = context;
    return confirm_record(target->store, target->record, NULL);
}

/* Only a refused connection or an explicit busy frame proves the broker
 * did not act. A lost acknowledgement must never repeat input. */
static bool rejected(int result, const unsigned char *reply, size_t len, bool submitted) {
    if (result) return !submitted && errno == ECONNREFUSED;
    return len == sizeof("error busy\n") - 1 && !memcmp(reply, "error busy\n", len);
}

int backmux_screen_request(const struct backmux_store *store, const struct backmux_run_record *record,
                           const char *request, size_t len, unsigned char **reply, size_t *reply_len) {
    struct console_target target = {store, record};
    struct backmux_control ctl = {.wake = -1, .queue_connect = true};
    int rc = backmux_console_exchange(record->console_sock, request, len, reply, reply_len, &ctl);
    if (!rejected(rc, *reply, *reply_len, ctl.submitted)) return rc;
    int saved = errno;
    int64_t deadline = backmux_monotonic_ms() + 10000;
    ctl.confirm = confirm_console;
    ctl.context = &target;
    struct backmux_event_watch watch;
    backmux_event_watch_init(&watch);
    bool capacity = backmux_event_watch_add_endpoint(&watch, record->console_sock);
    pid_t pid = backmux_record_watch_pid(record);
    if (pid <= 0 || !backmux_event_watch_add_pid(&watch, pid))
        (void)backmux_event_watch_add_dir(&watch, store->record_dir);

    /* Check once after arming. A slot may already have opened between
     * the rejection and the watch. Further attempts need an event. */
    for (;;) {
        enum run_state state = STATE_UNKNOWN;
        int error = confirm_record(store, record, &state);
        if (error || state == STATE_EXITED || state == STATE_STALE || state == STATE_FAILED) {
            free(*reply);
            *reply = NULL;
            *reply_len = 0;
            saved = error ? error : ENOENT;
            rc = -1;
            break;
        }
        if ((rc && state != STATE_RUNNING) || backmux_monotonic_ms() >= deadline) break;
        free(*reply);
        rc = backmux_console_exchange(record->console_sock, request, len, reply, reply_len, &ctl);
        saved = errno;
        if (!rejected(rc, *reply, *reply_len, ctl.submitted) || !capacity) break;
        unsigned events;
        do {
            int64_t left = deadline - backmux_monotonic_ms();
            events = left <= 0 ? BACKMUX_EVENT_TIMEOUT : backmux_event_watch_wait(&watch, (int)left);
        } while (events == BACKMUX_EVENT_SIGNAL);
        if (!(events & (BACKMUX_EVENT_PID | BACKMUX_EVENT_PATH))) break;
    }
    backmux_event_watch_close(&watch);
    errno = saved;
    return rc;
}

/* A console process running where this shell cannot see its pid (another PID
 * namespace): follow the chain of command and ask its broker - which can see
 * its program - to signal it. 0 when asked, -1 when no broker answers. */
int backmux_signal_through_broker(const struct backmux_store *store, const struct backmux_run_record *r, int sig) {
    char req[32];
    snprintf(req, sizeof(req), "signal sig=%d", sig);
    unsigned char *reply = NULL;
    size_t len = 0;
    struct console_target target = {store, r};
    struct backmux_control ctl = {.wake = -1, .confirm = confirm_console, .context = &target};
    bool ok = backmux_console_exchange(r->console_sock, req, strlen(req), &reply, &len, &ctl) == 0 && reply &&
              strncmp((const char *)reply, "ok", 2) == 0;
    free(reply);
    return ok ? 0 : -1;
}

static int confirm(void *context) {
    struct bm_process_snapshot *target = context;
    const struct backmux_run_record *wanted = &target->record;
    char store[LINKED_TOKEN_LEN + 1];
    if (linked_self_id(&target->store, store) || strcmp(store, target->store_id)) return ESTALE;
    return confirm_record(&target->store, wanted, NULL);
}

int bm_terminal_exchange(struct bm_process_snapshot *target, const unsigned char *request, size_t len,
                         int timeout_ms, int wake, unsigned char **reply, size_t *reply_len, bool *submitted) {
    struct backmux_control ctl = {
        .wake = wake, .deadline = backmux_monotonic_ms() + timeout_ms, .confirm = confirm, .context = target,
    };
    int rc = backmux_console_exchange(target->record.console_sock, (const char *)request, len, reply, reply_len, &ctl);
    *submitted = ctl.submitted;
    return rc ? errno : 0;
}

static int saved_frame(struct bm_process_snapshot *s, bool alt, int timeout_ms, int wake, struct backmux_snapshot *frame) {
    char boot[128];
    if (backmux_eval_state(&s->record, backmux_boot_id_or_null(boot)) == STATE_EXITED) {
        int rc = backmux_await_final_frame(&s->store, &s->record, timeout_ms, wake);
        if (rc) return rc;
    }
    return backmux_saved_frame(&s->store, &s->record, alt, frame);
}

int bm_terminal_match(struct bm_process_snapshot *target, const char *pattern, bool regex, const char *since,
                      int timeout_ms, int wake, bool *hit, uint64_t *seq, int *exit_code) {
    struct backmux_snapshot frame;
    int rc = saved_frame(target, false, timeout_ms, wake, &frame);
    if (rc) return rc;
    *hit = backmux_saved_match(&frame, pattern, regex, since);
    *seq = frame.meta.output_seq;
    *exit_code = frame.meta.has_exit_code ? frame.meta.exit_code : -1;
    backmux_snapshot_free(&frame);
    return 0;
}

static int render(const struct backmux_snapshot *s, const struct bm_frame_options *options,
                  struct bm_frame_data *out) {
    char *buf = NULL;
    size_t n = 0;
    FILE *f = open_memstream(&buf, &n);
    if (!f) return errno;
    int rc;
    if (options->png) {
        struct backmux_render_options opts;
        backmux_render_options_init(&opts);
        opts.cursor_ring = options->cursor_ring;
        opts.ruler = !options->no_ruler;
        opts.footer = !options->no_footer;
        opts.mouse_marker = !options->no_mouse_marker;
        opts.scale = options->scale;
        rc = backmux_snapshot_write_grid(s, f, !options->no_footer);
        if (!rc && fputc(0, f) == EOF) rc = -1;
        if (!rc) rc = backmux_snapshot_write_png(s, &opts, f);
    } else if (options->grid) {
        rc = backmux_snapshot_write_grid(s, f, false);
    } else {
        rc = backmux_snapshot_write_text(s, f, options->ruler);
    }
    if (fclose(f) || rc || !buf) {
        free(buf);
        return EIO;
    }
    *out = (struct bm_frame_data){
        .bytes = (unsigned char *)buf, .len = n, .seq = s->meta.output_seq, .idle_ms = s->meta.idle_ms,
        .exit_code = s->meta.has_exit_code ? s->meta.exit_code : -1, .mouse = s->modes.mouse,
        .mouse_row = s->meta.has_mouse ? s->meta.mouse_row : -1, .mouse_col = s->meta.has_mouse ? s->meta.mouse_col : -1,
        .rows = s->rows, .cols = s->cols, .cursor_row = s->cursor_row, .cursor_col = s->cursor_col,
        .running = s->meta.running, .cursor_visible = s->modes.cursor_visible, .alt_screen = s->modes.alt_screen,
        .paste = s->modes.bracketed_paste, .cursor_keys = s->modes.app_cursor_keys, .size_by_agent = s->meta.size_by_agent,
    };
    memcpy(out->title, s->title, sizeof(out->title));
    out->title[sizeof(out->title)-1] = 0;
    return 0;
}

int bm_terminal_frame(struct bm_process_snapshot *target, const unsigned char *wire, size_t len,
                      const struct bm_frame_options *options, struct bm_frame_data *out) {
    struct backmux_snapshot frame;
    if (wire) {
        if (backmux_snapshot_parse(wire, len, &frame)) return EPROTO;
    } else {
        int rc = saved_frame(target, options->alt, options->timeout_ms, options->wake, &frame);
        if (rc) return rc;
    }
    int rc = backmux_mask_snapshot(&frame, options->masker) ? EACCES : render(&frame, options, out);
    backmux_snapshot_free(&frame);
    return rc;
}
