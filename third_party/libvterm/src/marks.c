/* backmux patch: a table of mark sequences, the characters a cell holds
 * after its base character (combining marks, variation selectors, joiners).
 *
 * Each distinct sequence is stored once and named by an id, so a cell keeps
 * one id where upstream kept VTERM_MAX_CHARS_PER_CELL characters. Sequences
 * live in blocks that never move: a pointer from vterm_marks_get stays good
 * until the table is freed. The table holds as many characters as it was
 * made for, each sequence's end counted as one; past that, interning fails
 * and the caller drops the marks or compacts the table. */

#include "vterm.h"

#include <stdlib.h>
#include <string.h>

#define MARKS_BLOCK 4096

struct VTermMarks {
  uint32_t **blocks;    /* each MARKS_BLOCK characters */
  size_t nblocks, block_used;
  uint32_t **entries;   /* entries[id - 1]: a sequence, ended by 0 */
  size_t nentries, entries_cap;
  uint32_t *slots;      /* open addressing: an id, or 0 for empty */
  size_t nslots;
  size_t chars, max_chars;
};

static const uint32_t none[1] = {0};

VTermMarks *vterm_marks_new(size_t max_chars)
{
  VTermMarks *m = calloc(1, sizeof(VTermMarks));
  if(m)
    m->max_chars = max_chars < UINT32_MAX ? max_chars : UINT32_MAX;
  return m;
}

void vterm_marks_free(VTermMarks *m)
{
  if(!m)
    return;
  for(size_t i = 0; i < m->nblocks; i++)
    free(m->blocks[i]);
  free(m->blocks);
  free(m->entries);
  free(m->slots);
  free(m);
}

static uint32_t hash(const uint32_t *chars, size_t n)
{
  uint32_t h = 2166136261u;
  for(size_t i = 0; i < n; i++)
    h = (h ^ chars[i]) * 16777619u;
  return h;
}

static int same(const uint32_t *entry, const uint32_t *chars, size_t n)
{
  return memcmp(entry, chars, n * sizeof(chars[0])) == 0 && entry[n] == 0;
}

/* Doubles the slots and places every id again. */
static int grow_slots(VTermMarks *m)
{
  size_t nslots = m->nslots ? m->nslots * 2 : 64;
  uint32_t *slots = calloc(nslots, sizeof(slots[0]));
  if(!slots)
    return 0;
  for(size_t id = 1; id <= m->nentries; id++) {
    const uint32_t *e = m->entries[id - 1];
    size_t n = 0;
    while(e[n])
      n++;
    size_t at = hash(e, n) & (nslots - 1);
    while(slots[at])
      at = (at + 1) & (nslots - 1);
    slots[at] = (uint32_t)id;
  }
  free(m->slots);
  m->slots = slots;
  m->nslots = nslots;
  return 1;
}

/* Room for n characters and their end, in the last block or a new one. */
static uint32_t *room(VTermMarks *m, size_t n)
{
  if(m->chars + n + 1 > m->max_chars)
    return NULL;
  if(!m->nblocks || m->block_used + n + 1 > MARKS_BLOCK) {
    uint32_t **blocks = realloc(m->blocks, (m->nblocks + 1) * sizeof(blocks[0]));
    if(!blocks)
      return NULL;
    m->blocks = blocks;
    if(!(m->blocks[m->nblocks] = malloc(MARKS_BLOCK * sizeof(uint32_t))))
      return NULL;
    m->nblocks++;
    m->block_used = 0;
  }
  uint32_t *at = m->blocks[m->nblocks - 1] + m->block_used;
  m->block_used += n + 1;
  m->chars += n + 1;
  return at;
}

uint32_t vterm_marks_intern(VTermMarks *m, const uint32_t *chars, size_t n)
{
  if(!m || n == 0 || n >= MARKS_BLOCK)
    return 0;
  if(m->nslots) {
    for(size_t at = hash(chars, n) & (m->nslots - 1); m->slots[at]; at = (at + 1) & (m->nslots - 1))
      if(same(m->entries[m->slots[at] - 1], chars, n))
        return m->slots[at];
  }
  if(m->chars + n + 1 > m->max_chars)
    return 0;
  if((m->nentries + 1) * 2 > m->nslots && !grow_slots(m))
    return 0;
  if(m->nentries == m->entries_cap) {
    size_t cap = m->entries_cap ? m->entries_cap * 2 : 64;
    uint32_t **entries = realloc(m->entries, cap * sizeof(entries[0]));
    if(!entries)
      return 0;
    m->entries = entries;
    m->entries_cap = cap;
  }
  uint32_t *e = room(m, n);
  if(!e)
    return 0;
  memcpy(e, chars, n * sizeof(chars[0]));
  e[n] = 0;
  m->entries[m->nentries++] = e;
  uint32_t id = (uint32_t)m->nentries;
  size_t at = hash(chars, n) & (m->nslots - 1);
  while(m->slots[at])
    at = (at + 1) & (m->nslots - 1);
  m->slots[at] = id;
  return id;
}

const uint32_t *vterm_marks_get(const VTermMarks *m, uint32_t id)
{
  if(!m || id == 0 || id > m->nentries)
    return none;
  return m->entries[id - 1];
}
