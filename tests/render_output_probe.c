/* Recorder-free replay of the live pane and cursor path. See docs/fluitty/performance.md.
 * stdout is the raw terminal stream for byte-for-byte comparison, not a log. */
#include "backmux/config.h"
#include "backmux/screen.h"
#include "../src/console/overlay.h"

static int emit_frame(struct backmux_screen *s, struct compositor *comp, bool reference) {
    struct backmux_snapshot frame;
    struct comp_want want = {0};
    comp_begin(comp, NULL);
    if (backmux_screen_snapshot(s, &frame)) return -1;
    comp_blit(comp, &frame, 1, 0, frame.rows, frame.cols);
    backmux_snapshot_free(&frame);
    if (reference) {
        if (backmux_screen_snapshot(s, &frame)) return -1;
        want.cursor_row = frame.cursor_row;
        want.cursor_col = frame.cursor_col;
        want.cursor_visible = frame.modes.cursor_visible;
        backmux_snapshot_free(&frame);
    } else if (!backmux_screen_display_cursor(s, &want.cursor_row, &want.cursor_col, &want.cursor_visible)) {
        return -1;
    }
    want.cursor_row++;
    want.cursor_style = backmux_screen_cursor_style(s);
    char *buf = NULL;
    size_t len = 0, cap = 0;
    int status = comp_flush(comp, &want, &buf, &len, &cap);
    if (status == 0 && len && fwrite(buf, 1, len, stdout) != len) status = -1;
    free(buf);
    return status;
}

int main(int argc, char **argv) {
    bool reference = argc == 2 && !strcmp(argv[1], "reference");
    if (!reference && (argc != 2 || strcmp(argv[1], "candidate"))) return 2;
    struct backmux_screen *s = backmux_screen_new(68, 252);
    struct compositor *comp = comp_new();
    if (!s || !comp || comp_set_size(comp, 70, 252)) return 1;

    for (int i = 0; i < 600; i++) {
        char line[200];
        int n = snprintf(line, sizeof(line), "%d ", i);
        for (int k = 0; k < 18; k++, n += 10) memcpy(line + n, "abcdef0123", 10);
        memcpy(line + n, "\r\n", 2);
        backmux_screen_feed(s, line, (size_t)n + 2);
        if (emit_frame(s, comp, reference)) return 1;
    }
    const char *edits[] = {
        "\033[38;5;45m中e\xcc\x81\033[0m", "\033[?2026h\033[?25l\033[2J\033[Hhidden",
        "\033[?2026l", "\033[?1049h\033[?25h\033[H\033[48;2;2;3;4mALT", "\033[?1049l"
    };
    for (size_t i = 0; i < sizeof(edits) / sizeof(edits[0]); i++) {
        backmux_screen_feed(s, edits[i], strlen(edits[i]));
        if (emit_frame(s, comp, reference)) return 1;
    }
    backmux_screen_free(s);
    comp_free(comp);
    return fflush(stdout) ? 1 : 0;
}
