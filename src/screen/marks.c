/* The marks a cell holds after its base character, kept once per process
 * for each distinct sequence (include/backmux/screen.h). Pure-C arena behind
 * a lock with zero libvterm dependency: sequences never move, so a pointer
 * from backmux_marks() stays valid for the life of the process. */
#include "backmux/screen.h"

#include <pthread.h>
#include <stdlib.h>
#include <string.h>

/* 16 MiB of characters: a quarter of a million sequences of 15 marks. */
#define PROCESS_MARK_CHARS (1u << 22)
#define MARK_BUCKETS (1u << 19) /* power of two > max distinct sequences */

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static uint32_t *arena;
static uint32_t arena_used;
static uint32_t *buckets; /* 0 = empty, else offset+1 into arena */

static uint32_t hash_marks(const uint32_t *chars, size_t n) {
    uint32_t h = 2166136261u;
    for (size_t i = 0; i < n; i++) {
        h ^= chars[i];
        h *= 16777619u;
    }
    return h;
}

static bool marks_eq(const uint32_t *stored, const uint32_t *chars, size_t n) {
    for (size_t i = 0; i < n; i++) {
        if (stored[i] != chars[i]) return false;
    }
    return stored[n] == 0;
}

const uint32_t *backmux_marks(uint32_t id) {
    static const uint32_t none[1] = {0};
    if (id == 0) return none;
    pthread_mutex_lock(&lock);
    const uint32_t *marks = (arena && id < arena_used) ? &arena[id] : none;
    pthread_mutex_unlock(&lock);
    return marks;
}

uint32_t backmux_marks_of(const uint32_t *chars, size_t n) {
    if (n == 0) return 0;
    if (n > BACKMUX_CELL_MAX_CHARS - 1) n = BACKMUX_CELL_MAX_CHARS - 1;
    pthread_mutex_lock(&lock);
    if (!arena) {
        arena = malloc((size_t)PROCESS_MARK_CHARS * sizeof(uint32_t));
        buckets = calloc(MARK_BUCKETS, sizeof(uint32_t));
        if (!arena || !buckets) {
            free(arena);
            free(buckets);
            arena = NULL;
            buckets = NULL;
            pthread_mutex_unlock(&lock);
            return 0;
        }
        arena[0] = 0;
        arena_used = 1;
    }
    uint32_t mask = MARK_BUCKETS - 1;
    uint32_t slot = hash_marks(chars, n) & mask;
    uint32_t probes = 0;
    while (probes < MARK_BUCKETS) {
        uint32_t entry = buckets[slot];
        if (entry == 0) break;
        if (marks_eq(&arena[entry], chars, n)) {
            pthread_mutex_unlock(&lock);
            return entry;
        }
        slot = (slot + 1) & mask;
        probes++;
    }
    if (probes >= MARK_BUCKETS || (size_t)arena_used + n + 1 > PROCESS_MARK_CHARS) {
        pthread_mutex_unlock(&lock);
        return 0;
    }
    uint32_t id = arena_used;
    memcpy(&arena[id], chars, n * sizeof(uint32_t));
    arena[id + n] = 0;
    arena_used += (uint32_t)(n + 1);
    buckets[slot] = id;
    pthread_mutex_unlock(&lock);
    return id;
}

uint32_t backmux_marks_add(uint32_t id, uint32_t cp) {
    uint32_t chars[BACKMUX_CELL_MAX_CHARS];
    const uint32_t *marks = backmux_marks(id);
    size_t n = 0;
    while (n < BACKMUX_CELL_MAX_CHARS - 1 && marks[n]) chars[n] = marks[n], n++;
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
