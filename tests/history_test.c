/* Isolated recording and relay fixtures. Run in a fresh directory. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/app.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/screen.h"
#include "backmux/console_internal.h"
#include "backmux/runtime_internal.h"
#include "backmux/output.h"
#include "shim_relay.h"
#include <assert.h>

#define ID "012345abcdef"
#define LOG ID ".log"

static struct backmux_store store = {.base = ".", .log_dir = ".", .record_dir = "records"};

static int sync_error;

int history_test_sync(int fd) {
    if (!sync_error) return fsync(fd);
    errno = sync_error;
    sync_error = 0;
    return -1;
}

static int create(const char *name) {
    int fd = open(name, O_RDWR | O_CREAT | O_EXCL, 0600);
    assert(fd >= 0);
    return fd;
}

static uint64_t allocated(const char *name) {
    struct stat st;
    assert(!stat(name, &st));
    return (uint64_t)st.st_blocks * 512;
}

static void check_sizes(uint64_t recording) {
    uint64_t total;
    struct backmux_session_item *list;
    size_t count;
    assert(!backmux_recording_disk_bytes(&store, &total) && total == recording);
    assert(!backmux_session_list(&store, &list, &count) && count == 1);
    assert(list[0].recording_bytes == total && list[0].recording);
    assert(list[0].log_bytes == allocated(LOG) + allocated(ID ".output"));
    free(list);
}

static void captures(void) {
    int log = create(LOG), index = create(ID ".output");
    struct backmux_log_capture c = {.path = LOG};
    backmux_broker_log_write(log, index, &c, NULL, NULL, BACKMUX_OUTPUT_TERMINAL, "ok", 2);
    assert(!c.failed && c.offset);
    struct backmux_screen *s = backmux_screen_new(24, 80);
    assert(s);
    struct bm_broker_tap *tap = bm_broker_tap_open("capture.sock", 24, 80, true);
    assert(tap);
    struct backmux_recorder *r = backmux_recorder_open(LOG, log, s, true, false, tap);
    assert(r);
    uint64_t active = allocated(ID ".runs");
    assert(access(ID ".th6", F_OK) < 0 && errno == ENOENT);
    check_sizes(active);
    backmux_broker_log_write(-1, index, &c, NULL, NULL, BACKMUX_OUTPUT_TERMINAL, "bad", 3);
    assert(c.failed);
    backmux_broker_log_write(log, index, &c, NULL, NULL, BACKMUX_OUTPUT_TERMINAL, "skip", 4);
    bm_broker_tap_push_output(tap, (const uint8_t *)"hello", 5);
    assert(bm_broker_tap_push_exit(tap, 0));
    bm_broker_tap_close(tap);
    assert(backmux_recorder_close(&r, s, true, 0));
    struct backmux_coverage g = backmux_coverage_read(&store, ID);
    assert(g.log_gap && g.log_end == c.offset && !g.run_gap && !g.screen_gap);
    uint64_t chunks = backmux_pinot_allocated(AT_FDCWD, ID ".pinot");
    assert(chunks && chunks != UINT64_MAX);
    uint64_t ended = allocated(ID ".runs") + chunks;
    check_sizes(ended);
    struct backmux_session_item *list;
    size_t count;
    assert(!backmux_session_list(&store, &list, &count) && count == 1);
    assert(list->coverage.log_gap && list->coverage.log_end == c.offset);
    free(list);
    /* Missing .history defaults to unprotected (no legacy grandfathering). */
    struct backmux_history hist = {.log_protected = true, .recording_protected = true};
    assert(!backmux_history_read(&store, ID, &hist));
    assert(!hist.log_protected && !hist.recording_protected);
    assert(!rename(ID ".pinot", "screens"));
    close(create(ID ".pinot"));
    tap = bm_broker_tap_open("capture.sock", 24, 80, true);
    assert(tap);
    r = backmux_recorder_open(LOG, log, s, true, false, tap);
    bm_broker_tap_close(tap);
    assert(r && backmux_recorder_close(&r, s, true, 0));
    g = backmux_coverage_read(&store, ID);
    assert(g.screen_gap && !g.run_gap);
    assert(!rename(ID ".runs", "archive") && !mkdir(ID ".runs", 0700));
    assert(!backmux_recorder_open(LOG, log, s, false, false, NULL));
    assert(backmux_coverage_read(&store, ID).run_gap);
    backmux_screen_free(s);
    close(log);
    close(index);
}

