#include "backmux/config.h"
#include "backmux/recording.h"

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

static int frame_image(FILE *f, struct backmux_snapshot *frame, const th_cursor *cursor, uint64_t at, bool draw_cursor) {
    frame->modes.cursor_visible = draw_cursor && cursor->visible && (!cursor->blink || at % TH_SECOND_NS < TH_SECOND_NS / 2);
    const struct backmux_render_options options = {.scale = 1, .cursor_shape = cursor->shape};
    return backmux_snapshot_write_png(frame, &options, f);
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

int backmux_recording_export_video(struct backmux_recording *r, uint64_t start, uint64_t end, const char *path, FILE *progress) {
    uint8_t palette[256][3];
    if (end < start || !export_palette(palette)) return -1;
    int input[2];
    if (pipe(input) != 0) return -1;
    pid_t pid = fork();
    if (!pid) {
        close(input[1]);
        if (dup2(input[0], STDIN_FILENO) < 0) _exit(126);
        if (input[0] != STDIN_FILENO) close(input[0]);
        execlp("ffmpeg", "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y",
               "-f", "image2pipe", "-framerate", "16", "-c:v", "png", "-i", "pipe:0",
               "-vf", "scale=1280:768:force_original_aspect_ratio=decrease,pad=1280:768:(ow-iw)/2:(oh-ih)/2,format=yuv420p",
               "-c:v", "libx264", "-preset", "veryfast", "-movflags", "+faststart", "-f", "mp4", path, (char *)NULL);
        fprintf(stderr, "backmux: could not run FFmpeg: %s\n", strerror(errno));
        _exit(127);
    }
    close(input[0]);
    if (pid < 0) { close(input[1]); return -1; }
    struct sigaction ignore = {.sa_handler = SIG_IGN}, previous;
    sigemptyset(&ignore.sa_mask);
    bool restore = sigaction(SIGPIPE, &ignore, &previous) == 0;
    FILE *stream = restore ? fdopen(input[1], "wb") : NULL;
    int rc = stream ? 0 : -1, reported = 0;
    if (!stream) close(input[1]);
    struct backmux_snapshot frame = {0};
    th_cursor cursor;
    for (uint64_t at = start; rc == 0;) {
        if (backmux_recording_frame(r, at, false, 80, 24, &frame, &cursor) != 0) { rc = -1; break; }
        resolve_palette(&frame, palette[0]);
        if (frame_image(stream, &frame, &cursor, at - start, true) != 0) { rc = -1; break; }
        report_progress(progress, &reported, at - start, end - start);
        if (end - at <= TH_BEAT_NS) break;
        at += TH_BEAT_NS;
    }
    if (stream && fclose(stream) != 0) rc = -1;
    if (restore) sigaction(SIGPIPE, &previous, NULL);
    backmux_snapshot_free(&frame);
    int status;
    pid_t waited;
    do { waited = waitpid(pid, &status, 0); } while (waited < 0 && errno == EINTR);
    if (waited != pid || !WIFEXITED(status) || WEXITSTATUS(status) != 0) { errno = EIO; rc = -1; }
    return rc;
}
