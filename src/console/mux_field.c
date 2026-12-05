/* console/mux_field.c - the keys and drawing of a line of text being typed
 * (mux_field.h). Why one editor: every field in the workspace moves and
 * deletes the same way, as a text field does in other programs. */
#include "mux_field.h"

static bool continuation(unsigned char b) {
    return (b & 0xc0) == 0x80;
}

static size_t prev_char(const char *t, size_t at) {
    if (at == 0) return 0;
    do at--; while (at > 0 && continuation((unsigned char)t[at]));
    return at;
}

static size_t next_char(const char *t, size_t len, size_t at) {
    if (at >= len) return len;
    do at++; while (at < len && continuation((unsigned char)t[at]));
    return at;
}

/* A word is letters, digits, and characters past ASCII; spaces and
 * punctuation (/ . - _) are between words, so a word step stops at each
 * part of a path. */
static bool word_byte(unsigned char b) {
    return isalnum(b) || b >= 0x80;
}

static size_t prev_word(const char *t, size_t at) {
    while (at > 0 && !word_byte((unsigned char)t[at - 1])) at--;
    while (at > 0 && word_byte((unsigned char)t[at - 1])) at--;
    return at;
}

static size_t next_word(const char *t, size_t len, size_t at) {
    while (at < len && !word_byte((unsigned char)t[at])) at++;
    while (at < len && word_byte((unsigned char)t[at])) at++;
    return at;
}

static bool is(const unsigned char *key, size_t n, const char *seq) {
    return n == strlen(seq) && !memcmp(key, seq, n);
}

/* The bytes of one UTF-8 character that starts with b. */
static size_t char_bytes(unsigned char b) {
    return b < 0x80 ? 1 : (b & 0xe0) == 0xc0 ? 2 : (b & 0xf0) == 0xe0 ? 3 : (b & 0xf8) == 0xf0 ? 4 : 1;
}

/* Text typed or pasted, put in at the cursor a character at a time.
 * Control bytes, bytes the field does not allow, and stray continuation
 * bytes are left out; a character that no longer fits ends it. */
static bool insert(char *text, size_t max, size_t *cur, const unsigned char *key, size_t n,
                   bool (*allowed)(unsigned char)) {
    size_t len = strlen(text), at = *cur;
    bool changed = false;
    for (size_t i = 0; i < n;) {
        size_t bytes = char_bytes(key[i]);
        if (bytes > n - i) bytes = n - i;
        bool ok = !continuation(key[i]);
        for (size_t k = i; k < i + bytes && ok; k++)
            ok = key[k] >= 0x20 && key[k] != 0x7f && (!allowed || allowed(key[k]));
        if (ok && len + bytes > max) break;
        if (ok) {
            memmove(text + at + bytes, text + at, len - at + 1);
            memcpy(text + at, key + i, bytes);
            at += bytes;
            len += bytes;
            changed = true;
        }
        i += bytes;
    }
    *cur = at;
    return changed;
}

enum field_result mux_field_key(char *text, size_t max, size_t *cur, const unsigned char *key, size_t n,
                                bool (*allowed)(unsigned char)) {
    size_t len = strlen(text), at = *cur > len ? len : *cur, from = at, to = at;
    *cur = at;
    if (!n) return FIELD_OTHER;
    if (key[0] >= 0x20 && key[0] != 0x7f)
        return insert(text, max, cur, key, n, allowed) ? FIELD_CHANGED : FIELD_KEPT;
    int mod;
    char arrow = mux_arrow_of(key, n, &mod, false);
    bool word = mod == 3 || mod == 5; /* Alt or Ctrl */
    if (arrow == 'D' || is(key, n, "\033b")) {
        *cur = word || arrow != 'D' ? prev_word(text, at) : prev_char(text, at);
        return FIELD_KEPT;
    }
    if (arrow == 'C' || is(key, n, "\033f")) {
        *cur = word || arrow != 'C' ? next_word(text, len, at) : next_char(text, len, at);
        return FIELD_KEPT;
    }
    if (is(key, n, "\033[H") || is(key, n, "\033OH") || is(key, n, "\033[1~") || is(key, n, "\033[7~")) {
        *cur = 0;
        return FIELD_KEPT;
    }
    if (is(key, n, "\033[F") || is(key, n, "\033OF") || is(key, n, "\033[4~") || is(key, n, "\033[8~")) {
        *cur = len;
        return FIELD_KEPT;
    }
    if (n == 1 && (key[0] == 0x7f || key[0] == 0x08)) from = prev_char(text, at); /* Backspace */
    else if (is(key, n, "\033[3~")) to = next_char(text, len, at);                 /* Delete */
    else if (is(key, n, "\033[3;5~")) to = next_word(text, len, at);              /* Ctrl-Delete */
    else if ((n == 1 && key[0] == 0x17) || is(key, n, "\033\177")) from = prev_word(text, at); /* Ctrl-W, Alt-Backspace */
    else if (n == 1 && key[0] == 0x15) from = 0, to = len;                         /* Ctrl-U */
    else return FIELD_OTHER;
    if (from == to) return FIELD_KEPT;
    memmove(text + from, text + to, len - to + 1);
    *cur = from;
    return FIELD_CHANGED;
}

int mux_field_draw(struct mux *m, struct comp_want *want, int row, int col, int width, const char *text, size_t cur,
                   const struct comp_style *st) {
    if (width <= 0) return 0;
    size_t len = strlen(text), start = 0;
    if (cur > len) cur = len;
    int before = 0; /* columns from the first shown character to the cursor */
    for (size_t i = 0; i < cur; i++) before += !continuation((unsigned char)text[i]);
    while (before > width - 1) { /* the cursor needs a cell of its own */
        start = next_char(text, len, start);
        before--;
    }
    int used = mux_put(m, row, col, width, text + start, st);
    want->cursor_row = row;
    want->cursor_col = col + before;
    want->cursor_style = 0;
    want->cursor_visible = true;
    return used;
}
