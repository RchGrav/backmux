#pragma once
/* include/backmux/app_links.h - Rust-owned linked-machine styling, chat
 * history deduplication, and remote target helpers (crates/backmux-app). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Readable 256-color foreground index for a remote machine color slot (0..7).
 * Falls back to blue (75) for out-of-range values. */
uint8_t bm_link_color_fg(uint8_t color);

/* One owned snapshot per batch. Borrow strings during calls. Resolve
 * writes two non-overlapping BM_CHAT_ADDRESS_CAP-byte caller buffers on success. */
#define BM_CHAT_ADDRESS_CAP 160
struct bm_chat_addresses;
struct bm_chat_addresses *bm_chat_addresses_open(const char *store);
bool bm_chat_address(const struct bm_chat_addresses *book, const char *address,
                     char key[BM_CHAT_ADDRESS_CAP], char label[BM_CHAT_ADDRESS_CAP]);
void bm_chat_addresses_close(struct bm_chat_addresses *book);

/* Opaque cursor/deduplication state for linked-machine chat history. */
struct bm_chat_history;
struct bm_chat_history *bm_chat_history_open(void);
void bm_chat_history_close(struct bm_chat_history *h);
bool bm_chat_history_is_loaded(const struct bm_chat_history *h);
void bm_chat_history_mark_loaded(struct bm_chat_history *h);
void bm_chat_history_mark_looked(struct bm_chat_history *h);
/* Determine the byte range [out_from, out_limit) to read for peer_id.
 * out_limit == -1 means read through EOF. */
bool bm_chat_history_begin_peer(struct bm_chat_history *h, const char *peer_id, uint64_t file_size,
                                bool past, uint64_t *out_from, int64_t *out_limit);
void bm_chat_history_set_live_offset(struct bm_chat_history *h, const char *peer_id, uint64_t offset);
/* Returns true once per (peer_id, offset) pair within the bounded dedup ring. */
bool bm_chat_history_admit_line(struct bm_chat_history *h, const char *peer_id, uint64_t offset);

/* Async tail-first bounded history loader (non-blocking wake pipe). */
struct bm_chat_history_line {
    int64_t at;
    bool mine;
    const char *peer;
    const char *text;
    size_t text_len;
};
void bm_chat_history_stage_source(struct bm_chat_history *h, const char *peer_id, const char *path,
                                  int64_t limit, const char *machine, const char *known_as);
bool bm_chat_history_start_async(struct bm_chat_history *h);
int bm_chat_history_fd(const struct bm_chat_history *h);
bool bm_chat_history_take_line(struct bm_chat_history *h, struct bm_chat_history_line *out);

/* Event-driven in-memory cache of process records for O(1) chat lookups. */
struct bm_chat_cache;
struct bm_chat_cache *bm_chat_cache_open(const char *store_base, const char *record_dir);
void bm_chat_cache_close(struct bm_chat_cache *cache);
int bm_chat_cache_watch_fd(const struct bm_chat_cache *cache);
bool bm_chat_cache_on_watch_ready(struct bm_chat_cache *cache);
bool bm_chat_cache_is_dirty(const struct bm_chat_cache *cache);
void bm_chat_cache_mark_dirty(struct bm_chat_cache *cache);
void bm_chat_cache_begin_rebuild(struct bm_chat_cache *cache);
void bm_chat_cache_put(struct bm_chat_cache *cache, const char *id, const char *name,
                       const char *agent, int32_t pid, bool live);
void bm_chat_cache_end_rebuild(struct bm_chat_cache *cache);
bool bm_chat_cache_lookup_id(const struct bm_chat_cache *cache, const char *name,
                             char *id_out, size_t id_cap);
bool bm_chat_cache_lookup_by_id(const struct bm_chat_cache *cache, const char *id,
                                bool *live_out, char *agent_out, size_t agent_cap);
typedef void (*bm_chat_cache_visit_fn)(const char *id, const char *name, const char *agent, void *ctx);
void bm_chat_cache_visit_live_agents(const struct bm_chat_cache *cache, bm_chat_cache_visit_fn cb, void *ctx);

/* Validate and split a remote target "<name>@<machine>", accepting ":user",
 * valid aliases, or 12-hex process IDs for <name>. */
bool bm_chat_target_split(const char *target, char *name_out, size_t name_cap,
                          char *machine_out, size_t machine_cap);
