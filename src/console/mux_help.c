/* console/mux_help.c - the keys panel (prefix ?): the prefix's keys, or the
 * active mode's, framed. */
#include "mux.h"
#include "backmux/help_text.h"

/* Keyboard help: the keys after the prefix, or the active mode's, in a
 * framed panel - sections in two columns when the terminal is wide enough. */
struct help_line {
    const char *key, *what; /* key NULL: a section heading (what) */
};
/* The keys come from the help pages src/cli/help/keys/ (prefix.txt, and
 * one per mode): the same text backmux help keys prints, so the panel and
 * the page cannot disagree. A line at the margin is a section; an indented
 * one is a key, then two or more spaces, then what it does. The ] and
 * Ctrl-Space entries stand for the detach key and the prefix, and show the
 * configured ones. Entries are grouped by what they do and worded as a verb
 * and its object, so a key is found by the action wanted; a mode has its own. */
#define KEYS_MAX 48
static struct help_line g_keys[KEYS_MAX];
static char g_text[KEYS_MAX][2][48];

static int load_keys(const char *page, const char *pk, const char *dk) {
    static const char default_prefix[] = "Ctrl-Space";
    const char *const *l = backmux_help_lines(page);
    int n = 0;
    for (; l && *l && n < KEYS_MAX; l++) {
        size_t len = strcspn(*l, "\n");
        if (len == 0) continue;
        if ((*l)[0] != ' ') {
            snprintf(g_text[n][1], sizeof(g_text[n][1]), "%.*s", (int)len, *l);
            g_keys[n] = (struct help_line){NULL, g_text[n][1]};
            n++;
            continue;
        }
        const char *k = *l + strspn(*l, " "), *gap = strstr(k, "  ");
        if (!gap || gap >= *l + len) continue;
        const char *w = gap + strspn(gap, " ");
        snprintf(g_text[n][0], sizeof(g_text[n][0]), "%.*s", (int)(gap - k), k);
        snprintf(g_text[n][1], sizeof(g_text[n][1]), "%.*s", (int)(*l + len - w), w);
        if (!strcmp(g_text[n][0], "]")) snprintf(g_text[n][0], sizeof(g_text[n][0]), "%s", dk);
        else if (!strcmp(g_text[n][0], default_prefix)) {
            snprintf(g_text[n][0], sizeof(g_text[n][0]), "%s", pk);
            const char *repeat = strstr(w, default_prefix);
            if (repeat) {
                const char *after = repeat + strlen(default_prefix);
                snprintf(g_text[n][1], sizeof(g_text[n][1]), "%.*s%s%.*s", (int)(repeat - w), w, pk,
                         (int)(*l + len - after), after);
            }
        }
        g_keys[n] = (struct help_line){g_text[n][0], g_text[n][1]};
        n++;
    }
    return n;
}

static void draw_help_lines(struct mux *m, const struct help_line *l, int n, int y, int x, int w, int keyw, int last) {
    for (int i = 0; i < n && y <= last; i++) { /* never past the frame: a short terminal shows what fits */
        if (!l[i].key) {
            if (i > 0) y++; /* a blank line before each section but the first */
            if (y > last) break;
            mux_put(m, y++, x, w, l[i].what, &ST_HEAD);
            continue;
        }
        mux_put(m, y, x, keyw, l[i].key, &ST_KEY);
        mux_put(m, y++, x + keyw, w - keyw, l[i].what, &ST_BOX);
    }
}

struct help_column {
    int key_width, width, height;
};

static struct help_column measure_column(const struct help_line *l, int n) {
    int keys = 0, labels = 0, headings = 0, height = 0;
    for (int i = 0; i < n; i++) {
        int text = (int)strlen(l[i].what);
        if (l[i].key) {
            int key = (int)strlen(l[i].key);
            if (key > keys) keys = key;
            if (text > labels) labels = text;
        } else if (text > headings) {
            headings = text;
        }
        height += !l[i].key && i > 0 ? 2 : 1;
    }
    int width = keys + 1 + labels;
    return (struct help_column){keys + 1, width > headings ? width : headings, height};
}

void mux_draw_help(struct mux *m) {
    char pk[16], dk[16];
    mux_key_label(m->prefix, pk);
    mux_key_label(m->detach_key, dk);
    const char *page = m->mode == MODE_NAV            ? "keys/navigate"
                       : m->mode == MODE_TAB          ? "keys/window"
                       : m->mode == MODE_RESIZE       ? "keys/resize"
                       : mux_play_on(m, m->active)    ? "keys/playback"
                       : mux_scroll_on(m, m->active)  ? "keys/scrollback"
                                                      : "keys/prefix";
    int n = load_keys(page, pk, dk);
    const struct help_line *l = g_keys;
    if (n == 0) return;
    char title[64];
    if (m->mode == MODE_NONE && !mux_play_on(m, m->active) && !mux_scroll_on(m, m->active))
        snprintf(title, sizeof(title), "Keys after %s", pk);
    else if (!l[0].key) { /* a mode: its name is the title, not a heading too */
        snprintf(title, sizeof(title), "%s", l[0].what);
        l++, n--;
    } else snprintf(title, sizeof(title), "Keys");
    struct help_column left = measure_column(l, n), right = {0};
    int split = n;
    if (left.height + 4 > m->arows - 2) {
        int best = INT_MAX;
        for (int i = 1; i < n; i++) {
            if (l[i].key) continue;
            struct help_column a = measure_column(l, i), b = measure_column(l + i, n - i);
            int imbalance = abs(a.height - b.height);
            if (a.width + b.width + 6 <= m->tcols && imbalance < best) {
                left = a;
                right = b;
                split = i;
                best = imbalance;
            }
        }
    }
    int inner_h = left.height > right.height ? left.height : right.height;
    int w = left.width + 4, h = inner_h + 4;
    if (split < n) w += right.width + 2;
    if (w > m->tcols) w = m->tcols;
    if (h > m->arows) h = m->arows;
    if (w < 20 || h < 5) return;
    if (left.width > w - 4) {
        left.width = w - 4;
        if (left.key_width > left.width / 2) left.key_width = left.width / 2;
    }
    int x = (m->tcols - w) / 2, y = (m->arows - h) / 2, last = y + h - 3;
    mux_draw_frame(m, y, x, h, w, title, m->mode == MODE_NONE ? "any key closes  \xc2\xb7  in a mode, ? lists its keys" : "? or Esc closes");
    draw_help_lines(m, l, split, y + 2, x + 2, left.width, left.key_width, last);
    if (split < n) draw_help_lines(m, l + split, n - split, y + 2, x + left.width + 4, right.width, right.key_width, last);
}
