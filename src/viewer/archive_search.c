/* The first stage reads logical lines on both sides of the selected line.
 * A refinement reads references from the nearest retained prefix. */
#include "backmux/config.h"
#include "archive.h"

static bool append_hit(struct archive_hits *hits, uint64_t ref) {
    if (hits->count == hits->cap) {
        if (hits->cap > SIZE_MAX / 2 / sizeof(*hits->refs)) return false;
        size_t cap = hits->cap ? hits->cap * 2 : 128;
        uint64_t *refs = realloc(hits->refs, cap * sizeof(*refs));
        if (!refs) return false;
        hits->refs = refs;
        hits->cap = cap;
    }
    hits->refs[hits->count++] = ref;
    return true;
}

static bool contains(const char *text, size_t len, const char *query, size_t n) {
    if (n > len) return false;
    for (size_t i = 0; i <= len - n; i++)
        if (!strncasecmp(text + i, query, n)) return true;
    return false;
}

static uint64_t next_hit(const struct archive_stage *parent, size_t *left, size_t *right) {
    const struct archive_search *search = parent->search;
    uint64_t a = *left < parent->before.count ? parent->before.refs[*left] : 0;
    uint64_t b = *right < parent->after.count ? parent->after.refs[*right] : 0;
    if (a && (!b || search->origin - a <= b - search->origin)) {
        (*left)++;
        return a;
    }
    if (b) (*right)++;
    return b;
}

static int read_profile(struct archive_stage *stage, th_reader *reader, uint64_t ref, struct viewer_profile *profile) {
    if (stage->search->raw) return archive_raw_profile(stage->search->raw, ref, &stage->stop, profile);
    const char *text;
    size_t len;
    th_status rc = th_read_line_text(reader, ref, &text, &len);
    if (rc == TH_OK) *profile = viewer_profile_text(text, len);
    return rc;
}

static int match_exclusions(struct archive_stage *stage, th_reader *reader, uint64_t ref, bool *match) {
    struct archive_search *search = stage->search;
    *match = false;
    for (size_t i = 0; i < search->exclusion_count; i++)
        if (search->exclusions[i].ref == ref) return TH_OK;
    struct viewer_profile profile;
    int rc = read_profile(stage, reader, ref, &profile);
    if (rc != TH_OK) return rc;
    for (size_t i = 0; i < search->exclusion_count; i++)
        if (viewer_profile_matches(&profile, &search->exclusions[i].profile, VIEWER_SIMILAR_THRESHOLD)) return TH_OK;
    *match = true;
    return TH_OK;
}

static void notify_viewer(struct archive_search *s) {
    char byte = 1;
    ssize_t rc;
    do { rc = write(s->updates[1], &byte, 1); } while (rc < 0 && errno == EINTR);
}

static void *run_stage(void *arg) {
    struct archive_stage *stage = arg;
    struct archive_search *search = stage->search;
    int fd = -1;
    th_reader *reader = search->raw ? NULL : viewer_open_archive(search->path, &fd);
    size_t query_len = stage->query ? strlen(stage->query) : 0;
    bool failed = !reader && !search->raw, right_turn = false;
    if (!stage->query) {
        for (size_t i = 0; i < search->exclusion_count && !failed; i++) {
            struct archive_exclusion *example = &search->exclusions[i];
            if (example->ready) continue;
            failed = read_profile(stage, reader, example->ref, &example->profile) != TH_OK;
            example->ready = !failed;
        }
    }
    size_t left_used = 0, right_used = 0;
    uint64_t left = search->origin, right = search->origin + 1;
    pthread_mutex_lock(&search->mutex);
    while (!failed && !stage->stop) {
        uint64_t ref = 0;
        if (stage->parent) {
            ref = next_hit(stage->parent, &left_used, &right_used);
            if (!ref) {
                failed = stage->parent->failed;
                if (stage->parent->done) break;
                pthread_cond_wait(&search->changed, &search->mutex);
                continue;
            }
        } else {
            if (left < search->first && right > search->last) break;
            if ((right_turn && right <= search->last) || left < search->first) ref = right++;
            else ref = left--;
            if (ref != search->origin) right_turn = !right_turn;
        }
        pthread_mutex_unlock(&search->mutex);
        const char *text;
        size_t len;
        int rc;
        bool match;
        if (!stage->query) {
            rc = match_exclusions(stage, reader, ref, &match);
        } else if (search->raw) {
            rc = archive_raw_match(search->raw, ref, stage->query, &stage->stop, &match);
        } else {
            rc = th_read_line_text(reader, ref, &text, &len);
            match = rc == TH_OK && contains(text, len, stage->query, query_len);
        }
        pthread_mutex_lock(&search->mutex);
        if (rc == TH_OK && match) {
            struct archive_hits *hits = ref <= search->origin ? &stage->before : &stage->after;
            if (!append_hit(hits, ref)) failed = true;
            if (hits->count == 1 || hits->count % 128 == 0) notify_viewer(search);
            pthread_cond_broadcast(&search->changed);
        } else if (rc != TH_OK) failed = true;
    }
    stage->failed = failed;
    stage->done = true;
    notify_viewer(search);
    pthread_cond_broadcast(&search->changed);
    pthread_mutex_unlock(&search->mutex);
    if (reader) th_reader_close(reader);
    if (fd >= 0) close(fd);
    return NULL;
}

