#pragma once
#include "backmux/screen.h"
#include "th.h"

struct backmux_recording {
    int fd;
    th_reader *reader;
    th_state *layout;
};

int backmux_recording_open(struct backmux_recording *recording, const char *path);
void backmux_recording_close(struct backmux_recording *recording);
int backmux_recording_frame(struct backmux_recording *recording, uint64_t time_ns, unsigned cols, unsigned rows,
                         struct backmux_snapshot *out, th_cursor *cursor);
bool backmux_recording_snapshot(const th_state *state, struct backmux_snapshot *out);
int backmux_recording_copy(const struct backmux_recording *recording, FILE *out);
int backmux_recording_export_html(struct backmux_recording *recording, uint64_t start, uint64_t end, FILE *out, FILE *progress);
int backmux_recording_export_video(struct backmux_recording *recording, uint64_t start, uint64_t end, const char *path, FILE *progress);
