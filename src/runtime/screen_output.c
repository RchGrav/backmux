/* Serialize one captured screen for screenshot and the MCP frame reader. */
#include "backmux/runtime_internal.h"
#include "backmux/app.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/recording.h"
#include "backmux/screen.h"

static const char *mouse_mode_name(uint8_t m) {
    switch (m) {
    case BACKMUX_MOUSE_CLICK: return "click";
    case BACKMUX_MOUSE_DRAG: return "drag";
    case BACKMUX_MOUSE_MOVE: return "move";
    default: return "none";
    }
}

static int write_peek_json(FILE *f, const struct backmux_run_record *record, const struct backmux_snapshot *s,
                           const char *image, bool header_only) {
    fprintf(f, "{\n  \"process\": \"%s\",\n  \"name\": ", record->id);
    if (record->has_name && record->name[0]) {
        fputc('"', f);
        backmux_json_escape(f, record->name);
        fputc('"', f);
    } else {
        fputs("null", f);
    }
    fprintf(f, ",\n  \"running\": %s,\n  \"exit_code\": ", s->meta.running ? "true" : "false");
    if (s->meta.has_exit_code) fprintf(f, "%d", s->meta.exit_code);
    else fputs("null", f);
    fprintf(f, ",\n  \"rows\": %u,\n  \"cols\": %u,\n", s->rows, s->cols);
    fprintf(f, "  \"cursor\": {\"row\": %u, \"col\": %u, \"visible\": %s},\n", s->cursor_row, s->cursor_col,
            s->modes.cursor_visible ? "true" : "false");
    fputs("  \"title\": \"", f);
    backmux_json_escape(f, s->title);
    fprintf(f, "\",\n  \"alt_screen\": %s,\n", s->modes.alt_screen ? "true" : "false");
    fprintf(f, "  \"mouse\": \"%s\",\n", mouse_mode_name(s->modes.mouse));
    fprintf(f, "  \"bracketed_paste\": %s,\n", s->modes.bracketed_paste ? "true" : "false");
    fprintf(f, "  \"cursor_keys\": \"%s\",\n", s->modes.app_cursor_keys ? "application" : "normal");
    fprintf(f, "  \"output_seq\": %" PRIu64 ",\n  \"idle_ms\": %u,\n", s->meta.output_seq, s->meta.idle_ms);
    fprintf(f, "  \"size_set_by\": \"%s\",\n", s->meta.size_by_agent ? "resize" : "terminal");
    if (s->meta.has_mouse) fprintf(f, "  \"last_mouse\": {\"row\": %u, \"col\": %u}", s->meta.mouse_row, s->meta.mouse_col);
    else fputs("  \"last_mouse\": null", f);
    if (header_only) return fputs("\n}\n", f) < 0 ? -1 : 0;
    fputs(",\n", f);
    if (image) {
        fputs("  \"image\": \"", f);
        backmux_json_escape(f, image);
        fputs("\",\n", f);
    }
    fputs("  \"lines\": [", f);
    size_t cap = (size_t)s->cols * BACKMUX_CELL_UTF8 + 1;
    char *line = malloc(cap);
    if (!line) return -1;
    for (int r = 0; r < s->rows; r++) {
        backmux_snapshot_row_text(s, r, line, cap);
        fputs(r ? ",\n    \"" : "\n    \"", f);
        backmux_json_escape(f, line);
        fputc('"', f);
    }
    free(line);
    return fputs("\n  ]\n}\n", f) < 0 ? -1 : 0;
}

static int write_frame_header(const struct backmux_run_record *record, const struct backmux_snapshot *snap) {
    /* The masked text writer uses write(2). Flush the buffered header and
     * delimiter before the payload so the reader sees a single frame. */
    if (write_peek_json(stdout, record, snap, NULL, true) < 0 || fputc(0, stdout) == EOF ||
        fflush(stdout) || ferror(stdout)) return 3;
    return 0;
}

static int write_peek_text(struct backmux_secret_masker *m, const struct backmux_run_record *record,
                            const struct backmux_snapshot *snap, const char *image, bool json, bool ruler) {
    char *buf = NULL;
    size_t len = 0;
    FILE *f = open_memstream(&buf, &len);
    if (!f) return 3;
    int rc = json ? write_peek_json(f, record, snap, image, false) : backmux_snapshot_write_text(snap, f, ruler);
    if (ferror(f)) rc = -1;
    if (fclose(f) != 0 || rc != 0) {
        free(buf);
        return 3;
    }
    if (!json && !ruler && snap->rows && snap->cols) {
        bool *wrapped = calloc(snap->rows, sizeof(*wrapped));
        if (!wrapped) rc = 3;
        else {
            for (int r = 0; r < snap->rows; r++)
                wrapped[r] = (snap->cells[(size_t)r * snap->cols].flags & BACKMUX_CELL_WRAPPED) != 0;
            if (backmux_secret_mask_write_wrapped(m, STDOUT_FILENO, buf, len, wrapped, snap->rows) != 0) rc = 3;
            free(wrapped);
        }
    } else if (backmux_secret_mask_write(m, STDOUT_FILENO, buf, len) != 0) {
        rc = 3;
    }
    free(buf);
    return rc;
}

