#ifndef BACKMUX_OUTPUT_H
#define BACKMUX_OUTPUT_H

#include "backmux/config.h"

#define BACKMUX_OUTPUT_EVENT_SIZE 24
#define BACKMUX_OUTPUT_BLOCK_SIZE 4096u

enum backmux_output_stream { BACKMUX_OUTPUT_STDOUT = 1, BACKMUX_OUTPUT_STDERR = 2, BACKMUX_OUTPUT_TERMINAL = 3 };

struct backmux_output_event {
    uint64_t offset, time_ns;
    uint32_t length, stream;
    bool compressed;
};

#define BACKMUX_LIVE_HDR_SIZE 11
#define BACKMUX_CAPTURE_MAX_OLD_PIPES 32

struct bm_masker;
struct bm_mask_stream;

struct backmux_capture_old_pipe {
    int fd;
    unsigned stream;
    unsigned run_num;
    struct bm_mask_stream *mask_stream;
};

struct backmux_output_capture {
    int log, index;
    int pipe[2][2];
    struct backmux_capture_old_pipe old_pipes[BACKMUX_CAPTURE_MAX_OLD_PIPES];
    int nold_pipes;
    unsigned run_num;
    off_t end;
    struct bm_masker *masker; /* borrowed; caller frees */
    struct bm_mask_stream *mask_stream[2];
    struct bm_mask_stream *meta_mask_stream; /* Backmux's own restart/limit notices */
    int live_fd; /* owned non-blocking framed live-output pipe (-1 if none) */
    bool live_overflow;
    unsigned char *live_q;
    size_t live_q_head, live_q_len, live_q_cap;
    int stop_fd; /* borrowed self-pipe read fd woken by stop signal (-1 if none) */
    bool return_on_exit; /* restart supervisor: return on worker exit, keep old pipes */
    void (*on_child_exit)(void *ctx, int status);
    void *on_child_exit_ctx;
};

int backmux_output_index_path(const char *log, char *out, size_t n);
int backmux_output_index_open(const char *log, bool write);
int backmux_output_index_for_writer(const char *path, int log);
off_t backmux_output_resume(const char *path, int log, off_t compressed_from);
int backmux_output_index_append(int fd, uint64_t offset, uint32_t stream, uint32_t length);
bool backmux_output_event_decode(const unsigned char bytes[BACKMUX_OUTPUT_EVENT_SIZE],
                              struct backmux_output_event *event);
int backmux_output_write_compressed(int log, int index, uint64_t *offset, uint32_t stream, const char *bytes, size_t size);
int backmux_output_read_compressed(int fd, const struct backmux_output_event *event, char bytes[BACKMUX_OUTPUT_BLOCK_SIZE], size_t *size);
int backmux_output_capture_open(struct backmux_output_capture *capture, const char *path);
int backmux_output_capture_next_worker(struct backmux_output_capture *capture);
void backmux_output_capture_set_masker(struct backmux_output_capture *capture, struct bm_masker *masker);
void backmux_output_capture_set_live(struct backmux_output_capture *capture, int fd);
void backmux_output_capture_set_stop_fd(struct backmux_output_capture *capture, int fd);
void backmux_output_capture_set_return_on_exit(struct backmux_output_capture *capture, bool on);
void backmux_output_capture_set_on_exit(struct backmux_output_capture *capture,
                                        void (*cb)(void *ctx, int status), void *ctx);
void backmux_output_capture_sleep(struct backmux_output_capture *capture, int seconds,
                                  volatile sig_atomic_t *stop);
void backmux_output_capture_write(struct backmux_output_capture *capture, unsigned stream,
                                  const char *buf, size_t n);
void backmux_output_capture_finish(struct backmux_output_capture *capture);
int backmux_output_capture_child(struct backmux_output_capture *capture);
int backmux_output_capture_wait(struct backmux_output_capture *capture, pid_t child, int *status,
                              volatile sig_atomic_t *stop);
void backmux_output_capture_close(struct backmux_output_capture *capture);

#endif
