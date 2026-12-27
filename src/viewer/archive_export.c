#include "backmux/config.h"
#include "backmux/recording.h"
#include "crt_frame.h"

/* Video samples the terminal once per beat. */
static bool export_palette(uint8_t colors[256][3]) {
    struct backmux_screen *screen = backmux_screen_new(1, 1);
    if (!screen) return false;
    uint8_t fg[3], bg[3];
    backmux_screen_palette(screen, fg, bg, colors);
    backmux_screen_free(screen);
    return true;
}

static void resolve_palette(struct backmux_snapshot *frame, const uint8_t *palette) {
    size_t count = (size_t)frame->rows * frame->cols;
    for (size_t i = 0; i < count; i++) {
        struct backmux_cell *cell = &frame->cells[i];
        if (cell->flags & BACKMUX_CELL_FG_INDEXED) memcpy(cell->fg, palette + 3 * cell->fg_idx, 3);
        if (cell->flags & BACKMUX_CELL_BG_INDEXED) memcpy(cell->bg, palette + 3 * cell->bg_idx, 3);
    }
}

struct png_slot {
    uint8_t *png;
    size_t png_len;
    struct backmux_cell *cells;
    size_t ncells;
    uint16_t rows, cols;
    uint32_t cursor_row, cursor_col, cursor_shape;
    bool valid;
};

static int frame_image(FILE *f, struct png_slot slots[2], struct backmux_snapshot *frame, const th_cursor *cursor, uint64_t at, bool draw_cursor) {
    bool cur_on = draw_cursor && cursor->visible && (!cursor->blink || at % TH_SECOND_NS < TH_SECOND_NS / 2);
    frame->modes.cursor_visible = cur_on;
    struct png_slot *slot = &slots[cur_on ? 1 : 0];
    size_t ncells = (size_t)frame->rows * frame->cols;
    bool same = slot->valid && slot->rows == frame->rows && slot->cols == frame->cols &&
                slot->ncells == ncells &&
                (!cur_on || (slot->cursor_row == cursor->row && slot->cursor_col == cursor->column &&
                             slot->cursor_shape == cursor->shape)) &&
                memcmp(slot->cells, frame->cells, ncells * sizeof(*slot->cells)) == 0;
    if (same) {
        return fwrite(slot->png, 1, slot->png_len, f) == slot->png_len ? 0 : -1;
    }
    char *buf = NULL;
    size_t len = 0;
    FILE *mem = open_memstream(&buf, &len);
    if (!mem) return -1;
    const struct backmux_render_options options = {.scale = 1, .cursor_shape = cursor->shape};
    int rc = backmux_snapshot_write_png(frame, &options, mem);
    if (fclose(mem) != 0) rc = -1;
    if (rc != 0) { free(buf); return -1; }
    struct backmux_cell *copy = malloc(ncells * sizeof(*copy));
    if (copy) {
        memcpy(copy, frame->cells, ncells * sizeof(*copy));
        free(slot->png);
        free(slot->cells);
        slot->png = (uint8_t *)buf;
        slot->png_len = len;
        slot->cells = copy;
        slot->ncells = ncells;
        slot->rows = frame->rows;
        slot->cols = frame->cols;
        slot->cursor_row = cursor->row;
        slot->cursor_col = cursor->column;
        slot->cursor_shape = cursor->shape;
        slot->valid = true;
    }
    int wrote = fwrite(buf, 1, len, f) == len ? 0 : -1;
    if (!copy) free(buf);
    return wrote;
}

struct crt_cache {
    struct crt_frame *ctx;
    uint8_t *prev_rgb;
    int prev_w, prev_h;
    const uint8_t *last_out;
};

/* Renders flat frame (cursor already drawn) through the CRT tube, caching
 * identical consecutive beats so idle spans write directly without rewarping. */
static int frame_crt_image(FILE *f, struct crt_cache *cache, struct backmux_snapshot *frame, const th_cursor *cursor,
                           uint64_t at, bool draw_cursor) {
    frame->modes.cursor_visible = draw_cursor && cursor->visible && (!cursor->blink || at % TH_SECOND_NS < TH_SECOND_NS / 2);
    const struct backmux_render_options options = {.scale = 0, .cursor_shape = cursor->shape};
    uint8_t *rgb = NULL;
    int w = 0, h = 0;
    if (backmux_snapshot_render_rgb(frame, &options, &rgb, &w, &h) != 0) return -1;
    size_t bytes = (size_t)w * (size_t)h * 3;
    bool same = cache->last_out && cache->prev_rgb && w == cache->prev_w && h == cache->prev_h &&
                memcmp(rgb, cache->prev_rgb, bytes) == 0;
    if (!same) {
        const uint8_t *out = crt_frame_render(cache->ctx, rgb, w, h);
        if (!out) {
            free(rgb);
            return -1;
        }
        free(cache->prev_rgb);
        cache->prev_rgb = rgb;
        cache->prev_w = w;
        cache->prev_h = h;
        cache->last_out = out;
    } else {
        free(rgb);
    }
    size_t frame_bytes = (size_t)CRT_FRAME_W * CRT_FRAME_H * 3;
    return fwrite(cache->last_out, 1, frame_bytes, f) == frame_bytes ? 0 : -1;
}

