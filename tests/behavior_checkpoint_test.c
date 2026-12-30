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

static int discard(void *context, const void *data, size_t len) {
    (void)context;
    (void)data;
    (void)len;
    return 0;
}

static void present(void **sink) {
    const uint16_t dims[4] = {ROWS, COLS, 0, 0};
    const uint8_t modes[10] = {0};
    assert(bm_present_frame(sink, base, *sink ? base : NULL, chrome, roles, dims, modes,
                            "", 0, backmux_marks, discard, NULL, false, NULL) == 0);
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

#include "behavior_growth_test.h"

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

static void living_type(const char *path, int start_ms, bool early_edit, bool snow) {
    const size_t first = 10 * COLS + (early_edit ? 20 : 15);
    for (size_t i = 0; i < COUNT; ++i) base[i].ch = ' ';
    for (size_t i = 0; i < 15; ++i) base[first + i].ch = 'A' + i;
    void *sink = NULL;
    present(&sink);
    struct bm_scene_input input = {.percent = 100};
    if (snow) {
        input.snow = true;
        input.severity = 3;
        input.celsius = -1.5f;
        input.wind = 0.85f;
    }
    for (int ms = 0; ms <= 192; ms += 16) {
        input.now = ms;
        input.living = ms == 0;
        /* The active plan has seen both glyphs. A late recorder sees only Z. */
        if (early_edit && ms == 96) base[10 * COLS + 24].ch = 'Z';
        assert(bm_scene_prepare(sink, &input, ROWS, COLS, base, chrome, backmux_marks));
        if (ms == start_ms) {
            assert(bm_scene_behavior_attach(sink, path, 43, 1, 1));
            if (ms) assert(bm_scene_behavior_checkpoint(sink, false));
        }
        present(&sink);
    }
    Frame live, replay;
    memcpy(live, base, sizeof live);
    bm_scene_capture(sink, live, COUNT);
    void *player = bm_behavior_player_open(path, true);
    assert(player);
    uint64_t checkpoint_ns = UINT64_MAX;
    size_t suffix = SIZE_MAX;
    uint8_t digest[32], initial_digest[32];
    memcpy(replay, base, sizeof replay);
    bool sought = bm_behavior_player_seek(player, 192000000, &checkpoint_ns, &suffix);
    if (sought) {
        assert(checkpoint_ns == (uint64_t)start_ms * 1000000);
        if (start_ms == 192) assert(suffix == 0);
        else if (early_edit) assert(suffix > 0 && suffix != SIZE_MAX);
        assert(bm_behavior_player_render(player, replay, ROWS, COLS, initial_digest, backmux_marks));
    }
    size_t changed = 0, differences = 0;
    for (size_t i = 0; i < COUNT; ++i) {
        changed += live[i].ch != base[i].ch;
        differences += memcmp(&live[i], &replay[i], sizeof live[i]) != 0;
    }
    fprintf(stderr, "Living Type %d -> 192 ms (%s): seek %d, %zu changed glyphs, %zu mismatches\n",
            start_ms, path, sought, changed, differences);
    assert(sought && differences == 0);
    assert(changed > 15);
    /* Extend the same open handle after the checkpoint-only seek. */
    size_t edit = first + 2;
    uint32_t previous = base[edit].ch;
    base[edit].ch = 'Z';
    input.now = 208;
    assert(bm_scene_prepare(sink, &input, ROWS, COLS, base, chrome, backmux_marks));
    present(&sink);
    Frame next;
    memcpy(next, base, sizeof next);
    bm_scene_capture(sink, next, COUNT);
    bm_scene_behavior_detach(sink);
    bm_present_drop(sink);
    memcpy(replay, base, sizeof replay);
    assert(bm_behavior_player_seek(player, 208000000, &checkpoint_ns, &suffix));
    assert(checkpoint_ns == (uint64_t)start_ms * 1000000 && suffix > 0);
    assert(bm_behavior_player_render(player, replay, ROWS, COLS, digest, backmux_marks));
    assert(!memcmp(next, replay, sizeof next));
    base[edit].ch = previous;
    memcpy(replay, base, sizeof replay);
    assert(bm_behavior_player_seek(player, 192000000, &checkpoint_ns, &suffix));
    assert(bm_behavior_player_render(player, replay, ROWS, COLS, digest, backmux_marks));
    assert(!memcmp(digest, initial_digest, sizeof digest));
    assert(!memcmp(live, replay, sizeof live));
    bm_behavior_player_drop(player);
}

/* Exercise the same deferred commit as mux_finish_frame. A later host
 * edit must preserve the name and bottom bar bounds in both replay paths. */
static void retained_edit(void) {
    void *producer = NULL, *remote = NULL;
    present(&producer);
    present(&remote);
    Frame shown, cells, live;
    memcpy(cells, base, sizeof cells);
    uint32_t indices[COUNT] = {0};
    uint16_t tags[COUNT] = {0};
    struct bm_paint paint = {.indices = indices, .tags = tags, .capacity = COUNT, .values = cells};
    struct backmux_row_damage damage[ROWS] = {0};
    struct bm_source source = {.id = 7, .cols = COLS, .rows = ROWS, .height = ROWS, .width = COLS,
                               .cells = cells, .damage = damage};
    struct bm_surface_view view = {.id = 7, .rows = ROWS, .cols = COLS};
    struct bm_perimeter edges[1] = {0};
    struct bm_display display = {.sources = &source, .count = 1, .edges = edges, .paint = &paint, .shown = shown};
    struct bm_scene_input input = {.percent = 100, .snow = true, .severity = 3, .celsius = -1.5f,
                                   .bar = true, .names = true, .views = &view, .view_count = 1, .display = &display};
    const uint16_t dims[] = {ROWS, COLS, 0, 0};
    const uint8_t modes[10] = {[9] = 1};
    cells[10 * COLS + 24].ch = 'A';
    for (int ms = 0; ms <= 208; ms += 16) {
        input.now = ms;
        if (ms == 0 || ms == 192) {
            source.base = source.generation++;
            view.generation = source.generation;
        }
        if (ms == 192) {
            cells[10 * COLS + 24].ch = 'Z';
            damage[10] = (struct backmux_row_damage){24, 25};
        }
        assert(bm_scene_prepare(producer, &input, ROWS, COLS, cells, chrome, backmux_marks));
        assert(bm_present_frame(&producer, cells, ms ? shown : NULL, chrome, roles, dims, modes,
                                "", 0, backmux_marks, discard, NULL, false, &display) == 0);
        if (!ms) assert(bm_scene_behavior_attach(producer, "retained.pinot", 45, 1, 1));
        drain(producer, remote, ms);
    }
    memcpy(live, cells, sizeof live);
    bm_scene_capture(producer, live, COUNT);
    bm_scene_behavior_detach(producer);
    bm_present_drop(producer);
    bm_present_drop(remote);
    void *player = bm_behavior_player_open("retained.pinot", true);
    uint64_t cut = UINT64_MAX;
    size_t suffix = 0;
    uint8_t digest[32];
    assert(player && bm_behavior_player_seek(player, 208000000, &cut, &suffix));
    assert(cut == 0 && suffix > 0);
    assert(bm_behavior_player_render(player, cells, ROWS, COLS, digest, backmux_marks));
    assert(!memcmp(live, cells, sizeof cells));
    bm_behavior_player_drop(player);
    fprintf(stderr, "Retained source edit with both bars matched live follower and archive\n");
}

#include "behavior_protection.h"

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
    growth();
    retained_edit();
    protection_case(30, true);
    protection_case(300, true);
    protection_case(30, false);
    protection_case(300, false);
    living_type("living-start.pinot", 0, false, false);
    living_type("living-mid.pinot", 192, false, false);
    living_type("living-edit-start.pinot", 0, true, false);
    living_type("living-edit-mid.pinot", 192, true, false);
    living_type("living-snow-start.pinot", 0, true, true);
    living_type("living-snow-mid.pinot", 192, true, true);
    return 0;
}
