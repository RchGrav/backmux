/* The screens of a recording. The archive NAME.thst says which moments are
 * a screen and which are lines of text; the screens themselves are terminal
 * moves in NAME.th5 (libth Formats 5 and 6, th_rec.h). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/recording.h"
#include "th_rec.h"

void backmux_moves_open(struct backmux_moves *moves, const char *archive_path) {
    char path[BACKMUX_PATH_MAX];
    size_t len = strlen(archive_path);
    *moves = (struct backmux_moves){0};
    if (len < 6 || strcmp(archive_path + len - 5, ".thst") != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s.th5", (int)(len - 5), archive_path) != 0)
        return;
    if (th_play_open(path, &moves->play) != TH_OK) moves->play = NULL;
}

void backmux_moves_open_io(struct backmux_moves *moves, const struct backmux_recording_io *io) {
    th_play_io calls = {io->ctx, io->size, io->read_at};
    *moves = (struct backmux_moves){0};
    if (th_play_open_io(&calls, &moves->play) != TH_OK) moves->play = NULL;
}

void backmux_moves_close(struct backmux_moves *moves) {
    if (moves->play) th_play_close(moves->play);
    if (moves->state) th_state_destroy(moves->state);
    if (moves->history) th_state_destroy(moves->history);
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

const th_state *backmux_moves_state(struct backmux_moves *moves, uint64_t time_ns, bool spread) {
    if (!moves->play) return NULL;
    if (!moves->state && th_state_create(&moves->state, 1, 1) != TH_OK) return NULL;
    if (th_play_seek(moves->play, time_ns, spread) != TH_OK || th_play_fill_state(moves->play, moves->state) != TH_OK)
        return NULL;
    if (spread || time_ns != moves->selected_ns) moves->scroll_up = 0;
    if (!moves->scroll_up) return moves->state;
    th_play_screen screen;
    if (!moves->history && th_state_create(&moves->history, 1, 1) != TH_OK) return NULL;
    if (th_play_get_screen(moves->play, &screen) != TH_OK ||
        th_play_scrollback_at(moves->play, time_ns) != TH_OK ||
        th_play_scrollback_view(moves->play, moves->scroll_up, screen.rows, screen.cols, moves->history) != TH_OK)
        return NULL;
    return moves->history;
}

bool backmux_moves_wheel(struct backmux_moves *moves, th_reader *reader, uint64_t position, bool up) {
    th_seek_result where;
    uint64_t at, count;
    if (!moves->play || !reader || th_seek_time(reader, position, &where) != TH_OK ||
        where.representation != TH_REPR_SPATIAL ||
        th_reader_beat_time(reader, where.selected_time_ns, &at) != TH_OK ||
        th_play_scrollback_at(moves->play, at) != TH_OK ||
        th_play_scrollback_count(moves->play, &count) != TH_OK) return false;
    uint64_t old = at == moves->selected_ns ? moves->scroll_up : 0;
    uint64_t next = up ? old + 3 : (old > 3 ? old - 3 : 0);
    if (next > count) next = count;
    if (next == old) return false;
    moves->selected_ns = at;
    moves->scroll_up = next;
    return true;
}