/* Publish the new image only after rendering and closing it successfully. */
static int save_png(const char *path, const struct backmux_snapshot *snap,
                    const struct backmux_render_options *ro) {
    char dir[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s", path)) return -1;
    char *slash = strrchr(dir, '/');
    if (slash) slash[slash == dir ? 1 : 0] = '\0';
    else strcpy(dir, ".");
    int fd = backmux_open_unique_temp(dir, "screenshot", 0600, tmp, sizeof(tmp));
    if (fd < 0) return -1;
    FILE *f = fdopen(fd, "wb");
    int rc = f ? backmux_snapshot_write_png(snap, ro, f) : -1;
    if (f ? fclose(f) : close(fd)) rc = -1;
    if (!rc && !rename(tmp, path)) return 0;
    int err = errno;
    unlink(tmp);
    errno = err;
    return -1;
}

static int output_png(const struct backmux_snapshot *snap, const struct backmux_peek_output *out) {
    const char *path = out->image;
    FILE *f = stdout;
    if (strcmp(path, "-")) {
        struct stat st;
        if (lstat(path, &st) < 0)
            return errno == ENOENT ? save_png(path, snap, out->render) : -1;
        if (S_ISREG(st.st_mode)) {
            /* A writable directory alone must not override a read-only file. */
            if (access(path, W_OK)) return -1;
            return save_png(path, snap, out->render);
        }
        if (S_ISLNK(st.st_mode)) { errno = ELOOP; return -1; }
        /* Named pipes and devices are streams. Never rename over them. */
        if (!S_ISFIFO(st.st_mode) && !S_ISCHR(st.st_mode)) { errno = EINVAL; return -1; }
        int fd = open(path, O_WRONLY | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) return -1;
        f = fdopen(fd, "wb");
        if (!f) { close(fd); return -1; }
    }
    int rc = backmux_snapshot_write_png(snap, out->render, f);
    if ((f == stdout ? fflush(f) : fclose(f)) != 0) rc = -1;
    return rc;
}

static int write_png(const struct backmux_snapshot *snap, const struct backmux_peek_output *out) {
    if (!output_png(snap, out)) return 0;
    fprintf(stderr, "backmux: failed to write image %s: %s\n", out->image, strerror(errno));
    return 3;
}

/* A shell cannot attach an image. Keep one image per harness and target. */
static int shell_capture(const struct backmux_store *store, pid_t reader, const char *target,
                         const struct backmux_snapshot *snap, const struct backmux_render_options *ro) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/.screenshot-%ld-%s.png", store->base,
                                 (long)reader, *target ? target : "mux")) return 3;
    if (save_png(path, snap, ro)) return 3;
    fprintf(stderr, "Image: %s\n", path);
    return 0;
}

static pid_t shell_reader(void) {
    char home[BACKMUX_PATH_MAX];
    const char *role = getenv("BACKMUX_ROLE");
    pid_t pid = backmux_reader_agent(backmux_home_dir(home, sizeof(home)), true);
    return !pid && role && !strcmp(role, "operator") ? getppid() : pid;
}

int backmux_write_peek(const struct backmux_store *store, const struct backmux_run_record *record,
                       struct backmux_snapshot *snap, const struct backmux_peek_output *out) {
    /* Escape sequences, row labels and pixels obscure matches after formatting.
     * Apply the same mask to the cells and metadata for this capture. */
    bool automatic = !out->image && !out->json && !out->ruler && !out->text && !out->header;
    pid_t reader = automatic && !out->mcp ? shell_reader() : 0;
    bool grid = !out->json && !out->image && !out->ruler && !out->header && (out->text || out->mcp || reader);
    bool cells = grid || out->image || out->json || out->ruler || out->mcp || out->header;
    bool error = false;
    struct backmux_secret_masker *m = backmux_secret_masker_open(store, &error);
    int rc = 0;
    if ((error && (cells || record->recipe.secretc)) || (cells && backmux_secret_mask_frame(m, snap))) {
        fputs("backmux: cannot mask the screen. Check the credential vault.\n", stderr);
        rc = 3;
    }
    if (!rc && grid) {
        /* One snapshot for both presentations. Only the MCP adapter consumes
         * the NUL-delimited grid and PNG on its private child pipe. */
        if (backmux_snapshot_write_grid(snap, stdout, automatic && out->render->footer)) rc = 3;
        if (!rc && automatic && out->mcp &&
            (fputc(0, stdout) == EOF || backmux_snapshot_write_png(snap, out->render, stdout))) rc = 3;
        if (!rc && reader && shell_capture(store, reader, record->id, snap, out->render)) {
            fputs("backmux: could not save the screenshot. The screen text is available.\n", stderr);
            rc = 3;
        }
        backmux_secret_masker_close(m);
        return rc;
    }
    if (!rc && out->header) rc = write_frame_header(record, snap);
    if (!rc && out->image) rc = write_png(snap, out);
    if (!rc && (!out->image || ((out->text || out->json) && strcmp(out->image, "-"))))
        rc = write_peek_text(m, record, snap, out->image, out->json, out->ruler);
    backmux_secret_masker_close(m);
    return rc;
}

int bm_render_recording(const struct th_state *screen, bool png, unsigned char **bytes, size_t *len) {
    struct backmux_snapshot frame = {0};
    if (!backmux_recording_snapshot(screen, &frame)) return -1;
    th_cursor cursor = {0};
    (void)th_state_get_cursor(screen, frame.modes.alt_screen, &cursor);
    frame.cursor_row = cursor.row;
    frame.cursor_col = cursor.column;
    frame.modes.cursor_visible = cursor.visible != 0;
    char *buf = NULL;
    size_t n = 0;
    FILE *out = open_memstream(&buf, &n);
    int rc = -1;
    if (out) {
        if (png) {
            struct backmux_render_options opts;
            backmux_render_options_init(&opts);
            rc = backmux_snapshot_write_png(&frame, &opts, out);
        } else rc = backmux_snapshot_write_text(&frame, out, true);
        if (fclose(out) != 0) rc = -1;
    }
    backmux_snapshot_free(&frame);
    if (rc != 0 || !buf) {
        free(buf);
        return -1;
    }
    *bytes = (unsigned char *)buf;
    *len = n;
    return 0;
}
