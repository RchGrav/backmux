/* The two reports converge while the underlying blizzards retain opposite histories. */
#include "backmux/config.h"
#include "backmux/screen.h"
#include "backmux/app.h"
#include <assert.h>

enum { ROWS = 30, COLS = 100, COUNT = ROWS * COLS, CUT = 4192, STEADY = CUT + 64, END = STEADY + 128 };
typedef struct backmux_cell Frame[COUNT];
static Frame base;
static const bool chrome[COUNT];
static const uint8_t roles[COUNT];

static int discard(int fd, const void *data, size_t len) {
    (void)fd;
    (void)data;
    (void)len;
    return 0;
}

static void present(void **sink) {
    const uint16_t dims[4] = {ROWS, COLS, 0, 0};
    const uint8_t modes[10] = {0};
    assert(bm_present_frame(sink, base, *sink ? base : NULL, chrome, roles, dims, modes,
                            "", 0, backmux_marks, discard, NULL) == 0);
}

static void drain(void *producer, void *remote, int ms) {
    void *follower = bm_scene_behavior_follower(producer);
    assert(follower && follower != producer);
    size_t len;
    while ((len = bm_scene_behavior_drain_packet(producer, NULL, 0)) != 0) {
        uint8_t *packet = malloc(len);
        assert(packet);
        assert(bm_scene_behavior_drain_packet(producer, packet, len) == len);
        assert(bm_scene_behavior_ingest_live(follower, packet, len, UINT64_MAX));
        assert(bm_scene_behavior_ingest_live(remote, packet, len, UINT64_MAX));
        free(packet);
    }
    if (!bm_scene_behavior_matches(producer, follower) || !bm_scene_behavior_matches(producer, remote)) {
        fprintf(stderr, "Producer and follower differ at %d ms\n", ms);
        abort();
    }
}

static void verify(void *player, const char *path, uint64_t ms, const Frame expected) {
    uint64_t checkpoint_ns = UINT64_MAX;
    size_t suffix = SIZE_MAX;
    uint8_t digest[32];
    Frame rendered;
    memcpy(rendered, base, sizeof rendered);
    assert(bm_behavior_player_seek(player, ms * 1000000, &checkpoint_ns, &suffix));
    assert(checkpoint_ns == CUT * 1000000ULL);
    if (ms == CUT) assert(suffix == 0);
    if (ms == END) assert(suffix > 0 && suffix != SIZE_MAX);
    assert(bm_behavior_player_render(player, rendered, ROWS, COLS, digest, backmux_marks));
    for (size_t i = 0; i < COUNT; ++i) {
        if (memcmp(&expected[i], &rendered[i], sizeof rendered[i]) != 0) {
            fprintf(stderr, "%s %" PRIu64 " ms row %zu col %zu live U+%04x replay U+%04x\n",
                    path, ms, i / COLS, i % COLS, expected[i].ch, rendered[i].ch);
            abort();
        }
    }
    printf("%s %" PRIu64 " ", path, ms);
    for (size_t i = 0; i < sizeof digest; ++i) printf("%02x", digest[i]);
    putchar('\n');
}

static void run(const char *path, float wind, Frame cut) {
    void *sink = NULL, *remote = NULL;
    struct bm_scene_input input = {.snow = true, .percent = 100, .severity = 3, .celsius = -1.5f};
    Frame steady, end;
    present(&sink);
    present(&remote);
    for (int ms = 0; ms <= END; ms += 16) {
        input.now = ms;
        input.wind = ms < CUT - 1600 ? wind : ms > STEADY ? 0.65f : 0.f;
        assert(bm_scene_prepare(sink, &input, ROWS, COLS, base, chrome, backmux_marks));
        if (ms == CUT - 64) assert(bm_scene_behavior_attach(sink, path, 42, 1, 1));
        if (ms == CUT) assert(bm_scene_behavior_checkpoint(sink, false));
        if (ms >= CUT - 64) {
            present(&sink);
            drain(sink, remote, ms);
        }
        if (ms == CUT || ms == STEADY || ms == END) {
            struct backmux_cell *frame = ms == CUT ? cut : ms == STEADY ? steady : end;
            memcpy(frame, base, sizeof base);
            bm_scene_capture(sink, frame, COUNT);
            assert(memcmp(frame, base, sizeof base) != 0);
            Frame received;
            memcpy(received, base, sizeof received);
            bm_scene_capture(bm_scene_behavior_follower(sink), received, COUNT);
            assert(memcmp(frame, received, sizeof received) == 0);
            memcpy(received, base, sizeof received);
            bm_scene_capture(remote, received, COUNT);
            assert(memcmp(frame, received, sizeof received) == 0);
        }
    }
    /* Freeze the playback archive before writing a reference digest for the final cut.
     * Playback must actually step the engine and replay the changed report. */
    void *player = bm_behavior_player_open(path, true);
    assert(player);
    verify(player, path, END, end);
    verify(player, path, CUT, cut);
    verify(player, path, STEADY, steady);
    verify(player, path, END, end);
    bm_behavior_player_drop(player);
    assert(bm_scene_behavior_checkpoint(sink, false));
    bm_scene_behavior_detach(sink);
    bm_present_drop(remote);
    bm_present_drop(sink);
}

int backmux_cli_main(int argc, char **argv) {
    (void)argc;
    (void)argv;
    /* Use the same blank terminal surface as a freshly connected follower. */
    const struct backmux_cell blank = {
        .width = 1, .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT,
        .fg = {0xd8, 0xda, 0xdf}, .bg = {0x14, 0x16, 0x1a}
    };
    for (size_t i = 0; i < COUNT; ++i) base[i] = blank;
    Frame left, right;
    run("left.pinot", -0.85f, left);
    run("right.pinot", 0.85f, right);
    size_t differences = 0;
    for (size_t i = 0; i < COUNT; ++i)
        differences += memcmp(&left[i], &right[i], sizeof left[i]) != 0;
    assert(differences >= 200);
    fprintf(stderr, "Opposite winds differ in %zu cells at %d ms\n", differences, CUT);
    return 0;
}
