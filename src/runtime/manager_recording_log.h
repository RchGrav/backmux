#pragma once
/* Internal log-copy, term-metadata, and mouse-reporting scan helpers shared
 * between runtime/manager_recording.c and runtime/manager_recording_log.c. */
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>

struct backmux_store;

int bm_mgr_copy_log(const struct backmux_store *store, const char *id, FILE *out);
void bm_mgr_record_term_meta(const struct backmux_store *store, const char *id,
                             uint16_t *rows_out, uint16_t *cols_out, bool *is_pty_out);
bool bm_mgr_log_signals_mouse(const struct backmux_store *store, const char *id,
                              uint64_t run_start_ns, uint64_t last_ns);
