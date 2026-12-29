/* Adapt Rust's positional templates to the live console map. */
#include "mux.h"
_Static_assert(sizeof(struct bm_layout_slot) == 74, "layout slot ABI");

static int read_slot(const char *suffix, const char *value, void *ctx) {
    if (strlen(suffix) == 3 && suffix[1] == '-' && suffix[0] >= '1' && suffix[0] <= '9' &&
        suffix[2] >= '1' && suffix[2] <= '9')
        bm_slots_read(ctx, suffix[0] - '1', suffix[2] - '0', value);
    return 0;
}

void mux_slots_open(struct mux *m) {
    m->layouts.bank = bm_slots_open();
    const char *home = backmux_console_home();
    if (home) (void)backmux_settings_each(home, "layout-slot-", read_slot, m->layouts.bank);
}

int mux_slot_number(const struct mux *m) {
    return m->dry ? 0 : m->layouts.number[mux_view_zone(m)];
}

bool mux_slot_editing(const struct mux *m) {
    return m->layouts.editing_zone == mux_view_zone(m) + 1;
}

struct pane *const *mux_display_map(const struct mux *m) {
    return mux_slot_number(m) ? m->layouts.projected : m->base;
}

const bool *mux_display_wide(const struct mux *m) {
    return mux_slot_number(m) ? m->layouts.wide : m->wide;
}

int mux_display_slot(const struct mux *m, const struct pane *p) {
    if (mux_slot_number(m) && p) {
        int first = mux_view_zone(m) * 36;
        for (int i = first; i < first + 36; i++)
            if (m->layouts.projected[mux_rank_slot(i)] == p) return mux_rank_slot(i);
    }
    return mux_base_slot(m, p);
}

struct pane *const *mux_panel_map(const struct mux *m) {
    return mux_slot_editing(m) ? mux_display_map(m) : m->base;
}

const bool *mux_panel_wide(const struct mux *m) {
    return mux_slot_editing(m) ? mux_display_wide(m) : m->wide;
}

int mux_panel_slot(const struct mux *m, const struct pane *p) {
    return mux_slot_editing(m) ? mux_display_slot(m, p) : mux_base_slot(m, p);
}

static uint64_t occupied(const struct mux *m, int z) {
    uint64_t mask = 0;
    for (int i = 0; i < 36; i++)
        if (m->base[mux_rank_slot(z * 36 + i)]) mask |= UINT64_C(1) << i;
    return mask;
}

void mux_slot_refresh(struct mux *m) {
    if (!mux_slot_number(m)) return;
    int z = mux_view_zone(m);
    struct bm_layout_slot view = m->layouts.view[z];
    view = bm_slots_project(view, occupied(m, z));
    for (int i = 0; i < 36; i++) {
        int src = view.source[i];
        m->layouts.projected[mux_rank_slot(z * 36 + i)] = src ? m->base[mux_rank_slot(z * 36 + src - 1)] : NULL;
    }
    for (int i = 0; i < 9; i++) m->layouts.wide[z * 9 + i] = view.wide[i];
}

static void capture_box(const struct mux *m, struct bm_layout_slot *view) {
    int w, h;
    mux_view_wanted(m, &w, &h);
    view->x = m->vx % MUX_ZONE;
    view->y = m->vy % MUX_ZONE;
    view->w = w;
    view->h = h;
    view->grid = m->grid;
}

static void capture_zero(struct mux *m, int z) {
    struct bm_layout_slot *zero = &m->layouts.zero[z];
    capture_box(m, zero);
    int cw[6] = {0}, rw[6] = {0};
    mux_split_ratios(m, cw, rw);
    for (int i = 0; i < 6; i++) {
        zero->columns[i] = cw[i] ? cw[i] : 1000;
        zero->rows[i] = rw[i] ? rw[i] : 1000;
    }
    for (int i = 0; i < 9; i++) zero->wide[i] = m->wide[z * 9 + i];
}

