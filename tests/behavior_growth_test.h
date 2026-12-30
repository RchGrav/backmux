/* Included by the C ABI checkpoint probe to share its presenter and packet drain. */
#include <sys/stat.h>

static void growth(void) {
    enum { EDITS = 32, CONTINUE = EDITS + 1, FIRST = 10 * COLS + 15 };
    struct sample {
        Frame terminal, live;
    } *frames = calloc(CONTINUE + 1, sizeof(*frames));
    assert(frames);
    void *sink = NULL, *remote = NULL;
    struct bm_scene_input input = {
        .snow = true, .percent = 100, .severity = 3, .celsius = -1.5f, .wind = 0.85f
    };
    present(&sink);
    present(&remote);
    for (int ms = 0; ms < CUT; ms += 16) {
        input.now = ms;
        assert(bm_scene_prepare(sink, &input, ROWS, COLS, base, chrome, backmux_marks));
    }

    struct stat initial, edited;
    for (int n = 0; n <= CONTINUE; ++n) {
        if (n > 0 && n <= EDITS) base[FIRST + n - 1].ch = 'A' + (n - 1) % 26;
        input.now = CUT + n * 16;
        assert(bm_scene_prepare(sink, &input, ROWS, COLS, base, chrome, backmux_marks));
        if (!n) assert(bm_scene_behavior_attach(sink, "growth.pinot", 44, 1, 1));
        present(&sink);
        drain(sink, remote, CUT + n * 16);
        if (!n) assert(stat("growth.fbeh", &initial) == 0);
        if (n == EDITS) assert(stat("growth.fbeh", &edited) == 0);
        memcpy(frames[n].terminal, base, sizeof base);
        memcpy(frames[n].live, base, sizeof base);
        bm_scene_capture(sink, frames[n].live, COUNT);
        assert(memcmp(frames[n].live, base, sizeof base) != 0);
        for (int j = 0; j < n && j < EDITS; ++j)
            assert(frames[n].live[FIRST + j].ch == base[FIRST + j].ch);
    }
    bm_scene_behavior_detach(sink);
    bm_present_drop(remote);
    bm_present_drop(sink);
    memcpy(base, frames[0].terminal, sizeof base);
    assert(initial.st_size > 0 && edited.st_size > initial.st_size);
    const intmax_t added = edited.st_size - initial.st_size;
    fprintf(stderr, "32 single-cell edits added %jd bytes to %jd bytes\n",
            added, (intmax_t)initial.st_size);
    assert(added < 128 * 1024);

    /* Supply the recorded terminal at each cut, exactly as the Pinot player does. */
    void *player = bm_behavior_player_open("growth.pinot", true);
    assert(player);
    const int cuts[] = {0, 8, 16, 24, EDITS, 17, 1, 0, EDITS, CONTINUE};
    for (size_t k = 0; k < sizeof cuts / sizeof cuts[0]; ++k) {
        int n = cuts[k];
        uint64_t checkpoint_ns = UINT64_MAX;
        size_t suffix = SIZE_MAX;
        uint8_t digest[32];
        Frame rendered;
        memcpy(rendered, frames[n].terminal, sizeof rendered);
        assert(bm_behavior_player_seek(player, (CUT + n * 16) * 1000000ULL, &checkpoint_ns, &suffix));
        assert(checkpoint_ns == CUT * 1000000ULL);
        assert(suffix != SIZE_MAX && suffix >= (size_t)(n > EDITS ? EDITS : n));
        assert(bm_behavior_player_render(player, rendered, ROWS, COLS, digest, backmux_marks));
        for (int i = 0; i < COUNT; ++i) {
            if (memcmp(&frames[n].live[i], &rendered[i], sizeof rendered[i])) {
                fprintf(stderr, "Growth probe after %d steps, row %d col %d: live U+%04x replay U+%04x\n",
                        n, i / COLS, i % COLS, frames[n].live[i].ch, rendered[i].ch);
                abort();
            }
        }
    }
    bm_behavior_player_drop(player);
    free(frames);
}
