#pragma once
/* include/backmux/app_recovery.h - Rust-owned post-crash Lost session startup
 * discovery, ephemeral crash_map.json placement persistence, batch recall, and
 * sudo re-elevation guidance (crates/backmux-app/src/recovery.rs). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_recovery;

#define BM_REC_TERMINAL 0x01u
#define BM_REC_SUDO     0x02u
#define BM_REC_SELECTED 0x04u

#define BM_REC_ACT_NONE             0u
#define BM_REC_ACT_CLOSE            1u
#define BM_REC_ACT_DISMISS          2u
#define BM_REC_ACT_RECOVER_SELECTED 3u
#define BM_REC_ACT_RECOVER_ALL_USER 4u
#define BM_REC_ACT_SUDO_HINT        5u

struct bm_crash_slot {
    char id[64];
    char name[64];
    uint8_t zone;
    uint8_t window;
    uint8_t subquad;
    bool wide;
};

struct bm_recovery_item {
    char id[64];
    char name[64];
    char cwd[256];
    char workload[128];
    char slot_label[8];
    int16_t prior_slot;
    bool wide;
    uint8_t flags;
};

/* Open/close the recovery manager for user store and optional system store. */
struct bm_recovery *bm_recovery_open(const char *store_base, const char *system_store_base);
void bm_recovery_close(struct bm_recovery *r);

/* Persist active local compositor placements atomically (0600 temp+rename).
 * Rotates prior boot placements cleanly on boot_id change before overwriting. */
void bm_crash_map_save(struct bm_recovery *r, const struct bm_crash_slot *slots, uint16_t count);

/* Scan user + optional system stores for Lost (STATE_STALE) records from prior boots. */
void bm_recovery_scan(struct bm_recovery *r);

/* True when Lost records exist and the user has not dismissed recovery for this boot. */
bool bm_recovery_should_auto_open(const struct bm_recovery *r);

uint16_t bm_recovery_count(const struct bm_recovery *r);
uint16_t bm_recovery_selected_index(const struct bm_recovery *r);
bool bm_recovery_item(const struct bm_recovery *r, uint16_t index, struct bm_recovery_item *out);

void bm_recovery_place(const struct bm_recovery *r, uint16_t arows, uint16_t tcols,
                       uint16_t *y, uint16_t *x, uint16_t *h, uint16_t *w);

/* Handle keyboard input; returns BM_REC_ACT_* and optionally fills sudo_id. */
uint8_t bm_recovery_key(struct bm_recovery *r, const uint8_t *key, size_t len,
                        char *sudo_id, size_t sudo_cap);

/* Handle mouse click inside the recovery modal; returns BM_REC_ACT_*. */
uint8_t bm_recovery_click(struct bm_recovery *r, uint16_t row, uint16_t col,
                          uint16_t arows, uint16_t tcols,
                          char *sudo_id, size_t sudo_cap);

void bm_recovery_dismiss(struct bm_recovery *r);
size_t bm_recovery_sudo_hint(const struct bm_recovery *r, char *out, size_t cap);
