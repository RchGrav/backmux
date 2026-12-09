/* console/mux_url.c - Ctrl-click on a web address in a pane opens it in the
 * person's browser (platform/open_url.c): an OSC 8 link's address, else an
 * address in the screen's text, read from the clicked row and the rows it
 * wraps into or from, so an address longer than the pane is whole. Only
 * http and https addresses. */
#include "mux.h"

#define LINE_MAX_CELLS 16384

static bool url_char(int c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') ||
           (c && strchr("-._~:/?#[]@!$&'()*+,;=%", c));
}

/* Where an address that starts at line[at] ends: trailing punctuation that
 * ends a sentence, and a closing bracket with no opening one, are not part
 * of it. */
static size_t url_end(const char *line, size_t len, size_t at) {
    size_t end = at;
    while (end < len && url_char((unsigned char)line[end])) end++;
    for (;;) {
        char last = end > at ? line[end - 1] : 0;
        if (last && strchr(".,;:!?'", last)) {
            end--;
            continue;
        }
        if (last == ')' || last == ']') {
            int open = 0;
            for (size_t i = at; i < end; i++) open += line[i] == (last == ')' ? '(' : '[') ? 1 : line[i] == last ? -1 : 0;
            if (open < 0) {
                end--;
                continue;
            }
        }
        return end;
    }
}

bool mux_url_at(const struct pane *p, int row, int col, char *out, size_t n) {
    struct backmux_snapshot snap;
    if (n == 0 || backmux_screen_snapshot(p->scr, &snap) != 0) return false;
    bool found = false;
    char *line = NULL;
    if (row < 0 || col < 0 || row >= snap.rows || col >= snap.cols) goto out;
    /* an OSC 8 link: the address the program gave, whatever its text */
    const char *linked = backmux_screen_link(p->scr, snap.cells[(size_t)row * snap.cols + col].link);
    if (linked) {
        if (strlen(linked) < n && backmux_url_openable(linked)) {
            snprintf(out, n, "%s", linked);
            found = true;
        }
        goto out;
    }
    int first = row, last = row;
    while (first > 0 && backmux_screen_row_continues(p->scr, first)) first--;
    while (last + 1 < snap.rows && backmux_screen_row_continues(p->scr, last + 1)) last++;
    size_t cells = (size_t)(last - first + 1) * snap.cols;
    if (cells > LINE_MAX_CELLS || !(line = malloc(cells + 1))) goto out;
    /* one byte a character: ASCII as it is, anything else ends an address */
    size_t len = 0, hit = SIZE_MAX;
    for (int r = first; r <= last; r++)
        for (int c = 0; c < snap.cols; c++) {
            const struct backmux_cell *cell = &snap.cells[(size_t)r * snap.cols + c];
            if (r == row && (c == col || (c == col - 1 && cell->width == 2))) hit = len;
            if (!cell->width) continue;
            line[len++] = !cell->ch ? ' ' : cell->ch < 0x80 && !cell->marks ? (char)cell->ch : '\x01';
        }
    line[len] = '\0';
    for (char *s = line; hit != SIZE_MAX && (s = strstr(s, "http")) != NULL; s++) {
        size_t at = (size_t)(s - line);
        if (strncmp(s, "https://", 8) != 0 && strncmp(s, "http://", 7) != 0) continue;
        if (at > 0 && url_char((unsigned char)line[at - 1]) && line[at - 1] != '(' && line[at - 1] != '[') continue;
        size_t end = url_end(line, len, at);
        if (hit < at || hit >= end) continue;
        if (end - at < n) {
            memcpy(out, s, end - at);
            out[end - at] = '\0';
            found = backmux_url_openable(out);
        }
        break;
    }
out:
    free(line);
    backmux_snapshot_free(&snap);
    return found;
}

bool mux_open_link(struct mux *m, struct pane *p, int row, int col) {
    char url[8193];
    if (!mux_url_at(p, row, col, url, sizeof(url))) return false;
    if (backmux_open_url(url) != 0)
        mux_notice(m, "cannot open the link: %s", errno == ENOENT ? "no browser opener found" : strerror(errno));
    else
        mux_notice(m, "opened %.60s%s", url, strlen(url) > 60 ? "..." : "");
    return true;
}
