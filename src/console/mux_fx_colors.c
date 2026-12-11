/* console/mux_fx_colors.c - the terminal's default colors, for the effects.
 *
 * Effects light and shade cells in the terminal's default colors, so they
 * need to know them. backmux asks the terminal (OSC 10 and 11) and takes
 * the answer from its input. A terminal that does not answer, such as
 * Windows Terminal before 1.22, leaves a guess: black, or the background
 * fx-bg names. A guess is enough for effects that fade back to the
 * background; looks that only shade it, such as the storm's clouds, wait
 * for a color that is known (fx.h). */
#include "mux.h"
#include "mux_fx.h"
#include <stdlib.h>
#include <string.h>

/* "rrggbb" or "#rrggbb". */
static bool parse_hex(const char *s, uint8_t out[3]) {
    if (*s == '#') s++;
    if (strlen(s) != 6 || strspn(s, "0123456789abcdefABCDEF") != 6) return false;
    unsigned long v = strtoul(s, NULL, 16);
    out[0] = (uint8_t)(v >> 16), out[1] = (uint8_t)(v >> 8), out[2] = (uint8_t)v;
    return true;
}

void mux_fx_load_colors(struct mux_fx *f, const char *home) {
    char val[32];
    memcpy(f->term_fg, (uint8_t[3]){0xd8, 0xda, 0xdf}, 3); /* fx.c's, for a terminal that answers 11 and not 10 */
    f->term_bg_set = home && *home && backmux_settings_get(home, "fx-bg", val, sizeof(val)) == 0 && parse_hex(val, f->term_bg);
    if (f->term_bg_set) f->term_known = true;
    else if (!f->term_known) memset(f->term_bg, 0, 3); /* Why black: most terminals' default background is black or near it */
}

void mux_fx_give_colors(const struct mux_fx *f, struct fx *fx) {
    if (!f || !fx) return;
    if (f->term_known) fx_set_theme(fx, f->term_fg, f->term_bg);
    else fx_guess_theme(fx, f->term_fg, f->term_bg);
}

void mux_fx_ask_colors(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || f->term_asked || f->term_bg_set) return;
    f->term_asked = true;
    /* Why ST, not BEL: a terminal answers in the terminator it was asked in,
     * and a BEL in the answer would ring in a terminal that echoes it. */
    (void)backmux_write_all(STDOUT_FILENO, "\033]10;?\033\\\033]11;?\033\\", 16);
}

/* One color of an answer: "rgb:R/G/B", each 1 to 4 hex digits. */
static bool parse_rgb(const char *s, uint8_t out[3]) {
    if (strncmp(s, "rgb:", 4) != 0) return false;
    s += 4;
    for (int i = 0; i < 3; i++) {
        char *end;
        unsigned long v = strtoul(s, &end, 16);
        int digits = (int)(end - s);
        if (digits < 1 || digits > 4 || (i < 2 && *end != '/')) return false;
        unsigned long max = (1ul << (4 * digits)) - 1;
        out[i] = (uint8_t)((v * 255ul + max / 2) / max);
        s = end + 1;
    }
    return true;
}

bool mux_fx_on_osc(struct mux *m, const unsigned char *s, size_t n) {
    struct mux_fx *f = m->fx;
    char buf[64];
    if (!f || n < 6 || n >= sizeof(buf) || s[2] != '1' || (s[3] != '0' && s[3] != '1') || s[4] != ';') return false;
    size_t len = n - 5;
    while (len && (s[5 + len - 1] == 0x07 || s[5 + len - 1] == 0x1b || s[5 + len - 1] == '\\')) len--;
    memcpy(buf, s + 5, len);
    buf[len] = '\0';
    uint8_t rgb[3];
    if (!parse_rgb(buf, rgb)) return true; /* ours, but not a color: dropped all the same */
    if (s[3] == '0') {
        memcpy(f->term_fg, rgb, 3);
        return true;
    }
    if (f->term_bg_set) return true; /* fx-bg says otherwise, and it wins */
    memcpy(f->term_bg, rgb, 3);
    f->term_known = true;
    /* effects already running take them too: the attach effect starts before the answer comes */
    for (int i = 0; i < MUX_FX_SLOTS; i++) mux_fx_give_colors(f, f->panes[i].fx);
    mux_fx_give_colors(f, f->screen.fx);
    m->dirty = true;
    return true;
}
