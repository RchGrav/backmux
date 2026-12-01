/* Copy logical glyph ranges so reflow does not insert line breaks. */
#include "mux.h"

#define MUX_COPY_LIMIT (1024u * 1024u)

bool mux_copy_before(struct mux_copy_point a, struct mux_copy_point b) {
    return a.line < b.line || (a.line == b.line && a.glyph < b.glyph);
}

static bool append(struct mux_copy_buffer *b, const char *text, size_t len) {
    if (len > MUX_COPY_LIMIT - b->len) return false;
    if (b->len + len > b->cap) {
        size_t cap = b->cap ? b->cap : 4096;
        while (cap < b->len + len) cap *= 2;
        char *data = realloc(b->data, cap);
        if (!data) return false;
        b->data = data;
        b->cap = cap;
    }
    if (len) memcpy(b->data + b->len, text, len);
    b->len += len;
    return true;
}

static bool copy_range(struct mux_copy_buffer *b, th_reader *reader,
                       struct mux_copy_point first, struct mux_copy_point last) {
    for (uint64_t id = first.line;; id++) {
        th_line_info line;
        if (th_get_line_version(reader, id, TH_NO_TIME, &line) != TH_OK) return false;
        uint64_t at = id == first.line ? first.glyph : 0;
        uint64_t end = id == last.line && last.glyph < line.glyph_count ? last.glyph + 1 : line.glyph_count;
        while (at < end) {
            th_glyph glyphs[128];
            size_t count = (size_t)((end - at) < 128 ? end - at : 128);
            if (th_read_line_glyphs(reader, id, line.version, at, count, glyphs, &count) != TH_OK || !count)
                return false;
            for (size_t i = 0; i < count; i++)
                if (!append(b, glyphs[i].utf8, glyphs[i].utf8_len)) return false;
            at += count;
        }
        if (id == last.line) {
            while (at < line.glyph_count) {
                th_glyph glyph;
                size_t count = 0;
                if (th_read_line_glyphs(reader, id, line.version, at++, 1, &glyph, &count) != TH_OK || !count)
                    return false;
                if (glyph.display_width) break;
                if (!append(b, glyph.utf8, glyph.utf8_len)) return false;
            }
            return true;
        }
        if (!append(b, "\n", 1)) return false;
    }
}

bool mux_copy_selection(struct mux *m, th_reader *reader, struct mux_copy_point a, struct mux_copy_point b) {
    if (mux_copy_before(b, a)) {
        struct mux_copy_point tmp = a;
        a = b;
        b = tmp;
    }
    struct mux_copy_buffer next = {0};
    if (!a.line || !copy_range(&next, reader, a, b)) {
        free(next.data);
        mux_notice(m, "Cannot copy selection. The copy buffer holds up to 1 MiB.");
        return false;
    }
    free(m->clipboard.data);
    m->clipboard = next;
    mux_notice(m, "Copied %zu bytes", next.len);
    return true;
}

void mux_paste(struct mux *m) {
    struct pane *p = m->active;
    if (!p || p->ended) return;
    if (!m->clipboard.len) {
        mux_notice(m, "Copy buffer is empty");
        return;
    }
    struct backmux_screen_modes modes;
    backmux_screen_modes(p->scr, &modes);
    size_t len = m->clipboard.len;
    const char *text = m->clipboard.data;
    char *wrapped = NULL;
    if (modes.bracketed_paste) {
        wrapped = malloc(len + 12);
        if (!wrapped) {
            mux_notice(m, "Cannot prepare paste for %s.", p->name);
            return;
        }
        memcpy(wrapped, "\x1b[200~", 6);
        memcpy(wrapped + 6, text, len);
        memcpy(wrapped + 6 + len, "\x1b[201~", 6);
        text = wrapped;
        len += 12;
    }
    int rc = mux_pane_send(p, text, len);
    free(wrapped);
    if (rc == 0) {
        mux_play_leave(m);
        mux_scroll_leave(m);
    } else mux_notice(m, "Cannot queue paste for %s.", p->name);
}
