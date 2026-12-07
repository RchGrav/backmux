#pragma once
#include "backmux/screen.h"
#include "th.h"

/* The screens of a recording: the terminal moves in NAME.th5, beside the
 * archive NAME.thst (src/viewer/archive_moves.c). */
struct backmux_moves {
    struct th_play *play; /* NULL: the recording holds no screens */
    th_state *state;      /* the screen of the last moment asked for */
};
void backmux_moves_open(struct backmux_moves *moves, const char *archive_path);
void backmux_moves_close(struct backmux_moves *moves);
/* Reads the file again: a recording still being made has grown. */
void backmux_moves_refresh(struct backmux_moves *moves);
/* The screen at a moment, or NULL. Good until the next call on `moves`.
 * spread: of the moment's beat, the moves the moment has reached, as a
 * playing player shows them; false: all of the beat's (th_play_seek). */
const th_state *backmux_moves_state(struct backmux_moves *moves, uint64_t time_ns, bool spread);

struct backmux_recording {
    int fd;
    th_reader *reader;
    th_state *layout;
    struct backmux_moves moves;
};

int backmux_recording_open(struct backmux_recording *recording, const char *path);
void backmux_recording_close(struct backmux_recording *recording);
/* The frame a player shows at the playhead `time_ns`, on libth's beat
 * schedule (th_reader_beat_time). spread: playing, each beat's changes are
 * shown across the beat in the order they were made; false: paused, all
 * of the beat's. */
int backmux_recording_frame(struct backmux_recording *recording, uint64_t time_ns, bool spread, unsigned cols,
                            unsigned rows, struct backmux_snapshot *out, th_cursor *cursor);
bool backmux_recording_snapshot(const th_state *state, struct backmux_snapshot *out);
int backmux_recording_copy(const struct backmux_recording *recording, FILE *out);
int backmux_recording_export_html(struct backmux_recording *recording, uint64_t start, uint64_t end, FILE *out, FILE *progress);
int backmux_recording_export_video(struct backmux_recording *recording, uint64_t start, uint64_t end, const char *path, FILE *progress);
