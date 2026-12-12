#include "backmux/config.h"
#include "backmux/recording.h"
#include "archive.h"

static int read_at(void *ctx, uint64_t offset, void *data, size_t size) {
    if (offset > INT64_MAX || size > (uint64_t)INT64_MAX - offset) return -1;
    int fd = *(int *)ctx;
    size_t done = 0;
    while (done < size) {
        ssize_t n = pread(fd, (char *)data + done, size - done, (off_t)(offset + done));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1;
        done += (size_t)n;
    }
    return 0;
}

int backmux_recording_open(struct backmux_recording *recording, const char *path) {
    *recording = (struct backmux_recording){.fd = -1};
    recording->reader = viewer_open_archive_file(path, &recording->fd);
    if (recording->reader) backmux_moves_open(&recording->moves, path);
    return recording->reader ? 0 : -1;
}

int backmux_recording_open_io(struct backmux_recording *recording, const struct backmux_recording_io *io) {
    *recording = (struct backmux_recording){.fd = -1, .io = *io};
    recording->reader = backmux_archive_open_io(&recording->io); /* the reader keeps &recording->io */
    if (recording->reader) backmux_moves_open_io(&recording->moves, io);
    return recording->reader ? 0 : -1;
}

void backmux_recording_close(struct backmux_recording *recording) {
    if (recording->reader) th_reader_close(recording->reader);
    if (recording->layout) th_state_destroy(recording->layout);
    backmux_moves_close(&recording->moves);
    if (recording->fd >= 0) close(recording->fd);
    *recording = (struct backmux_recording){.fd = -1};
}

int backmux_recording_frame(struct backmux_recording *recording, uint64_t time_ns, bool spread, unsigned cols,
                            unsigned rows, struct backmux_snapshot *out, th_cursor *cursor) {
    th_seek_result position;
    uint64_t at;
    if (th_seek_time(recording->reader, time_ns, &position) != TH_OK ||
        th_reader_beat_time(recording->reader, position.selected_time_ns, &at) != TH_OK) return -1;
    const th_state *state;
    if (position.representation == TH_REPR_LOGICAL) {
        recording->moves.spatial = false;
        if (!recording->layout && th_state_create(&recording->layout, cols, rows) != TH_OK) return -1;
        if (th_layout_playback(recording->reader, cols, rows, at, spread, recording->layout,
                               &recording->moves.history_rows, &recording->moves.history_up) != TH_OK) return -1;
        state = recording->layout;
    } else if (!(state = backmux_moves_state(&recording->moves, at, spread))) return -1;
    if (!backmux_recording_snapshot(state, out)) return -1;
    *cursor = (th_cursor){0};
    (void)th_state_get_cursor(state, out->modes.alt_screen, cursor);
    out->cursor_row = cursor->row;
    out->cursor_col = cursor->column;
    out->modes.cursor_visible = cursor->visible != 0;
    return 0;
}

int backmux_recording_copy(const struct backmux_recording *recording, FILE *out) {
    uint64_t end = 0;
    if (th_reader_committed_end(recording->reader, &end) != TH_OK) return -1;
    unsigned char buf[65536];
    for (uint64_t at = 0; at < end;) {
        size_t len = end - at < sizeof(buf) ? (size_t)(end - at) : sizeof(buf);
        int got = recording->fd >= 0 ? read_at((void *)&recording->fd, at, buf, len)
                                     : recording->io.read_at(recording->io.ctx, BACKMUX_RECORDING_THST, at, buf, len);
        if (got != 0 || fwrite(buf, 1, len, out) != len) return -1;
        at += len;
    }
    return 0;
}
