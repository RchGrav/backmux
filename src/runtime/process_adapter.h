#pragma once

#include "backmux/app.h"
#include "backmux/types.h"
#include "remote_internal.h"

/* Borrow a process record and its evaluated state from the native store.
 * Only the trusted host selects a directory. Names go through the same
 * resolver as info, with no system store or privilege escalation. */
struct bm_process_snapshot {
    struct backmux_store store;
    struct backmux_run_record record;
    char store_id[LINKED_TOKEN_LEN + 1];
    char *details;
};
