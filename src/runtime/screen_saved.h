#ifndef BACKMUX_SCREEN_SAVED_H
#define BACKMUX_SCREEN_SAVED_H

#include "backmux/screen.h"
#include "backmux/types.h"

/* Call after observing the program's exit. The broker may still be
 * draining output. A positive timeout limits the wait for the exit stamp.
 * The wake descriptor is borrowed for this call, or -1 for no cancellation. */
int backmux_await_final_frame(const struct backmux_store *store, const struct backmux_run_record *wanted,
                              long timeout_ms, int wake);
/* On success the caller owns the snapshot. */
int backmux_saved_frame(const struct backmux_store *store, const struct backmux_run_record *wanted,
                        bool alt, struct backmux_snapshot *snap);
bool backmux_saved_match(const struct backmux_snapshot *snap, const char *match, bool regex, const char *since);

#endif
