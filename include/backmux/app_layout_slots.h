#pragma once
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

/* One owner per console. The source array contains one-based home ranks,
 * zero for vacant. No strings or caller buffers survive a call. */
struct bm_slots;
struct bm_layout_slot {
    uint8_t x, y, w, h, grid, wide[9], source[36];
    uint16_t columns[6], rows[6];
};
struct bm_slots *bm_slots_open(void);
void bm_slots_close(struct bm_slots *slots);
void bm_slots_read(struct bm_slots *slots, uint8_t zone, uint8_t number, const char *value);
uint16_t bm_slots_mask(const struct bm_slots *slots, uint8_t zone);
struct bm_layout_slot bm_slots_get(const struct bm_slots *slots, uint8_t zone, uint8_t number,
                                   struct bm_layout_slot base, uint64_t occupied);
struct bm_layout_slot bm_slots_project(struct bm_layout_slot layout, uint64_t occupied);
bool bm_slots_encode(struct bm_layout_slot layout, char *out, size_t capacity);