static void relay(void) {
    struct shim_apply a;
    int out = create("out");
    close(create("remote.log"));
    close(create("remote.output"));
    assert(!shim_apply_open(&a, "remote.log", out));
    shim_apply_state(&a, 9, 0, false);
    unsigned char data[SHIM_REC_HEAD + 1] = {SHIM_REC_OUTPUT};
    remote_put_u32(data + 1, 1);
    data[SHIM_REC_HEAD] = 'a';
    assert(!shim_apply_log(&a, 0, data, 2));
    assert(!a.applied);
    assert(!shim_apply_log(&a, 0, data, sizeof(data)));
    assert(!shim_apply_log(&a, 0, data, sizeof(data)));
    assert(lseek(out, 0, SEEK_CUR) == 1);
    sync_error = EINTR;
    assert(!shim_apply_keep_place(&a) && !sync_error);
    assert(a.durable == sizeof(data));
    assert(!shim_apply_log(&a, sizeof(data), data, sizeof(data)));
    assert(!unlink("remote.output"));
    assert(shim_apply_keep_place(&a) < 0 && a.durable == sizeof(data));
    shim_apply_close(&a);
    assert(shim_apply_open(&a, "remote.log", out) < 0 && !a.durable);
    shim_apply_close(&a);
    close(create("remote.output"));
    assert(!shim_apply_open(&a, "remote.log", out));
    assert(a.durable_run == 9 && a.applied == sizeof(data) && !a.replay);
    data[0] = SHIM_REC_CALLS;
    assert(!shim_apply_log(&a, a.applied, data, sizeof(data)));
    assert(a.gap && !access("remote.runs.gap", F_OK));
    data[0] = SHIM_REC_RUN;
    remote_put_u32(data + 1, 0);
    assert(!shim_apply_log(&a, a.applied, data, SHIM_REC_HEAD) && a.replay);
    unsigned char end[SHIM_REC_HEAD + 4] = {SHIM_REC_EXIT};
    remote_put_u32(end + 1, 4);
    assert(!shim_apply_log(&a, a.applied, end, sizeof(end)) && a.exited);
    struct remote_link link = {0};
    sync_error = EIO;
    assert(shim_relay_checkpoint(&a, &link) < 0);
    assert(!remote_link_queued(&link) && a.durable == sizeof(data));
    assert(!shim_relay_checkpoint(&a, &link));
    assert(remote_link_queued(&link) && a.durable == a.applied);
    remote_link_free(&link);
    assert(shim_apply_log(&a, a.applied + 1, data, sizeof(data)) < 0);
    shim_apply_close(&a);
    /* Pre-upgrade positions did not carry screen flags. */
    FILE *legacy = fopen("remote.place", "w");
    assert(legacy);
    assert(fprintf(legacy, "run %016x applied %020zu ended 0 status %011d\n", 9, sizeof(data), 0) > 0);
    assert(!fclose(legacy));
    assert(!shim_apply_open(&a, "remote.log", out));
    assert(a.durable_run == 9 && a.durable == sizeof(data));
    shim_apply_close(&a);
    /* A partially applied relay must not acknowledge bytes against a
     * replacement archive. Only a completed run can start fresh. */
    int fd = open("remote.runs", O_RDWR);
    char version[8];
    assert(fd >= 0 && pwrite(fd, "THRUN005", 8, 0) == 8);
    close(fd);
    assert(shim_apply_open(&a, "remote.log", out) < 0 && !a.durable);
    shim_apply_close(&a);
    fd = open("remote.runs", O_RDONLY);
    assert(fd >= 0 && pread(fd, version, 8, 0) == 8 && !memcmp(version, "THRUN005", 8));
    close(fd);
    FILE *finished = fopen("remote.place", "w");
    assert(finished);
    assert(fprintf(finished, "run %016x applied %020zu ended 1 status %011d media 3\n", 9, sizeof(data), 0) > 0);
    assert(!fclose(finished));
    assert(!shim_apply_open(&a, "remote.log", out));
    assert(!a.has_screens && a.durable == sizeof(data));
    assert(pread(a.run_file_fd, version, 8, 0) == 8 && !memcmp(version, "THRUN006", 8));
    shim_apply_close(&a);
    assert(!unlink("remote.runs"));
    assert(shim_apply_open(&a, "remote.log", out) < 0 && !a.durable);
    assert(access("remote.runs", F_OK) < 0);
    shim_apply_close(&a);
    close(out);
}

static void legacy_gc(void) {
    assert(!mkdir("gc_store", 0700) && !mkdir("gc_store/records", 0700));
    struct backmux_store gc_s = {.base = "gc_store", .log_dir = "gc_store", .record_dir = "gc_store/records"};
    char hex64[65];
    memset(hex64, 'a', 64);
    hex64[64] = '\0';
    char old_hist[96], old_sb[96];
    snprintf(old_hist, sizeof(old_hist), "gc_store/%s.history", hex64);
    snprintf(old_sb, sizeof(old_sb), "gc_store/%s.scrollback", hex64);
    close(create(old_hist));
    close(create(old_sb));
    close(create("gc_store/deadbeef0001.th6"));
    close(create("gc_store/deadbeef0001.th6.tail"));
    int removed = 0;
    assert(!backmux_collect_history(&gc_s, "boot1", true, &removed));
    assert(removed >= 4);
    assert(access(old_hist, F_OK) < 0 && access(old_sb, F_OK) < 0);
    assert(access("gc_store/deadbeef0001.th6", F_OK) < 0 && access("gc_store/deadbeef0001.th6.tail", F_OK) < 0);
}

int backmux_cli_main(int argc, char **argv) {
    assert(argc == 1);
    (void)argv;
    assert(!mkdir("records", 0700));
    captures();
    relay();
    legacy_gc();
    return 0;
}
