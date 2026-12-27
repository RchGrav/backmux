/* Open Pinot v8 chunk directory beside the run index. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/recording.h"
#include "th_rec.h"

static int moves_errno(th_status status) {
    if (status == TH_ERR_UNSUPPORTED) return EPROTONOSUPPORT;
    if (status == TH_ERR_CORRUPT) return EILSEQ;
    if (status == TH_ERR_NOT_FOUND) return ENOENT;
    return EIO;
}

void backmux_moves_open(struct backmux_moves *moves, const char *archive_path) {
    char path[BACKMUX_PATH_MAX];
    size_t len = strlen(archive_path);
    *moves = (struct backmux_moves){0};
    if (len < 6 || strcmp(archive_path + len - 5, ".runs") != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s.pinot", (int)(len - 5), archive_path) != 0) {
        moves->error = EINVAL;
        return;
    }
    struct stat st;
    if (lstat(path, &st) != 0) {
        moves->error = errno;
        return;
    }
    th_status status = th_play_open(path, &moves->play);
    if (status != TH_OK) {
        moves->play = NULL;
        moves->unsupported = (status == TH_ERR_UNSUPPORTED);
        moves->error = moves_errno(status);
    }
}

void backmux_moves_open_io(struct backmux_moves *moves, const struct backmux_recording_io *io) {
    th_play_io calls = {io->ctx, io->size, io->read_at};
    *moves = (struct backmux_moves){0};
    uint64_t size;
    if (io->size(io->ctx, BACKMUX_RECORDING_PINOT, &size) != 0) {
        moves->error = ENOENT;
        return;
    }
    th_status status = th_play_open_chunks(&calls, size, &moves->play);
    if (status != TH_OK) {
        moves->play = NULL;
        moves->unsupported = (status == TH_ERR_UNSUPPORTED);
        moves->error = moves_errno(status);
    }
}

void backmux_moves_close(struct backmux_moves *moves) {
    if (moves->play) th_play_close(moves->play);
    if (moves->state) th_state_destroy(moves->state);
    *moves = (struct backmux_moves){0};
}

void backmux_moves_refresh(struct backmux_moves *moves) {
    if (moves->play && th_play_refresh(moves->play) != TH_OK) {
        th_play_close(moves->play);
        moves->play = NULL;
    }
}

uint64_t backmux_moves_end(struct backmux_moves *moves) {
    uint64_t start = 0, end = 0;
    if (!moves || !moves->play || th_play_range(moves->play, &start, &end) != TH_OK) return 0;
    return end;
}

const th_state *backmux_moves_state(struct backmux_moves *moves, uint64_t time_ns, bool spread, unsigned rows, unsigned cols) {
    if (!moves->play) return NULL;
    if (!moves->state && th_state_create(&moves->state, 1, 1) != TH_OK) return NULL;
    if (th_play_seek(moves->play, time_ns, spread) != TH_OK || th_play_fill_view(moves->play, moves->state, rows, cols) != TH_OK)
        return NULL;
    if (th_play_scrollbar(moves->play, &moves->history_rows, &moves->history_up) != TH_OK) return NULL;
    moves->spatial = true;
    return moves->state;
}

bool backmux_moves_wheel(struct backmux_moves *moves, th_reader *reader, int row, int col, bool up) {
    if (row < 0 || col < 0 || row > UINT16_MAX || col > UINT16_MAX)
        return false;
    bool changed = false;
    (void)reader;
    return moves->play && th_play_wheel(moves->play, (uint16_t)row, (uint16_t)col, up ? 3 : -3, &changed) == TH_OK && changed;
}
