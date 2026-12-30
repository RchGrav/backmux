/* console/link_files.h - the recording of a linked machine's process, read
 * from that machine (docs/linked-workspaces.md, section 10). backmux remote
 * _files MACHINE ID (runtime/linked_files.c) runs apart from the terminal,
 * and this side asks it for a file's size and for ranges of its bytes: only
 * what the player shows. A copy of the bytes that never change
 * (link_files_stable) is stored in <store>/links/cache/MACHINE/ID.KIND, so a
 * second look reads them here, until MACHINE no longer lists the process
 * or backmux remote rm removes MACHINE. Files are numbered as struct
 * backmux_recording_io numbers them. */
#pragma once
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/store.h"
#include "backmux/recording.h"

struct link_files;
/* NULL when the stream cannot start. A machine that does not answer makes
 * each later call fail at once. */
struct link_files *link_files_open(const struct backmux_store *store, const char *machine, const char *id);
/* Without waiting: 1 when the stream is up and the archive is there, 0
 * while it connects, -1 when it failed or the process has no recording. */
int link_files_ready(struct link_files *f);
/* Signal permanent cancellation from another thread. The owner closes
 * the stream only after the last I/O call and cancellation have returned. */
void link_files_cancel(struct link_files *f);
#ifdef BACKMUX_TESTING
struct link_files *link_files_test_open(int to, int from, int entered);
#endif
void link_files_close(struct link_files *f);
/* The calls over f: io's ctx is f. */
void link_files_io(struct link_files *f, struct backmux_recording_io *io);
/* The bytes of file before end never change: from now on, those read are
 * copied. */
void link_files_stable(struct link_files *f, int file, uint64_t end);
