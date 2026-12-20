#pragma once
/* include/backmux/app_links.h - Rust-owned linked-machine styling, chat
 * history deduplication, and remote target helpers (crates/backmux-app). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Readable 256-color foreground index for a remote machine color slot (0..7).
 * Falls back to blue (75) for out-of-range values. */
int bm_link_color_fg(int color);
