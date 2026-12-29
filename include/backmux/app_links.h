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

/* Validate and split a remote target "<name>@<machine>", accepting ":user",
 * valid aliases, or 12-hex process IDs for <name>. */
bool bm_chat_target_split(const char *target, char *name_out, size_t name_cap,
                          char *machine_out, size_t machine_cap);
