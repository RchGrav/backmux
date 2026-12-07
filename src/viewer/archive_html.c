/* Export a recording as one HTML page: the screens from <id>.th5, and the
 * archive's lines for the moments it holds as lines of text. libth writes
 * the page and the player in it (crates/libth/src/rec/html.rs,
 * crates/libth/web). */
#include "backmux/config.h"
#include "backmux/recording.h"
#include "th_rec.h"

int backmux_recording_export_html(struct backmux_recording *r, uint64_t start, uint64_t end, FILE *out, FILE *sink) {
    if (!r->moves.play) {
        errno = ENOENT; /* the recording holds no screens */
        return -1;
    }
    /* The colours the terminal draws with: the page uses the same. */
    struct backmux_screen *screen = backmux_screen_new(1, 1);
    if (!screen) return -1;
    uint8_t fg[3], bg[3], palette[256][3], theme[774];
    backmux_screen_palette(screen, fg, bg, palette);
    backmux_screen_free(screen);
    memcpy(theme, fg, sizeof(fg));
    memcpy(theme + sizeof(fg), bg, sizeof(bg));
    memcpy(theme + sizeof(fg) + sizeof(bg), palette, sizeof(palette));
    if (sink) {
        fputs("000\n", sink);
        fflush(sink);
    }
    /* Each four-minute chunk is compressed already, once, when it closed:
     * the export copies the chunks, so it has no long step to report. */
    if (fflush(out) != 0 ||
        th_play_export_html_fd(r->moves.play, r->reader, fileno(out), "Backmux recording", theme, start, end, -1) !=
            TH_OK) {
        errno = EIO;
        return -1;
    }
    if (sink) {
        fputs("050\n100\n", sink);
        fflush(sink);
    }
    return 0;
}
