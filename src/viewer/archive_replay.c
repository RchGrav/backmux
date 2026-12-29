#include "backmux/config.h"
#include "backmux/recording.h"
#include "archive.h"
#include "th_rec.h"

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
    backmux_moves_close(&recording->moves);
    if (recording->fd >= 0) close(recording->fd);
    *recording = (struct backmux_recording){.fd = -1};
}

int backmux_recording_run_count(const char *runs_path, uint64_t *count_out) {
    if (!runs_path || !count_out) {
        errno = EINVAL;
        return -1;
    }
    *count_out = 0;
    int fd = -1;
    th_reader *reader = viewer_open_archive_file(runs_path, &fd);
    if (!reader) return -1;
    th_status status = th_reader_run_count(reader, count_out);
    th_reader_close(reader);
    if (fd >= 0) close(fd);
    if (status != TH_OK) {
        errno = status == TH_ERR_UNSUPPORTED ? EPROTONOSUPPORT : EIO;
        return -1;
    }
    return 0;
}

int backmux_recording_frame(struct backmux_recording *recording, uint64_t time_ns, bool spread, unsigned cols,
                            unsigned rows, struct backmux_snapshot *out, th_cursor *cursor) {
    const th_state *state = backmux_moves_state(&recording->moves, time_ns, spread, rows, cols);
    if (!state) return -1;
    if (!backmux_recording_snapshot(state, out)) return -1;
    *cursor = (th_cursor){0};
    (void)th_state_get_cursor(state, out->modes.alt_screen, cursor);
    out->cursor_row = cursor->row;
    out->cursor_col = cursor->column;
    out->modes.cursor_visible = cursor->visible != 0;
    return 0;
}

int backmux_recording_copy(const struct backmux_recording *recording, FILE *out) {
    if (recording->moves.play)
        return th_play_archive_fd(recording->moves.play, recording->reader, fileno(out)) == TH_OK ? 0 : -1;
    errno = recording->moves.unsupported ? EPROTONOSUPPORT : (recording->moves.error ? recording->moves.error : ENOENT);
    return -1;
}
