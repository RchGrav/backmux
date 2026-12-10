#pragma once
#include "backmux/screen.h"
#include "th.h"

/* A recording read through calls in place of its files: one on a linked
 * machine (console/link_files.h). File BACKMUX_RECORDING_TH5 is NAME.th5,
 * _CLOSING NAME.th5.closing and _TAIL NAME.th5.tail (th_play_io's numbers),
 * and _THST NAME.thst. size: 0 with the file's size, or -1 when it is not
 * there; read_at: 0 with all len bytes at offset, or -1. */
enum { BACKMUX_RECORDING_TH5, BACKMUX_RECORDING_CLOSING, BACKMUX_RECORDING_TAIL, BACKMUX_RECORDING_THST };
struct backmux_recording_io {
    void *ctx;
    int (*size)(void *ctx, int file, uint64_t *size_out);
    int (*read_at)(void *ctx, int file, uint64_t offset, void *data, size_t len);
};
/* The archive read through io, which must outlive the reader
 * (src/viewer/archive.c). */
th_reader *backmux_archive_open_io(const struct backmux_recording_io *io);

/* The screens of a recording: the terminal moves in NAME.th5, beside the
 * archive NAME.thst (src/viewer/archive_moves.c), or read through io. */
struct backmux_moves {
    struct th_play *play; /* NULL: the recording holds no screens */
    th_state *state;      /* the screen of the last moment asked for */
};
void backmux_moves_open(struct backmux_moves *moves, const char *archive_path);
void backmux_moves_open_io(struct backmux_moves *moves, const struct backmux_recording_io *io);
void backmux_moves_close(struct backmux_moves *moves);
/* Reads the file again: a recording still being made has grown. */
void backmux_moves_refresh(struct backmux_moves *moves);
/* The screen at a moment, or NULL. Good until the next call on `moves`.
 * spread: of the moment's beat, the moves the moment has reached, as a
 * playing player shows them; false: all of the beat's (th_play_seek). */
const th_state *backmux_moves_state(struct backmux_moves *moves, uint64_t time_ns, bool spread);

struct backmux_recording {
    int fd;                         /* the archive; -1 when read through io */
    struct backmux_recording_io io; /* when fd is -1 */
    th_reader *reader;
    th_state *layout;
    struct backmux_moves moves;
};

int backmux_recording_open(struct backmux_recording *recording, const char *path);
int backmux_recording_open_io(struct backmux_recording *recording, const struct backmux_recording_io *io);
void backmux_recording_close(struct backmux_recording *recording);
/* The frame a player shows at the playhead `time_ns`, on libth's beat
 * schedule (th_reader_beat_time). spread: playing, each beat's changes are
 * shown across the beat in the order they were made; false: paused, all
 * of the beat's. */
int backmux_recording_frame(struct backmux_recording *recording, uint64_t time_ns, bool spread, unsigned cols,
                            unsigned rows, struct backmux_snapshot *out, th_cursor *cursor);
bool backmux_recording_snapshot(const th_state *state, struct backmux_snapshot *out);
int backmux_recording_copy(const struct backmux_recording *recording, FILE *out);
int backmux_recording_export_html(struct backmux_recording *recording, uint64_t start, uint64_t end, bool crt,
                                  uint16_t cols, FILE *out, FILE *progress);
int backmux_recording_export_video(struct backmux_recording *recording, uint64_t start, uint64_t end, bool crt,
                                   const char *path, FILE *progress);
