/* backmux_mask.h - C interface to backmux-core secret masker.
 * Included by backmux_core.h inside extern "C". */
#ifndef BACKMUX_CORE_MASK_H
#define BACKMUX_CORE_MASK_H

/* Builds a masker from all secrets currently stored in `vault`. */
bm_masker_t *bm_masker_new(const bm_vault_t *vault, char *err, size_t err_cap);

/* Builds a masker from explicit parallel arrays of secret names and values. */
bm_masker_t *bm_masker_new_from_pairs(const char *const *names,
                                      const char *const *values,
                                      size_t count,
                                      char *err,
                                      size_t err_cap);

/* Frees a masker handle. Existing streams created from it remain valid. */
void bm_masker_free(bm_masker_t *masker);

/* Masks all occurrences of active secret values in `input[0..input_len]`,
 * replacing each with `[secret:NAME]`. Writes a newly allocated buffer to
 * `*out_buf` and its byte length to `*out_len`. Free with `bm_bytes_free`. */
int bm_masker_apply(const bm_masker_t *masker,
                    const uint8_t *input,
                    size_t input_len,
                    uint8_t **out_buf,
                    size_t *out_len,
                    char *err,
                    size_t err_cap);

/* Returns sorted disjoint (start, end) byte ranges of matched secrets in
 * `input[0..input_len]` as `2 * (*out_pair_count)` elements in `*out_ranges`.
 * Free with `bm_ranges_free`. */
int bm_masker_match_ranges(const bm_masker_t *masker,
                           const uint8_t *input,
                           size_t input_len,
                           size_t **out_ranges,
                           size_t *out_pair_count,
                           char *err,
                           size_t err_cap);

/* Frees a range array returned by `bm_masker_match_ranges`. */
void bm_ranges_free(size_t *ranges, size_t pair_count);

/* Creates a streaming masker that handles secrets split across chunk boundaries. */
bm_mask_stream_t *bm_mask_stream_new(const bm_masker_t *masker,
                                     char *err,
                                     size_t err_cap);

/* Feeds a chunk of bytes into the stream and returns any bytes that are safe
 * to emit now in `*out_buf` / `*out_len`. Free with `bm_bytes_free`. */
int bm_mask_stream_push(bm_mask_stream_t *stream,
                        const uint8_t *chunk,
                        size_t chunk_len,
                        uint8_t **out_buf,
                        size_t *out_len,
                        char *err,
                        size_t err_cap);

/* Flushes any buffered tail bytes at end-of-stream and returns the final
 * masked bytes in `*out_buf` / `*out_len`. Free with `bm_bytes_free`. */
int bm_mask_stream_finish(bm_mask_stream_t *stream,
                          uint8_t **out_buf,
                          size_t *out_len,
                          char *err,
                          size_t err_cap);

/* Exposes the bytes currently held back in `stream` (e.g. a partial secret
 * prefix). The returned pointer borrows internal state until the next
 * mutating call on `stream`. */
void bm_mask_stream_pending(const bm_mask_stream_t *stream,
                            const uint8_t **out_ptr,
                            size_t *out_len);

/* Zeroes any buffered state and frees a streaming masker. */
void bm_mask_stream_free(bm_mask_stream_t *stream);

#endif /* BACKMUX_CORE_MASK_H */
