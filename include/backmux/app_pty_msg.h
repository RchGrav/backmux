#pragma once
/* include/backmux/app_pty_msg.h - Rust-owned active-user-typing detector for
 * queueing incoming PTY messages (crates/backmux-app/src/pty_msg.rs). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_pty_typing;
struct bm_pty_typing *bm_pty_typing_open(void);
void bm_pty_typing_close(struct bm_pty_typing *t);
void bm_pty_typing_on_input(struct bm_pty_typing *t, const unsigned char *bytes, size_t len, int64_t now_ms);
void bm_pty_typing_on_detach(struct bm_pty_typing *t);
/* Milliseconds to wait before delivering a PTY message (0 = deliver now). */
int64_t bm_pty_typing_delay_ms(const struct bm_pty_typing *t, int64_t now_ms, int64_t hold_ms);
bool bm_pty_typing_is_dirty(const struct bm_pty_typing *t);
/* Hold duration from BACKMUX_PTY_MSG_HOLD_MS (default 180,000 ms / 3 min; <=0 disables). */
int64_t bm_pty_msg_hold_ms(void);
/* Atomically write "<count>\n" to <console_dir>/<run_id>.queued, or unlink when count == 0. */
void bm_pty_queued_sync(const char *console_dir, const char *run_id, uint16_t count);
