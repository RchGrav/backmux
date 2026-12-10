/* Private helpers shared between src/term/output_capture.c and output_mask.c. */
#ifndef BACKMUX_TERM_OUTPUT_INTERNAL_H
#define BACKMUX_TERM_OUTPUT_INTERNAL_H

#include "backmux/output.h"

void backmux_output_zero_bytes(void *p, size_t n);
void backmux_output_live_drop(struct backmux_output_capture *capture);
void backmux_output_live_flush(struct backmux_output_capture *capture);
void backmux_output_save(struct backmux_output_capture *capture, struct bm_mask_stream **ms,
                         unsigned stream, const char *buf, size_t n);
void backmux_output_flush_stream(struct backmux_output_capture *capture, struct bm_mask_stream **ms,
                                 unsigned stream);
void backmux_output_flush_mask(struct backmux_output_capture *capture);

#endif