int archive_search_init(struct archive_search *search, const char *path) {
    memset(search, 0, sizeof(*search));
    search->path = path;
    if (pthread_mutex_init(&search->mutex, NULL) != 0) return -1;
    if (pthread_cond_init(&search->changed, NULL) != 0) {
        pthread_mutex_destroy(&search->mutex);
        return -1;
    }
    if (pipe(search->updates) == 0) {
        bool ready = true;
        for (int i = 0; i < 2; i++)
            if (fcntl(search->updates[i], F_SETFD, FD_CLOEXEC) < 0 ||
                fcntl(search->updates[i], F_SETFL, O_NONBLOCK) < 0) ready = false;
        if (ready) return 0;
        close(search->updates[0]);
        close(search->updates[1]);
    }
    pthread_cond_destroy(&search->changed);
    pthread_mutex_destroy(&search->mutex);
    return -1;
}

static void release_stage(struct archive_stage *stage) {
    if (!stage->joined) pthread_join(stage->thread, NULL);
    free(stage->before.refs);
    free(stage->after.refs);
    free(stage->query);
    free(stage);
}

static void stop_stage(struct archive_search *search, struct archive_stage *stage) {
    pthread_mutex_lock(&search->mutex);
    stage->stop = true;
    pthread_cond_broadcast(&search->changed);
    pthread_mutex_unlock(&search->mutex);
    release_stage(stage);
}

/* Only the viewer edits the chain. A completed child has stopped reading
 * its parent. Join outside the lock before dropping any references. */
void archive_search_collect(struct archive_search *search) {
    struct archive_stage *tip = search->stage;
    if (tip && !tip->query) tip = tip->parent;
    if (!tip || tip->joined) return;
    pthread_mutex_lock(&search->mutex);
    bool settled = tip->done && !tip->failed;
    pthread_mutex_unlock(&search->mutex);
    if (!settled) return;

    size_t total = (size_t)(search->last - search->first + 1);
    size_t hits = tip->before.count + tip->after.count;
    for (struct archive_stage **link = &tip; *link;) {
        struct archive_stage *stage = *link;
        if (!stage->joined) {
            pthread_join(stage->thread, NULL);
            stage->joined = true;
        }
        size_t count = stage->before.count + stage->after.count;
        bool broad = hits <= total / 2 && count >= total - (total / 100 * 15 + total % 100 * 15 / 100);
        if (stage != tip && (strlen(stage->query) <= 3 || broad)) {
            *link = stage->parent;
            release_stage(stage);
        } else {
            link = &stage->parent;
        }
    }
}

int archive_search_push(struct archive_search *search, const char *query, uint64_t selected) {
    if (!search->stage) search->origin = selected;
    struct archive_stage *stage = calloc(1, sizeof(*stage));
    if (!stage) return -1;
    atomic_init(&stage->stop, false);
    stage->search = search;
    stage->parent = search->stage;
    /* During a paste, keep the outward scan and its latest refinement.
     * Each intermediate query would otherwise need its own live reader. */
    struct archive_stage *superseded = NULL;
    if (query && stage->parent && stage->parent->parent) {
        pthread_mutex_lock(&search->mutex);
        if (!stage->parent->parent->done) {
            superseded = stage->parent;
            stage->parent = superseded->parent;
        }
        pthread_mutex_unlock(&search->mutex);
    }
    stage->query = query ? strdup(query) : NULL;
    if ((query && !stage->query) || pthread_create(&stage->thread, NULL, run_stage, stage) != 0) {
        free(stage->query);
        free(stage);
        return -1;
    }
    search->stage = stage;
    if (superseded) stop_stage(search, superseded);
    return 0;
}

void archive_search_pop(struct archive_search *search) {
    struct archive_stage *stage = search->stage;
    if (!stage) return;
    search->stage = stage->parent;
    stop_stage(search, stage);
}

void archive_search_close(struct archive_search *search) {
    while (search->stage) archive_search_pop(search);
    close(search->updates[0]);
    close(search->updates[1]);
    pthread_cond_destroy(&search->changed);
    pthread_mutex_destroy(&search->mutex);
}

uint64_t archive_search_ref(const struct archive_stage *stage, size_t index) {
    if (index < stage->before.count) return stage->before.refs[stage->before.count - 1 - index];
    return stage->after.refs[index - stage->before.count];
}
