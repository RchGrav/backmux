/* Export a recording as one HTML page: the screens from <id>.th5, and the
 * archive's lines for the moments it holds as lines of text. libth writes
 * the page and the player in it (crates/libth/src/rec/html.rs,
 * crates/libth/web). */
#include "backmux/config.h"
#include "backmux/recording.h"
#include "th_rec.h"

/* A percentage from libth, as the line the Record Manager's bar reads
 * (mux_export.c): three digits and a newline. */
static void report(void *sink, unsigned percent) {
    fprintf(sink, "%03u\n", percent);
    fflush(sink);
}

int backmux_recording_export_html(struct backmux_recording *r, uint64_t start, uint64_t end, bool crt, uint16_t cols,
                                  FILE *out, FILE *sink) {
    if (!r->moves.play) {
        errno = ENOENT; /* the recording holds no screens */
        return -1;
    }
    /* The colors the terminal draws with, sharing the default background with
     * render.c so HTML and MP4 exports share the same screen background. */
    struct backmux_screen *screen = backmux_screen_new(1, 1);
    if (!screen) return -1;
    uint8_t fg[3], bg[3], palette[256][3], theme[774];
    backmux_screen_palette(screen, fg, bg, palette);
    backmux_screen_free(screen);
    static const uint8_t default_bg[3] = {BACKMUX_THEME_BG_R, BACKMUX_THEME_BG_G, BACKMUX_THEME_BG_B};
    memcpy(theme, fg, sizeof(fg));
    memcpy(theme + sizeof(fg), default_bg, sizeof(default_bg));
    memcpy(theme + sizeof(fg) + sizeof(bg), palette, sizeof(palette));
    if (sink) {
        fputs("000\n", sink);
        fflush(sink);
    }
    /* The chunks are copied as they were compressed; reading the lines of
     * text and compressing them is the long part, and libth reports it. */
    if (fflush(out) != 0 ||
        th_play_export_html_fd(r->moves.play, r->reader, fileno(out), "Backmux recording", theme, start, end, -1, crt,
                               cols, sink ? report : NULL, sink) != TH_OK) {
        errno = EIO;
        return -1;
    }
    if (sink) {
        fputs("100\n", sink);
        fflush(sink);
    }
    return 0;
}
