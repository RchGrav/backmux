#pragma once
/* Non-displacing PNSTRM01 broker observer seam (Rust-owned).
 * The broker pushes already-masked output bytes, resizes, and exit events in
 * batches; the observer serves <console_dir>/<run_id>.pinot.sock (0600) without
 * stealing the broker's single attach slot, answering VT queries, or writing a
 * second stream to disk. Control-authorized input/resize/signal actions return
 * via the readable wake fd and bm_broker_tap_pop_action(). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

struct bm_broker_tap;

enum bm_tap_action_kind {
    BM_TAP_NONE = 0,
    BM_TAP_INPUT = 1,
    BM_TAP_RESIZE = 2,
    BM_TAP_SIGNAL = 3,
};

/* sock_path is borrowed for the call and copied internally. Returns NULL on error. */
struct bm_broker_tap *bm_broker_tap_open(const char *sock_path, uint16_t rows, uint16_t cols, bool is_pty);

/* Borrowed non-blocking read fd signalling queued actions (valid until close). */
/* Resume PTY reads when the action fd signals capacity. Borrowed for the call. */
bool bm_broker_tap_backpressured(const struct bm_broker_tap *tap);
int bm_broker_tap_fd(const struct bm_broker_tap *tap);

/* Borrowed masked bytes copied before returning. Safe to call with NULL tap or len == 0. */
void bm_broker_tap_push_output(struct bm_broker_tap *tap, const uint8_t *masked_bytes, size_t len);
/* Input is borrowed until return. Only decoded pointer reports are queued. */
void bm_broker_tap_reports(struct bm_broker_tap *tap, const uint8_t *data, size_t len);
void bm_broker_tap_push_resize(struct bm_broker_tap *tap, uint16_t rows, uint16_t cols);
/* log_path is borrowed only for this call. The observer owns the recording.
 * Exit waits for the final frame and returns false on a recording error. */
bool bm_broker_tap_record(struct bm_broker_tap *tap, const char *log_path, uint64_t origin_ns);
bool bm_broker_tap_flush(struct bm_broker_tap *tap);
bool bm_broker_tap_push_exit(struct bm_broker_tap *tap, int32_t exit_code);

/* Peek the front queued action without dropping remaining input bytes.
 * Returns 1 if an action is ready, 0 if empty. Call consume with accepted bytes. */
int bm_broker_tap_peek_action(struct bm_broker_tap *tap, uint8_t *kind, uint16_t *a, uint16_t *b,
                              uint8_t *buf, size_t cap, size_t *out_len);
void bm_broker_tap_consume_action(struct bm_broker_tap *tap, size_t consumed_bytes);

/* Stops the observer thread, unlinks sock_path, and frees tap. Safe on NULL. */
void bm_broker_tap_close(struct bm_broker_tap *tap);

#ifdef __cplusplus
}
#endif
