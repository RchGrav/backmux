#pragma once
/* Recording, log, clean transcript, and remote-export application ABI.
 * Included by backmux/app.h; all input pointers are borrowed for one call. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct th_state;
/* The renderer borrows the masked screen for one call. On success the
 * caller owns *bytes and releases it with free() after reading *len bytes. */
int bm_render_recording(const struct th_state *screen, bool png, unsigned char **bytes, size_t *len);
/* The run index borrows both strings until output completes. Returns
 * zero on success or a positive errno. */
int bm_recording_runs(const char *directory, const char *id, bool json);
/* Read raw VT bytes from open descriptor in_fd, render clean readable UTF-8
 * text through PinotVt (applying store Vault secret masking when store_dir
 * is non-NULL), and write all resulting bytes to out_fd. Both descriptors
 * remain owned by the caller. Returns 0 on success or a positive errno. */
int bm_clean_log_fd(int in_fd, int out_fd, const char *store_dir,
                    uint16_t rows, uint16_t cols, bool is_pty);
/* Execute `manager runs|export` for a remote `<target>@<machine>` (or an
 * export containing remote `--clip <id>@<machine>` chapters) by streaming
 * the peer's recording/log files through `backmux remote _files` into an
 * isolated temporary store and running local export. Borrows store_dir,
 * home_dir, target, and argv[0..argc) for the call. Returns CLI exit code. */
int bm_manager_remote_recording(const char *store_dir, const char *home_dir,
                                const char *target, int argc,
                                const char *const *argv, bool json);
/* The application opens a local log after checking the caller's scope.
 * Both strings are borrowed only during open. On success the caller owns
 * one snapshot until close. Each visit starts at the beginning of the
 * same captured byte ranges. The sink borrows unmasked bytes for one call
 * and returns false to stop. No callback or context survives the visit.
 * Open and visit return zero or a positive errno. */
struct bm_log_snapshot;
typedef bool (*bm_log_sink)(void *ctx, bool stderr_stream, const unsigned char *bytes, size_t len);
int bm_log_open(const char *directory, const char *id, struct bm_log_snapshot **out);
/* Restrict subsequent visits and follows to the captured execution.
 * Borrows the snapshot for this call. Returns zero or a positive errno. */
int bm_log_select_execution(struct bm_log_snapshot *snapshot);
int bm_log_visit(const struct bm_log_snapshot *snapshot, bm_log_sink sink, void *ctx);
/* The snapshot owns both identity strings through close. An empty execution
 * identifies a record without an execution ID. Follow borrows wake_fd until
 * return. It starts at byte zero and stops on cancellation, sink rejection,
 * execution change or exit. It leaves the captured ranges unchanged. */
const char *bm_log_identity(const struct bm_log_snapshot *snapshot, const char **execution);
int bm_log_follow(const struct bm_log_snapshot *snapshot, int wake_fd, bm_log_sink sink, void *ctx);
void bm_log_close(struct bm_log_snapshot *snapshot);
