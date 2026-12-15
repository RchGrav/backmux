#pragma once

#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/observe.h"
#include "remote_internal.h"

/* Borrow a process record and its evaluated state from the native store.
 * Only the trusted host selects a directory. A system record also requires
 * root. The resolver searches the selected store only. */
struct bm_process_snapshot {
    struct backmux_store store;
    struct backmux_run_record record;
    char store_id[LINKED_TOKEN_LEN + 1];
    char *details;
    struct backmux_port_list ports;
};
