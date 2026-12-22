#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "store_internal.h"

bool backmux_process_keep_running(const struct backmux_run_record *r) {
    if (r->has_protected) return r->protected;
    bool brokered = r->has_console || r->recipe.mode_tty || (r->recipe.mode_interactive && !r->has_started_at);
    return !brokered;
}

static int history_path(const struct backmux_store *store, const char *id, char *path, size_t size) {
    if (!backmux_valid_id(id)) { errno = EINVAL; return -1; }
    return backmux_checked_snprintf(path, size, "%s/%s.history", store->log_dir, id);
}

int backmux_history_read(const struct backmux_store *store, const char *id, struct backmux_history *history) {
    *history = (struct backmux_history){.log_protected = true, .recording_protected = true};
    char path[BACKMUX_PATH_MAX], *json = NULL;
    if (history_path(store, id, path, sizeof(path)) != 0) return -1;
    if (backmux_read_owned_file_capped(path, 4096, &json, NULL) != 0) return errno == ENOENT ? 0 : -1;
    bool valid = backmux_json_get_bool(json, "log_protected", &history->log_protected) == 0 &&
                 backmux_json_get_bool(json, "recording_protected", &history->recording_protected) == 0;
    (void)backmux_json_get_i64(json, "created_ns", &history->created_ns);
    if (backmux_json_get_str(json, "name", history->name, sizeof(history->name)) != 0 || !backmux_valid_alias(history->name))
        history->name[0] = '\0';
    free(json);
    if (!valid) { errno = EINVAL; return -1; }
    return 0;
}

static int emit_history(FILE *file, void *data) {
    const struct backmux_history *h = data;
    fprintf(file, "{\"name\": \"%s\", \"created_ns\": %" PRId64 ", \"log_protected\": %s, \"recording_protected\": %s}\n",
            h->name, h->created_ns, h->log_protected ? "true" : "false", h->recording_protected ? "true" : "false");
    return ferror(file) ? -1 : 0;
}

int backmux_history_write(const struct backmux_store *store, const char *id, const struct backmux_history *history) {
    char name[ID_STR_LEN + 16], written[BACKMUX_PATH_MAX];
    if (!backmux_valid_id(id) || (history->name[0] && !backmux_valid_alias(history->name))) { errno = EINVAL; return -1; }
    if (backmux_checked_snprintf(name, sizeof(name), "%s.history", id) != 0) return -1;
    struct backmux_history copy = *history;
    return backmux_atomic_write_json(store->log_dir, name, 0600, false, emit_history, &copy, written, sizeof(written));
}

bool backmux_media_exists(const struct backmux_store *store, const char *id, const char *suffix) {
    struct stat st;
    char path[BACKMUX_PATH_MAX];
    return backmux_valid_id(id) && backmux_checked_snprintf(path, sizeof(path), "%s/%s%s", store->log_dir, id, suffix) == 0 &&
           lstat(path, &st) == 0 && (S_ISREG(st.st_mode) || (!strcmp(suffix, ".pinot") && S_ISDIR(st.st_mode)));
}

/* The caller holds the process-store lock until the launch record is removed. */
int backmux_history_retain_name(const struct backmux_store *store, const struct backmux_run_record *r) {
    if (!backmux_media_exists(store, r->id, ".log") && !backmux_media_exists(store, r->id, ".output") &&
        !backmux_recording_exists(store, r->id)) return 0;
    struct backmux_history history;
    if (backmux_history_read(store, r->id, &history) != 0) return -1;
    if (r->has_name) snprintf(history.name, sizeof(history.name), "%s", r->name);
    history.created_ns = r->created_unix_ns;
    return backmux_history_write(store, r->id, &history);
}

static bool gap(const struct backmux_store *store, const char *id, const char *suffix, uint64_t *through) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s%s.gap", store->log_dir, id, suffix) != 0) return false;
    struct stat st;
    if (lstat(path, &st) || !S_ISREG(st.st_mode)) return false;
    if (backmux_read_owned_file_capped(path, 32, &text, NULL) != 0) return true;
    char *end = NULL;
    errno = 0;
    uint64_t n = strtoull(text, &end, 10);
    if (!errno && *text >= '0' && *text <= '9' && !strcmp(end, "\n")) *through = n;
    free(text);
    return true;
}

struct backmux_coverage backmux_coverage_read(const struct backmux_store *store, const char *id) {
    struct backmux_coverage c = {0};
    if (!backmux_valid_id(id)) return c;
    c.log_gap = gap(store, id, ".log", &c.log_end);
    c.run_gap = gap(store, id, ".runs", &c.run_ns);
    c.screen_gap = gap(store, id, ".pinot", &c.screen_ns) || gap(store, id, ".th6", &c.screen_ns);
    return c;
}

void backmux_coverage_print(FILE *out, const struct backmux_coverage *c) {
    if (c->log_gap) fprintf(out, "Incomplete log. Last indexed offset %" PRIu64 " bytes.\n", c->log_end);
    if (c->run_gap) {
        fputs("Incomplete run history.", out);
        if (c->run_ns) fprintf(out, " Last confirmed run event at %" PRIu64 " ns.", c->run_ns);
        fputc('\n', out);
    }
    if (c->screen_gap) {
        fputs("Incomplete screen history.", out);
        if (c->screen_ns) fprintf(out, " Last confirmed flush at %" PRIu64 " ns.", c->screen_ns);
        fputc('\n', out);
    }
}
