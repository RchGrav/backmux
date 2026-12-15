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

int backmux_recording_export_html(struct backmux_recording *r, uint64_t start, uint64_t end,
                                  const struct backmux_html_export_opts *opts, FILE *out, FILE *sink) {
    if (!r->moves.play || !opts) {
        errno = !opts ? EINVAL : ENOENT; /* the recording holds no screens */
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
    if (sink && opts->chapter_count <= 1) {
        fputs("000\n", sink);
        fflush(sink);
    }
    th_html_export_opts th_opts = {
        .initial_speed = opts->initial_speed,
        .initial_font = opts->initial_font,
        .cols = opts->cols,
        .controls = opts->controls,
        .crt = opts->crt,
        .autoplay = opts->autoplay,
        .loop = opts->loop,
        .agent_harness = opts->agent_harness,
        .mouse_reporting = opts->mouse_reporting,
        .crt_profile = opts->crt_profile,
        .crt_params_json = opts->crt_params_json,
        .control_visibility = opts->control_visibility,
        .presentation_json = opts->presentation_json,
        .aspect_ratio = opts->aspect_ratio,
        .no_filter = opts->no_filter,
    };
    /* The chunks are copied as they were compressed; reading the lines of
     * text and compressing them is the long part, and libth reports it. */
    if (fflush(out) != 0 ||
        th_play_export_chapter_fd(r->moves.play, r->reader, fileno(out), "Backmux recording", theme, start, end, -1,
                                    &th_opts, opts->views, sink && opts->chapter_count <= 1 ? report : NULL, sink, opts->chapter_index,
                                    opts->chapter_count ? opts->chapter_count : 1, opts->chapter_name) != TH_OK) {
        errno = EIO;
        return -1;
    }
    if (sink && opts->chapter_count <= 1) {
        fputs("100\n", sink);
        fflush(sink);
    }
    return 0;
}