static bool store_slot(struct mux *m, int z, int number, const char *value) {
    char key[40];
    snprintf(key, sizeof(key), "layout-slot-%d-%d", z + 1, number);
    const char *home = backmux_console_home();
    if (!home || backmux_settings_put(home, key, value) != 0) {
        mux_notice(m, "Cannot update layout %d", number);
        return false;
    }
    bm_slots_read(m->layouts.bank, z, number, value);
    m->dirty = true;
    return true;
}

void mux_slot_finish(struct mux *m) {
    int z = m->layouts.editing_zone - 1;
    if (z < 0) return;
    m->layouts.editing_zone = 0;
    m->pn.cut[0] = 0;
    if (!m->layouts.number[z]) return;
    struct bm_layout_slot *view = &m->layouts.view[z];
    if (z == mux_view_zone(m)) capture_box(m, view);
    char text[256];
    if (!bm_slots_encode(*view, text, sizeof(text))) mux_notice(m, "Cannot encode layout");
    else store_slot(m, z, m->layouts.number[z], text);
}

static void show_box(struct mux *m, int z, struct bm_layout_slot box) {
    bm_zoom_exit(m->zoom_peek, NULL, 0);
    m->vx = z % 3 * MUX_ZONE + box.x;
    m->vy = z / 3 * MUX_ZONE + box.y;
    m->vw_want = box.w;
    m->vh_want = box.h;
    m->grid = box.grid;
    mux_move_layout(m);
    mux_focus_in_view(m);
}

/* Navigating from the Window Panel keeps the panel and its cursor open. */
void mux_panel_use_base(struct mux *m) {
    if (!mux_slot_number(m) || mux_slot_editing(m)) return;
    int z = mux_view_zone(m);
    m->layouts.number[z] = 0;
    show_box(m, z, m->layouts.zero[z]);
}

void mux_slot_select(struct mux *m, int number) {
    if (number < 0 || number > 9) return;
    int z = mux_view_zone(m);
    int old = mux_slot_number(m);
    if (!number && !old) return;
    bool editing = mux_slot_editing(m);
    if (m->layouts.editing_zone || m->pn.f[PANEL_WINDOWS].open) mux_panel_close(m, PANEL_WINDOWS);
    if (editing && old == number) return;
    m->pn.cut[0] = 0;
    if (!old) capture_zero(m, z);
    bool saved = bm_slots_mask(m->layouts.bank, z) & (1u << number);
    if (number && old != number)
        m->layouts.view[z] = bm_slots_get(m->layouts.bank, z, number, m->layouts.zero[z], occupied(m, z));
    m->layouts.number[z] = number;
    if (old != number) {
        struct bm_layout_slot box = number ? m->layouts.view[z] : m->layouts.zero[z];
        show_box(m, z, box);
    }
    if (number && (!saved || old == number)) {
        m->layouts.editing_zone = z + 1;
        mux_panel_open(m, PANEL_WINDOWS);
        mux_windows_panel_opened(m);
    }
    m->dirty = true;
}

void mux_slot_delete(struct mux *m, int number) {
    int z = mux_view_zone(m);
    if (number < 1 || number > 9 || !store_slot(m, z, number, NULL)) return;
    if (mux_slot_number(m) == number) {
        m->layouts.editing_zone = 0; /* Closing must not save the deleted draft. */
        mux_slot_select(m, 0);
    }
}

void mux_slot_swap(struct mux *m, int from, int to, bool whole) {
    int z = mux_view_zone(m);
    if (from < 0 || to < 0 || mux_slot_rank(from) / 36 != z || mux_slot_rank(to) / 36 != z) return;
    int a = mux_slot_rank(from) % 36, b = mux_slot_rank(to) % 36;
    struct bm_layout_slot *view = &m->layouts.view[z];
    *view = bm_slots_project(*view, occupied(m, z));
    if (whole) {
        a -= a % 4;
        b -= b % 4;
        uint8_t tmp = view->wide[a / 4];
        view->wide[a / 4] = view->wide[b / 4];
        view->wide[b / 4] = tmp;
    }
    for (int i = 0; i < (whole ? 4 : 1); i++) {
        uint8_t tmp = view->source[a + i];
        view->source[a + i] = view->source[b + i];
        view->source[b + i] = tmp;
    }
}
