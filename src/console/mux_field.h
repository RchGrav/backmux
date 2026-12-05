#pragma once
/* console/mux_field.h - one line of text being typed in the workspace: the
 * Record Manager's filter, edit form, layout name and export filename, and a
 * pane's name. Every field takes the same keys (mux_field.c) and is drawn
 * the same way, with the terminal's cursor where typing goes. */
#include "mux.h"

/* What a key did to a field. FIELD_OTHER: not a key of a field (Up, Down,
 * Enter, Esc, an unknown sequence); the caller decides what it does. */
enum field_result { FIELD_OTHER, FIELD_KEPT, FIELD_CHANGED };

/* Applies one key (one byte, one character, or one escape sequence) to
 * text, which is NUL-terminated and holds at most max bytes. *cur is the
 * cursor: a byte offset at the start of a character. allowed says which
 * bytes may be typed; NULL allows every printable character. Keys: Left,
 * Right, Ctrl- or Alt-Left and Right (a word), Home, End, Backspace,
 * Delete, Ctrl-W and Alt-Backspace (the word before the cursor),
 * Ctrl-Delete (the word after it), Ctrl-U (clear), and text, typed or
 * pasted, at the cursor. */
enum field_result mux_field_key(char *text, size_t max, size_t *cur, const unsigned char *key, size_t n,
                                bool (*allowed)(unsigned char));

/* Draws text at (row, col) in width columns, scrolled so that the cursor
 * shows, and puts the terminal's cursor there. Returns the columns drawn. */
int mux_field_draw(struct mux *m, struct comp_want *want, int row, int col, int width, const char *text, size_t cur,
                   const struct comp_style *st);
