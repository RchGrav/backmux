#ifndef BACKMUX_INDEXED_LOG_H
#define BACKMUX_INDEXED_LOG_H

#include "backmux/output.h"
#include "backmux/app.h"

struct backmux_secret_masker;
struct backmux_store;
struct backmux_run_record;
int backmux_log_status(const struct backmux_store *store, const struct backmux_run_record *record,
                       int64_t *stopped_ms, int *deadline_ms);

struct backmux_indexed_log {
    int index, log;
    int merged_fd;
    bm_log_sink sink;
    void *sink_context;
    bool stopped;
    off_t limit;
    struct backmux_secret_masker *masker;
    off_t next, compressed_from;
    uint64_t since, until;
    bool timestamps, compressed, line_start[4];
    unsigned char partial[BACKMUX_OUTPUT_EVENT_SIZE];
    size_t pending;
    size_t skip;
};

int backmux_indexed_log_open(struct backmux_indexed_log *reader, const char *path, off_t start);
int backmux_indexed_log_consume(struct backmux_indexed_log *reader, const char *data, size_t size);
int backmux_indexed_log_drain_legacy(struct backmux_indexed_log *reader);
int backmux_indexed_log_seek_tail(struct backmux_indexed_log *reader, long lines);
int backmux_indexed_log_copy(const char *path, int out);
void backmux_indexed_log_close(struct backmux_indexed_log *reader);
uint64_t backmux_log_now(void);
bool backmux_log_time(const char *text, uint64_t now, uint64_t *time);

#endif
