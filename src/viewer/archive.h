#ifndef BACKMUX_VIEWER_ARCHIVE_H
#define BACKMUX_VIEWER_ARCHIVE_H

#include <pthread.h>
#include <stdatomic.h>
#include <sys/types.h>
#include "backmux/log_viewer.h"
#include "profile.h"
#include "th.h"

struct archive_hits {
    uint64_t *refs;
    size_t count, cap;
};

struct archive_search;

struct archive_exclusion {
    uint64_t ref;
    struct viewer_profile profile;
    bool ready;
};

struct archive_raw {
    int fd, index;
    struct archive_block *blocks;
    size_t nblocks, capacity;
    off_t *starts;
    size_t count, cap;
    off_t through;
};

struct archive_stage {
    struct archive_search *search;
    struct archive_stage *parent;
    pthread_t thread;
    struct archive_hits before, after;
    char *query;
    atomic_bool stop;
    bool done, failed, joined;
};

struct archive_search {
    pthread_mutex_t mutex;
    pthread_cond_t changed;
    int updates[2];
    struct archive_stage *stage;
    const char *path;
    const struct archive_raw *raw;
    uint64_t first, last, origin;
    struct archive_exclusion exclusions[BACKMUX_LOG_VIEWER_MAX_EXAMPLES];
    size_t exclusion_count;
};

th_reader *viewer_open_archive(const char *log_path, int *fd);
th_reader *viewer_open_archive_file(const char *path, int *fd);
int archive_raw_open(struct archive_raw *raw, const char *path, bool indexed);
void archive_raw_close(struct archive_raw *raw);
int archive_raw_refresh(struct archive_raw *raw, uint64_t *first, uint64_t *last);
uint64_t archive_raw_time(const struct archive_raw *raw, uint64_t ref);
int archive_raw_line(const struct archive_raw *raw, uint64_t ref, char *buffer, size_t cap, size_t *len);
int archive_raw_match(const struct archive_raw *raw, uint64_t ref, const char *query,
                      const atomic_bool *stop, bool *matched);
int archive_raw_profile(const struct archive_raw *raw, uint64_t ref, const atomic_bool *stop,
                        struct viewer_profile *profile);
int archive_search_init(struct archive_search *search, const char *path);
void archive_search_close(struct archive_search *search);
int archive_search_push(struct archive_search *search, const char *query, uint64_t selected);
void archive_search_collect(struct archive_search *search);
void archive_search_pop(struct archive_search *search);
uint64_t archive_search_ref(const struct archive_stage *stage, size_t index);
#endif