static void report_progress(FILE *progress, int *reported, uint64_t position, uint64_t duration) {
    if (!progress) return;
    int percent = position >= duration ? 99 : (int)(100.0L * position / duration);
    if (percent >= 100) percent = 99;
    if (percent <= *reported) return;
    fprintf(progress, "%03d\n", percent);
    fflush(progress);
    *reported = percent;
}

static void exec_ffmpeg(const char *path, bool crt) {
    if (crt) {
        execlp("ffmpeg", "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y",
               "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "1280x768", "-r", "16", "-i", "pipe:0",
               "-vf", "format=yuv420p",
               "-c:v", "libx264", "-preset", "veryfast", "-movflags", "+faststart", "-f", "mp4", path, (char *)NULL);
    } else {
        execlp("ffmpeg", "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y",
               "-f", "image2pipe", "-framerate", "16", "-c:v", "png", "-i", "pipe:0",
               "-vf", "scale=1280:768:force_original_aspect_ratio=decrease,pad=1280:768:(ow-iw)/2:(oh-ih)/2,format=yuv420p",
               "-c:v", "libx264", "-preset", "veryfast", "-movflags", "+faststart", "-f", "mp4", path, (char *)NULL);
    }
    fprintf(stderr, "backmux: could not run FFmpeg: %s\n", strerror(errno));
    _exit(127);
}

int backmux_recording_export_video(struct backmux_recording *r, uint64_t start, uint64_t end, bool crt,
                                   const char *path, FILE *progress) {
    uint8_t palette[256][3];
    if (!r->moves.play) {
        errno = r->moves.unsupported ? EPROTONOSUPPORT : (r->moves.error ? r->moves.error : ENOENT);
        return -1;
    }
    if (end < start || !export_palette(palette)) return -1;
    struct crt_cache cache = {0};
    if (crt) {
        cache.ctx = crt_frame_new();
        if (!cache.ctx) return -1;
    }
    int input[2];
    if (pipe(input) != 0) {
        crt_frame_free(cache.ctx);
        return -1;
    }
    pid_t pid = fork();
    if (!pid) {
        close(input[1]);
        if (dup2(input[0], STDIN_FILENO) < 0) _exit(126);
        if (input[0] != STDIN_FILENO) close(input[0]);
        exec_ffmpeg(path, crt);
    }
    close(input[0]);
    if (pid < 0) {
        close(input[1]);
        crt_frame_free(cache.ctx);
        return -1;
    }
    struct sigaction ignore = {.sa_handler = SIG_IGN}, previous;
    sigemptyset(&ignore.sa_mask);
    bool restore = sigaction(SIGPIPE, &ignore, &previous) == 0;
    FILE *stream = restore ? fdopen(input[1], "wb") : NULL;
    int rc = stream ? 0 : -1, reported = 0;
    if (!stream) close(input[1]);
    struct backmux_snapshot frame = {0};
    struct png_slot png_slots[2] = {0};
    th_cursor cursor;
    for (uint64_t at = start; rc == 0;) {
        /* The last interval can contain the entire run. Sampling its
         * start loses a final switch to the application's screen. */
        uint64_t sample = end - at <= TH_BEAT_NS ? end : at;
        if (backmux_recording_frame(r, sample, false, 80, 24, &frame, &cursor) != 0) { rc = -1; break; }
        resolve_palette(&frame, palette[0]);
        int wrote = crt ? frame_crt_image(stream, &cache, &frame, &cursor, at - start, true)
                        : frame_image(stream, png_slots, &frame, &cursor, at - start, true);
        if (wrote != 0) { rc = -1; break; }
        report_progress(progress, &reported, at - start, end - start);
        if (end - at <= TH_BEAT_NS) break;
        at += TH_BEAT_NS;
    }
    if (stream && fclose(stream) != 0) rc = -1;
    if (restore) sigaction(SIGPIPE, &previous, NULL);
    backmux_snapshot_free(&frame);
    for (int i = 0; i < 2; i++) { free(png_slots[i].png); free(png_slots[i].cells); }
    free(cache.prev_rgb);
    crt_frame_free(cache.ctx);
    int status;
    pid_t waited;
    do { waited = waitpid(pid, &status, 0); } while (waited < 0 && errno == EINTR);
    if (waited != pid || !WIFEXITED(status) || WEXITSTATUS(status) != 0) { errno = EIO; rc = -1; }
    return rc;
}
