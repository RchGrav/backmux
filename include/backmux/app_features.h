#pragma once
/* Compile-time modular feature flags reported by crates/backmux-app.
 * Disabled modules omit their menu/bar entries and report cleanly. */
#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BM_FEAT_AI     (1u << 0)
#define BM_FEAT_WEB    (1u << 1)
#define BM_FEAT_MONTY  (1u << 2)
#define BM_FEAT_FX     (1u << 3)
#define BM_FEAT_PLAYER (1u << 4)

uint8_t bm_compiled_features(void);

static inline bool bm_has_feature(uint8_t feat) {
    return (bm_compiled_features() & feat) != 0;
}

#ifdef __cplusplus
}
#endif
