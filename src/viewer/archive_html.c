#include "backmux/config.h"
#include "backmux/recording.h"

extern const unsigned char backmux_web_decoder[], backmux_web_markup[], backmux_web_player[], backmux_web_license[];
extern const size_t backmux_web_decoder_size, backmux_web_markup_size, backmux_web_player_size, backmux_web_license_size;

struct export_progress {
    FILE *sink;
    uint64_t start, end;
    unsigned previous;
};

static void progress_percent(struct export_progress *progress, unsigned percent) {
    if (!progress->sink || percent <= progress->previous) return;
    fprintf(progress->sink, "%03u\n", percent);
    fflush(progress->sink);
    progress->previous = percent;
}

static void archive_progress(void *context, uint64_t at) {
    struct export_progress *progress = context;
    if (at < progress->start) return;
    unsigned percent = at >= progress->end ? 90 :
        (unsigned)(90.0L * (at - progress->start) / (progress->end - progress->start));
    progress_percent(progress, percent);
}

static bool base64(FILE *out, const unsigned char *p, size_t len) {
    static const char alphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    char encoded[4096] = {0};
    while (len) {
        size_t pos = 0;
        for (; len && pos < sizeof(encoded); pos += 4) {
            uint32_t bits = (uint32_t)p[0] << 16;
            if (len > 1) bits |= (uint32_t)p[1] << 8;
            if (len > 2) bits |= p[2];
            encoded[pos] = alphabet[bits >> 18];
            encoded[pos + 1] = alphabet[(bits >> 12) & 63];
            encoded[pos + 2] = len > 1 ? alphabet[(bits >> 6) & 63] : '=';
            encoded[pos + 3] = len > 2 ? alphabet[bits & 63] : '=';
            size_t n = len < 3 ? len : 3;
            p += n;
            len -= n;
        }
        if (fwrite(encoded, 1, pos, out) != pos) return false;
    }
    return true;
}

static bool data_block(FILE *out, const char *name, const unsigned char *bytes, size_t len) {
    return fprintf(out, "<script type=\"application/octet-stream\" %s=\"%zu\">", name, len) >= 0 &&
        base64(out, bytes, len) && fputs("</script>\n", out) >= 0;
}

static bool html_head(FILE *out) {
    struct backmux_screen *screen = backmux_screen_new(1, 1);
    if (!screen) return false;
    uint8_t fg[3], bg[3], palette[256][3], theme[774];
    backmux_screen_palette(screen, fg, bg, palette);
    backmux_screen_free(screen);
    memcpy(theme, fg, sizeof(fg));
    memcpy(theme + sizeof(fg), bg, sizeof(bg));
    memcpy(theme + sizeof(fg) + sizeof(bg), palette, sizeof(palette));
    return fputs("<!doctype html>\n<html lang=\"en\"><meta charset=\"utf-8\">"
                 "<meta name=\"viewport\" content=\"width=device-width\">\n"
                 "<title>Backmux recording</title>\n<body data-backmux-standalone>\n"
                 "<!-- CUT HERE: BEGIN BACKMUX RECORDING -->\n", out) >= 0 &&
        fwrite(backmux_web_markup, 1, backmux_web_markup_size, out) == backmux_web_markup_size &&
        data_block(out, "data-palette", theme, sizeof(theme)) &&
        data_block(out, "data-decoder", backmux_web_decoder, backmux_web_decoder_size);
}

static bool html_archive(FILE *out, FILE *archive, struct export_progress *progress) {
    struct stat st;
    if (fstat(fileno(archive), &st) != 0 || st.st_size <= 0) return false;
    /* A multiple of three keeps each base64 block independent. */
    unsigned char bytes[49152];
    for (off_t pos = 0; pos < st.st_size;) {
        off_t left = st.st_size - pos;
        size_t len = left < (off_t)sizeof(bytes) ? (size_t)left : sizeof(bytes);
        if (fread(bytes, 1, len, archive) != len || !data_block(out, "data-archive-block", bytes, len))
            return false;
        pos += (off_t)len;
        progress_percent(progress, 90 + (unsigned)(9.0L * pos / st.st_size));
    }
    return true;
}

int backmux_recording_export_html(struct backmux_recording *r, uint64_t start, uint64_t end, FILE *out, FILE *sink) {
    FILE *archive = tmpfile();
    if (!archive) return -1;
    int fd = dup(fileno(archive));
    struct export_progress progress = {.sink = sink, .start = start, .end = end};
    bool saved = fd >= 0;
    if (saved && th_reader_export_range(r->reader, fd, start, end, archive_progress, &progress) != TH_OK) {
        saved = false;
        errno = EIO;
    }
    if (saved) saved = fseek(archive, 0, SEEK_SET) == 0 && html_head(out) && html_archive(out, archive, &progress) &&
        fputs("<script>\n", out) >= 0 &&
        fwrite(backmux_web_player, 1, backmux_web_player_size, out) == backmux_web_player_size &&
        fputs("</script>\n<!-- Offline decoder includes ruzstd (MIT).\n", out) >= 0 &&
        fwrite(backmux_web_license, 1, backmux_web_license_size, out) == backmux_web_license_size &&
        fputs("-->\n</section>\n<!-- CUT HERE: END BACKMUX RECORDING -->\n</body></html>\n", out) >= 0;
    int error = errno;
    if (fclose(archive) != 0 && saved) return -1;
    errno = error;
    return saved ? 0 : -1;
}
