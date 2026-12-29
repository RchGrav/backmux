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
#include "backmux/recording.h"
#include "backmux/app_record_index.h"
#include "../src/console/mux_manager.h"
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

static void scroll_perf_regression(void) {
    /* #140: backmux_recording_run_count must read ONLY .runs without ever
     * opening or decompressing .pinot. */
    assert(!mkdir("scroll_store", 0700) && !mkdir("scroll_store/console", 0700));
    struct backmux_store st = {
        .kind = STORE_USER_LOCAL,
        .base = "scroll_store",
        .record_dir = "scroll_store",
        .log_dir = "scroll_store",
        .console_dir = "scroll_store/console",
    };
    struct backmux_screen *scr = backmux_screen_new(24, 80);
    assert(scr);
    /* Create 60 ended sessions; the first 2 carry real .runs recordings
     * (2 runs each) plus a multi-MiB / unreadable .pinot fixture. */
    for (int i = 0; i < 60; i++) {
        char id[ID_STR_LEN], rpath[BACKMUX_PATH_MAX], lpath[BACKMUX_PATH_MAX];
        snprintf(id, sizeof(id), "00000000%04x", i);
        snprintf(rpath, sizeof(rpath), "scroll_store/%s.json", id);
        FILE *f = fopen(rpath, "w");
        assert(f);
        fprintf(f, "{\"version\":1,\"id\":\"%s\",\"name\":\"sess%02d\",\"pid\":999999,"
                   "\"pgid\":999999,\"sid\":999999,\"uid\":0,\"gid\":0,"
                   "\"proc_starttime_ticks\":1,\"exe_dev\":1,\"exe_ino\":1,"
                   "\"state\":\"exited\",\"exit_code\":0,\"created_unix_ns\":%lld,"
                   "\"working\":\"/tmp\",\"argv\":[\"echo\",\"sess%02d\"]}\n",
                id, i, (long long)(1000000 + i), i);
        assert(!fclose(f));
        if (i < 2) {
            snprintf(lpath, sizeof(lpath), "scroll_store/%s.log", id);
            int lfd = create(lpath);
            for (int r = 0; r < 2; r++) {
                struct backmux_recorder *rec = backmux_recorder_open(lpath, lfd, scr, true, false, NULL);
                assert(rec);
                assert(backmux_recorder_close(&rec, scr, true, 0));
            }
            close(lfd);
            char runs_path[BACKMUX_PATH_MAX], pinot_path[BACKMUX_PATH_MAX];
            snprintf(runs_path, sizeof(runs_path), "scroll_store/%s.runs", id);
            snprintf(pinot_path, sizeof(pinot_path), "scroll_store/%s.pinot", id);
            if (i == 0) {
                /* Corrupt non-directory .pinot with 2 MiB garbage: if
                 * backmux_recording_run_count touched .pinot it would fail/stall. */
                (void)backmux_remove_pinot(AT_FDCWD, pinot_path);
                int pfd = open(pinot_path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
                assert(pfd >= 0);
                char junk[65536];
                memset(junk, 0xCC, sizeof(junk));
                for (int k = 0; k < 32; k++) assert(write(pfd, junk, sizeof(junk)) == (ssize_t)sizeof(junk));
                close(pfd);
            } else {
                /* Unreadable 0000 .pinot directory: proves .pinot is never opened. */
                (void)backmux_remove_pinot(AT_FDCWD, pinot_path);
                assert(!mkdir(pinot_path, 0000));
            }
            uint64_t rc = 99;
            assert(backmux_recording_run_count(runs_path, &rc) == 0 && rc == 2);
            if (i == 1) assert(!chmod(pinot_path, 0700));
        }
    }
    backmux_screen_free(scr);

    /* #140 + #142: Record Manager Up/Down navigation & in-memory `/` filtering
     * across 60 sessions via RecordIndexActor. */
    struct mux *m = calloc(1, sizeof(*m));
    assert(m);
    m->store = &st;
    m->tcols = 100;
    m->arows = m->trows = 30;
    m->now = mux_mono_ms();
    mux_record_index_open(m);
    assert(mux_record_index_get(m) != NULL);
    mux_manager_open(m, NULL);
    assert(m->manager != NULL);
    mux_manager_open_tab(m, TAB_ENDED);
    assert(m->manager->count == 60);

    int64_t t0 = mux_mono_ms();
    for (int step = 0; step < 59; step++)
        assert(mux_manager_grid_key(m, (const unsigned char *)"\x1b[B", 3));
    assert(m->manager->selected == 59);
    assert(m->manager->runs_known && m->manager->run_count == 2);
    assert(strcmp(m->manager->detail.program, "echo") == 0);
    for (int step = 0; step < 59; step++)
        assert(mux_manager_grid_key(m, (const unsigned char *)"\x1b[A", 3));
    assert(m->manager->selected == 0);
    int64_t elapsed_ms = mux_mono_ms() - t0;
    assert(elapsed_ms < 250); /* 118 steps must complete in a few ms (<1 ms/step) */

    /* Pure in-memory `/` filtering + Esc clear. */
    mux_manager_key(m, (const unsigned char *)"/", 1);
    const char *q = "sess05";
    for (size_t k = 0; q[k]; k++)
        mux_manager_key(m, (const unsigned char *)&q[k], 1);
    mux_manager_key(m, (const unsigned char *)"\r", 1);
    assert(m->manager->count == 1 && strcmp(m->manager->items[0].name, "sess05") == 0);
    mux_manager_key(m, (const unsigned char *)"\x1b", 1);
    assert(m->manager->count == 60);

    /* Event-driven mux_refresh_stats reads counts from RecordIndexActor,
     * and mux_record_index_apply_stats(m, NULL) (as called by on_ready) must
     * NOT consume last_pane_gen before mux_refresh_stats observes store_changed. */
    bool changed = false;
    assert(mux_record_index_apply_stats(m, NULL));
    assert(mux_record_index_apply_stats(m, &changed) && changed);
    changed = false;
    assert(mux_record_index_apply_stats(m, &changed) && !changed);
    m->next_stats = 0;
    mux_refresh_stats(m);
    assert(m->n_ended == 60 && m->recording_bytes > 0);

    mux_manager_close(m);
    mux_record_index_close(m);
    free(m);
}

static void reconcile_unwritable_no_spin_regression(void) {
    /* #22.3: An unwritable/unreconcilable prior-boot record must NOT trigger
     * a compositor<->actor infinite refresh loop. */
    assert(!mkdir("ro_store", 0700) && !mkdir("ro_store/console", 0700));
    FILE *f = fopen("ro_store/fedcba987654.json", "w");
    assert(f);
    fprintf(f, "{\"version\":1,\"id\":\"fedcba987654\",\"name\":\"stale\",\"pid\":999999,"
               "\"pgid\":999999,\"sid\":999999,\"uid\":0,\"gid\":0,"
               "\"proc_starttime_ticks\":1,\"exe_dev\":1,\"exe_ino\":1,"
               "\"state\":\"running\",\"boot_id\":\"other-prior-boot-id\","
               "\"start_unix_ns\":1000,\"created_unix_ns\":0,\"argv\":[\"sh\"]}\n");
    assert(!fclose(f));
    /* Lock down the store dir so backmux_reconcile_prior_boot cannot rewrite it. */
    assert(!chmod("ro_store/fedcba987654.json", 0400));
    assert(!chmod("ro_store", 0500));

    struct backmux_store ro = {
        .kind = STORE_USER_LOCAL,
        .base = "ro_store",
        .record_dir = "ro_store",
        .log_dir = "ro_store",
        .console_dir = "ro_store/console",
    };
    struct mux *m = calloc(1, sizeof(*m));
    assert(m);
    m->store = &ro;
    m->now = mux_mono_ms();
    mux_record_index_open(m);
    struct bm_record_index *idx = mux_record_index_get(m);
    assert(idx != NULL);
    assert(bm_record_index_sync_now(idx));
    uint64_t gen0 = bm_record_index_generation(idx);
    assert(gen0 > 0);

    /* Calling mux_refresh_stats repeatedly must attempt reconcile at most once
     * and must NOT re-trigger wake_fd or advance generation. */
    for (int i = 0; i < 5; i++) {
        m->next_stats = 0;
        mux_refresh_stats(m);
    }
    struct pollfd pfd = {.fd = mux_record_index_fd(m), .events = POLLIN};
    assert(poll(&pfd, 1, 100) == 0);
    assert(bm_record_index_generation(idx) == gen0);

    mux_record_index_close(m);
    free(m);
    assert(!chmod("ro_store", 0700));
    assert(!chmod("ro_store/fedcba987654.json", 0600));
}

int backmux_cli_main(int argc, char **argv) {
    assert(argc == 1);
    (void)argv;
    assert(!mkdir("records", 0700));
    captures();
    relay();
    legacy_gc();
    scroll_perf_regression();
    reconcile_unwritable_no_spin_regression();
    return 0;
}
