/* The marks a cell holds after its base character, kept once per process
 * for each distinct sequence (include/backmux/screen.h). The table is
 * libvterm's (VTermMarks), behind a lock: the viewer's search runs on its
 * own thread. Sequences never move, so a pointer from backmux_marks stays
 * good for the life of the process.
 *
 * Why the table is never compacted: cells are plain values, copied into
 * snapshots, compositor frames and saved screens, so no count says which
 * ids are still held. Once the table is full, new sequences are dropped
 * from Backmux's cells; the program's screen in libvterm keeps them. */
#include "backmux/screen.h"

#include <pthread.h>
#include <vterm.h>

_Static_assert(BACKMUX_CELL_MAX_CHARS == VTERM_MAX_CHARS_PER_CELL, "a cell holds what libvterm groups");

/* 16 MiB of characters: a quarter of a million sequences of 15 marks. */
#define PROCESS_MARK_CHARS (1u << 22)

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static VTermMarks *table;

const uint32_t *backmux_marks(uint32_t id) {
    static const uint32_t none[1] = {0};
    if (id == 0) return none;
    pthread_mutex_lock(&lock);
    const uint32_t *marks = table ? vterm_marks_get(table, id) : none;
    pthread_mutex_unlock(&lock);
    return marks;
}

uint32_t backmux_marks_of(const uint32_t *chars, size_t n) {
    if (n == 0) return 0;
    if (n > BACKMUX_CELL_MAX_CHARS - 1) n = BACKMUX_CELL_MAX_CHARS - 1;
    pthread_mutex_lock(&lock);
    if (!table) table = vterm_marks_new(PROCESS_MARK_CHARS);
    uint32_t id = vterm_marks_intern(table, chars, n);
    pthread_mutex_unlock(&lock);
    return id;
}

uint32_t backmux_marks_add(uint32_t id, uint32_t cp) {
    uint32_t chars[BACKMUX_CELL_MAX_CHARS];
    const uint32_t *marks = backmux_marks(id);
    size_t n = 0;
    while (marks[n] && n < BACKMUX_CELL_MAX_CHARS - 1) chars[n] = marks[n], n++;
    if (n == BACKMUX_CELL_MAX_CHARS - 1) return id;
    chars[n++] = cp;
    return backmux_marks_of(chars, n);
}

size_t backmux_cell_utf8(const struct backmux_cell *c, char *buf) {
    if (c->ch == 0) return 0;
    size_t len = backmux_utf8_encode(c->ch, buf, BACKMUX_CELL_UTF8);
    for (const uint32_t *mark = backmux_marks(c->marks); *mark; mark++)
        len += backmux_utf8_encode(*mark, buf + len, BACKMUX_CELL_UTF8 - len);
    return len;
}
