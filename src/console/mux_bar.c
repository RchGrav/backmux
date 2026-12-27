/* console/mux_bar.c - thin C blit/click adapter over Rust-owned bm_bar
 * (crates/backmux-app/src/bar.rs). All ordering, Left/Right Button Manager
 * visibility, inward stacking, shortening, and dropping live in Rust. */
#include "mux.h"
#include "mux_fx.h"
#include "backmux/app_features.h"

_Static_assert(sizeof(struct bm_bar_item_in) == 12, "bm_bar_item_in ABI size");
_Static_assert(sizeof(struct bm_bar_item_out) == 10, "bm_bar_item_out ABI size");

struct bar_item {
    char full[176], brief[48];
    uint8_t btn_id, group, rank, brief_rank, payload;
    const struct comp_style *st;
    enum bar_act act;
};

static const struct pane *pane_by_id(const struct mux *m, const char *id) {
    if (!id || !id[0]) return NULL;
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i] && !strcmp(m->base[i]->id, id)) return m->base[i];
    return NULL;
}

static bool has_agent(const struct mux *m) {
    for (int i = 0; i < MUX_SLOTS; i++) {
        const struct pane *p = m->base[i];
        if (p && !p->ended && !p->detach_ms && *mux_pane_harness(p)) return true;
    }
    return false;
}

static void draw_bar(struct mux *m, bool try_drain) {
    int row = m->trows - 1;
    comp_fill(m->comp, row, 0, m->tcols, &ST_BAR);
    struct bar_item it[MUX_BAR_ITEMS];
    int n = 0;
#define ITEM(bid, g, r, s, a, pl) do { \
    if (n < MUX_BAR_ITEMS) { \
        memset(&it[n], 0, sizeof(it[n])); \
        it[n].btn_id = (bid); it[n].group = (g); it[n].rank = (r); it[n].brief_rank = (r); \
        it[n].st = (s); it[n].act = (a); it[n].payload = (pl); \
        b = &it[n++]; \
    } else b = &it[MUX_BAR_ITEMS - 1]; \
} while (0)
    struct bar_item *b;

    /* Non-optional far-left anchor: ' ≡ ' Menu (green while zoomed). */
    const struct comp_style *menu_st = m->fl == FL_MENU ? &ST_BTN_ON : mux_is_zoomed(m) ? &ST_BTN_ZOOM : &ST_BTN_OFF;
    ITEM(BM_BTN_NONE, 0, 99, menu_st, BA_MENU, 0);
    strcpy(b->full, " \xe2\x89\xa1 ");

    /* Optional counters (grouped under BM_BTN_COUNTERS). */
    ITEM(BM_BTN_COUNTERS, 0, 9, &ST_CNT_TTY, BA_TTY, 0);
    snprintf(b->full, sizeof(b->full), "[%d]", m->n_tty);
    ITEM(BM_BTN_COUNTERS, 0, 7, &ST_CNT_SCROLL, BA_SCROLL, 0);
    snprintf(b->full, sizeof(b->full), "[%d]", m->n_scroll);
    ITEM(BM_BTN_COUNTERS, 0, 6, &ST_CNT_ENDED, BA_ENDED, 0);
    snprintf(b->full, sizeof(b->full), "[%d]", m->n_ended);

    /* Optional Chat handle (right-click renameable via PROMPT_CHAT; BM-40 cancelled). */
    bool automatic = bm_bar_auto_chat(m->bar);
    if (m->chat && m->me[0] && m->prompt == PROMPT_CHAT) {
        ITEM(BM_BTN_CHAT, 0, 12, m->in_fresh ? &ST_NB_FRESH : &ST_NB_EDIT, BA_CHAT, 1);
        snprintf(b->full, sizeof(b->full), " %-12s ", m->in);
    } else if (m->chat && m->me[0] && (!automatic || has_agent(m) || chat_visible(m->chat) || chat_unread(m->chat))) {
        bool open = chat_visible(m->chat);
        int unread = open ? 0 : chat_unread(m->chat);
        ITEM(BM_BTN_CHAT, 0, 10, open ? &ST_BTN_CHAT : unread ? &ST_BTN_UNREAD : &ST_BTN_OFF, BA_CHAT, 1);
        b->brief_rank = strlen(m->me) > 9 ? 5 : 9;
        if (automatic) {
            if (unread) snprintf(b->full, sizeof(b->full), " Chat %d ", unread);
            else strcpy(b->full, " Chat ");
        } else if (unread) {
            snprintf(b->full, sizeof(b->full), " %s \xe2\x97\x8f%d ", m->me, unread);
            snprintf(b->brief, sizeof(b->brief), " %.8s \xe2\x97\x8f%d ", m->me, unread);
        } else {
            snprintf(b->full, sizeof(b->full), " %s ", m->me);
            snprintf(b->brief, sizeof(b->brief), " %.8s ", m->me);
        }
    }
    if (m->changes) {
        struct bm_changes_bar cb = bm_changes_bar(m->changes);
        const struct comp_style *cst = cb.open ? &ST_BTN_ON : cb.unread_agents ? &ST_BTN_UNREAD : &ST_BTN_OFF;
        ITEM(BM_BTN_AGENTS, 0, 9, cst, BA_CHANGES, 0);
        b->brief_rank = 6;
        if (cb.unread_agents > 0) {
            snprintf(b->full, sizeof(b->full), " Agents \xe2\x97\x8f%zu ", cb.total_files);
            snprintf(b->brief, sizeof(b->brief), " A\xe2\x97\x8f%zu ", cb.total_files);
        } else if (cb.total_agents > 0) {
            snprintf(b->full, sizeof(b->full), " Agents %zu ", cb.total_agents);
            snprintf(b->brief, sizeof(b->brief), " A%zu ", cb.total_agents);
        } else {
            strcpy(b->full, " Agents ");
            strcpy(b->brief, " A ");
        }
    }
    if (m->todo) {
        struct bm_todo_bar tb = bm_todo_bar(m->todo);
        const struct comp_style *tst = tb.open ? &ST_BTN_ON : tb.attention_count ? &ST_BTN_UNREAD : &ST_BTN_OFF;
        ITEM(BM_BTN_TODO, 0, 9, tst, BA_TODO, 0);
        b->brief_rank = 6;
        if (tb.attention_count > 0) {
            snprintf(b->full, sizeof(b->full), " Todo \xe2\x97\x8f%zu ", tb.attention_count);
            snprintf(b->brief, sizeof(b->brief), " T\xe2\x97\x8f%zu ", tb.attention_count);
        } else if (tb.active_count > 0) {
            snprintf(b->full, sizeof(b->full), " Todo %zu ", tb.active_count);
            snprintf(b->brief, sizeof(b->brief), " T%zu ", tb.active_count);
        } else {
            strcpy(b->full, " Todo ");
            strcpy(b->brief, " T ");
        }
        if (tb.proposal_count > 0 && !bm_bar_btn_visible(m->bar, BM_BTN_TODO)) {
            ITEM(BM_BTN_NONE, 0, 10, &ST_BTN_UNREAD, BA_TODO, 1);
            b->brief_rank = 8;
            snprintf(b->full, sizeof(b->full), " Proposals \xe2\x97\x8f%zu ", tb.proposal_count);
            snprintf(b->brief, sizeof(b->brief), " P\xe2\x97\x8f%zu ", tb.proposal_count);
        }
    }
    ITEM(BM_BTN_INFO, 0, 9, g_info ? &ST_BTN_INFO : &ST_BTN_OFF, BA_INFO, 0);
    b->brief_rank = 7;
    strcpy(b->full, " Info ");
    strcpy(b->brief, " i ");

    ITEM(BM_BTN_EFFECTS, 0, 6, m->fl == FL_FX ? &ST_BTN_ON : &ST_BTN_OFF, BA_EFFECTS, 0);
    strcpy(b->full, " Effects ");
    strcpy(b->brief, "FX");
    ITEM(BM_BTN_VAULT, 2, 3, &ST_BTN_OFF, BA_VAULT, 0);
    strcpy(b->full, " Vault ");
    strcpy(b->brief, "V");
    ITEM(BM_BTN_SERVER, 2, 3, m->web_win.open ? &ST_BTN_ON : &ST_BTN_OFF, BA_SERVER, 0);
    strcpy(b->full, " Server ");
    strcpy(b->brief, "S");

    /* Hideable Braille pair (on by default), kept right of optional Left items. */
    int zone = mux_view_zone(m);
    bool z_view[9] = {false}, in_view[MUX_MAX_WINDOWS] = {false};
    z_view[zone] = true;
    int vw = mux_view_w(m);
    for (int q = 0; q < vw * mux_view_h(m); q++)
        in_view[mux_slot_window((m->vy + q / vw) * MUX_MAP + m->vx + q % vw) % 9] = true;
    static const unsigned bit[2][3] = {{0x01, 0x02, 0x04}, {0x08, 0x10, 0x20}};
    for (int map = 0; map < 2; map++) {
        if (map == 1) {
            unsigned mask = bm_slots_mask(m->layouts.bank, zone);
            for (int number = 1; number <= 9; number++) {
                if (!(mask & (1u << number))) continue;
                bool selected = mux_slot_number(m) == number;
                ITEM(BM_BTN_WINDOWS, 0, 98, selected ? &ST_WIN_CUR : &ST_WIN, BA_LAYOUT, number);
                snprintf(b->full, sizeof(b->full), "%d", number);
            }
        }
        const bool *lit = map == 0 ? in_view : z_view;
        unsigned dots[2] = {0, 0};
        for (int w = 0; w < 9; w++)
            if (lit[w]) dots[(w % 3) / 2] |= bit[(w % 3) % 2][w / 3];
        bool open = mux_panel_lit(m, map == 0 ? PANEL_WINDOWS : PANEL_ZONES);
        ITEM(map == 0 ? BM_BTN_WINDOWS : BM_BTN_ZONES, 0, 99, open ? &ST_WIN_CUR : &ST_WIN,
             map == 0 ? BA_WINMAP : BA_ZONEMAP, 1);
        char *o = b->full;
        for (int k = 0; k < 2; k++) o += backmux_utf8_encode(0x2800 + dots[k], o, 4);
        *o = '\0';
    }

    int drain_idx = -1;
    if (try_drain) {
        drain_idx = n;
        ITEM(BM_BTN_DRAIN, 0, 7, &ST_BAR, BA_DRAIN, 1);
        strcpy(b->full, FX_DRAIN_LABEL);
    }
    enum bm_weather_button_state weather = m->fx
        ? bm_weather_button(&m->fx->details, m->fx->fx_enabled && m->fx->fx_weather, m->now) : BM_WX_HIDDEN;
    if (weather != BM_WX_HIDDEN || (m->fx && bm_bar_btn_visible(m->bar, BM_BTN_WEATHER))) {
        const struct bm_weather_details *d = &m->fx->details;
        static const struct comp_style red = {BACKMUX_ATTR_BOLD, 231, 124};
        uint8_t id = d->emergency && !bm_bar_btn_visible(m->bar, BM_BTN_WEATHER) ? BM_BTN_NONE : BM_BTN_WEATHER;
        ITEM(id, 0, 12, weather == BM_WX_PULSE ? &red : m->fl == FL_WEATHER ? &ST_BTN_ON : &ST_BTN_OFF, BA_WEATHER, 1);
        b->brief_rank = 8;
        strcpy(b->full, d->unread ? " ! ALERT " : d->emergency ? " Alert * " : " Weather ");
        strcpy(b->brief, d->unread ? "!WX" : d->emergency ? "WX*" : " WX");
    }

    /* Centered group 1 is strictly reserved for pinned quick-peek zoom terminals. */
    uint8_t bp_count = bm_zoom_bar_count(m->zoom_peek);
    const char *zid = bm_zoom_pane_id(m->zoom_peek);
    for (uint8_t i = 0; i < bp_count && n < MUX_BAR_ITEMS; i++) {
        const char *pid = bm_zoom_bar_at(m->zoom_peek, i);
        if (!pid || !pid[0]) continue;
        const struct pane *p = pane_by_id(m, pid);
        if (!p) continue;
        bool active_zoom = mux_is_zoomed(m) && zid && !strcmp(zid, pid);
        ITEM(BM_BTN_NONE, 1, 10, active_zoom ? &ST_BTN_ZOOM : &ST_BTN_OFF, BA_PINNED_PANE, (uint8_t)i);
        b->brief_rank = 7;
        snprintf(b->full, sizeof(b->full), " %.14s ", p->name);
        snprintf(b->brief, sizeof(b->brief), " %.6s ", p->name);
    }

    /* Left-side shelved windows: 1-click pills when they fit, Shelf (+N) on overflow. */
    uint8_t shelf_n = m->floats ? bm_float_shelf_count(m->floats) : 0;
    int shelf_base_n = n;
    if (shelf_n > 0) {
        for (uint8_t i = 0; i < shelf_n && n < MUX_BAR_ITEMS; i++) {
            uint8_t fid = bm_float_shelf_id_at(m->floats, i);
            const char *lbl = bm_float_shelf_label(fid);
            ITEM(BM_BTN_NONE, 0, 12, &ST_BTN_UNREAD, BA_SHELF_ITEM, fid);
            b->brief_rank = 9;
            snprintf(b->full, sizeof(b->full), " %s ", lbl);
            snprintf(b->brief, sizeof(b->brief), " %.4s ", lbl);
        }
    }

    int cap_mode = (m->comp_cap && bm_has_feature(BM_FEAT_PLAYER)) ? bm_comp_capture_mode(m->comp_cap) : 0;
    if (cap_mode > 0) {
        ITEM(BM_BTN_NONE, 2, 11, &ST_BTN_ON, BA_RECORDS, 0);
        b->brief_rank = 7;
        if (cap_mode == 2) {
            strcpy(b->full, " \xe2\x97\x8f" " Cap Full ");
            strcpy(b->brief, " \xe2\x97\x8f" "Full ");
        } else {
            strcpy(b->full, " \xe2\x97\x8f" " Cap Screen ");
            strcpy(b->brief, " \xe2\x97\x8f" "Scr ");
        }
    }
    if (m->recording_bytes && bm_bar_btn_visible(m->bar, BM_BTN_RECORDS)) {
        char size[24];
        mux_human_bytes(m->recording_bytes, size, sizeof(size));
        ITEM(BM_BTN_NONE, 2, 0, &ST_BAR_DIM, BA_NONE, 98);
        snprintf(b->full, sizeof(b->full), "Saved %s", size);
    }

    bool rec_open = m->fl == FL_MANAGER || (m->records_background && m->records_win.open);
    ITEM(BM_BTN_RECORDS, 2, 6, rec_open ? &ST_BTN_ON : &ST_BTN_OFF, BA_RECORDS, 0);
    b->brief_rank = 8;
    strcpy(b->full, " Records ");
    strcpy(b->brief, " R ");

    ITEM(BM_BTN_MOVE, 2, 5, m->mode == MODE_MOVE ? &ST_MODE : &ST_BTN_OFF, BA_MOVE, 0);
    strcpy(b->full, " Move ");
    strcpy(b->brief, " M ");
    ITEM(BM_BTN_LOCK, 2, 3, mux_pane_locked(m->active) ? &ST_BTN_ON : &ST_BTN_OFF, BA_LOCK, 0);
    strcpy(b->full, " Lock ");
    strcpy(b->brief, " L ");
    ITEM(BM_BTN_SLIDE, 2, 1, g_slide ? &ST_BTN_ON : &ST_BTN_OFF, BA_SLIDE, 0);
    strcpy(b->full, " Slide ");
    strcpy(b->brief, " ~ ");
    ITEM(BM_BTN_EQUAL, 2, 5, m->grid ? &ST_BTN_ON : &ST_BTN_OFF, BA_EQUAL, 0);
    strcpy(b->full, " = ");
    ITEM(BM_BTN_HELP, 2, 6, m->help ? &ST_BTN_ON : &ST_BTN_OFF, BA_HELP, 0);
    strcpy(b->full, " ? ");
    if (m->view_session[0]) {
        ITEM(BM_BTN_NONE, 2, 12, &ST_MODE, BA_STOP_VIEW, 0);
        strcpy(b->full, " Stop sharing ");
        strcpy(b->brief, " Stop share ");
    }
    if (m->sys_total) {
        ITEM(BM_BTN_STATS, 2, 5, &ST_BAR, BA_NONE, 0);
        b->brief_rank = 4;
        if (m->sys_cpu >= 0) snprintf(b->brief, sizeof(b->brief), "%3d%%", m->sys_cpu);
        else strcpy(b->brief, "  --");
        snprintf(b->full, sizeof(b->full), "CPU %s", b->brief);
    }
    if (m->mem_total) {
        char used[16], total[16];
        mux_human_bytes(m->mem_used, used, sizeof(used));
        mux_human_bytes(m->mem_total, total, sizeof(total));
        ITEM(BM_BTN_STATS, 2, 5, &ST_BAR, BA_NONE, 0);
        b->brief_rank = 4;
        snprintf(b->full, sizeof(b->full), "MEM %4s/%s", used, total);
        snprintf(b->brief, sizeof(b->brief), "%4s", used);
    }
    time_t now = time(NULL);
    struct tm tmv;
    if (localtime_r(&now, &tmv)) {
        ITEM(BM_BTN_CLOCK, 2, 2, &ST_BAR_DIM, BA_NONE, 0);
        strftime(b->full, sizeof(b->full), "%H:%M", &tmv);
    }
#undef ITEM

    struct bm_bar_item_in in[MUX_BAR_ITEMS];
    bool dragged = drain_idx >= 0 && m->fx->drain_at >= 0;
    size_t count = 0;
    for (int i = 0; i < n; i++) {
        if (dragged && i == drain_idx) continue;
        in[count++] = (struct bm_bar_item_in){
            .btn_id = it[i].btn_id,
            .group = it[i].group,
            .rank = it[i].rank,
            .brief_rank = it[i].brief_rank,
            .full_w = (uint16_t)mux_text_cols(it[i].full),
            .brief_w = it[i].brief[0] ? (uint16_t)mux_text_cols(it[i].brief) : 0,
            .action = (uint8_t)it[i].act,
            .payload = it[i].payload,
            .slot_index = (uint8_t)i,
        };
    }
    struct bm_bar_item_out out[MUX_BAR_ITEMS];
    size_t placed = bm_bar_layout(m->bar, in, count, (uint16_t)(m->tcols > 0 ? m->tcols : 0),
                                  out, MUX_BAR_ITEMS);
    if (shelf_n > 1) {
        size_t shelf_placed = 0;
        for (size_t i = 0; i < placed; i++)
            if (it[out[i].slot_index].act == BA_SHELF_ITEM) shelf_placed++;
        bool overflow = shelf_placed < shelf_n;
        if (!overflow) {
            struct bm_bar_item_in alt[MUX_BAR_ITEMS];
            struct bar_item alt_it = {0};
            size_t alt_count = 0;
            for (int i = 0; i < n; i++) {
                if ((dragged && i == drain_idx) || it[i].act == BA_SHELF_ITEM) continue;
                alt[alt_count++] = (struct bm_bar_item_in){
                    .btn_id = it[i].btn_id, .group = it[i].group, .rank = it[i].rank,
                    .brief_rank = it[i].brief_rank, .full_w = (uint16_t)mux_text_cols(it[i].full),
                    .brief_w = it[i].brief[0] ? (uint16_t)mux_text_cols(it[i].brief) : 0,
                    .action = (uint8_t)it[i].act, .payload = it[i].payload, .slot_index = (uint8_t)i,
                };
            }
            snprintf(alt_it.full, sizeof(alt_it.full), " Shelf (+%u) ", (unsigned)shelf_n);
            snprintf(alt_it.brief, sizeof(alt_it.brief), " S(+%u) ", (unsigned)shelf_n);
            alt[alt_count++] = (struct bm_bar_item_in){
                .btn_id = BM_BTN_NONE, .group = 0, .rank = 12, .brief_rank = 9,
                .full_w = (uint16_t)mux_text_cols(alt_it.full),
                .brief_w = (uint16_t)mux_text_cols(alt_it.brief),
                .action = BA_SHELF, .payload = 99, .slot_index = (uint8_t)shelf_base_n,
            };
            struct bm_bar_item_out alt_out[MUX_BAR_ITEMS];
            size_t alt_placed = bm_bar_layout(m->bar, alt, alt_count,
                                              (uint16_t)(m->tcols > 0 ? m->tcols : 0),
                                              alt_out, MUX_BAR_ITEMS);
            if (alt_placed > 0 && (placed - shelf_placed) < (alt_placed - 1)) overflow = true;
        }
        if (overflow) {
            n = shelf_base_n;
            struct bar_item *sb = &it[n++];
            memset(sb, 0, sizeof(*sb));
            sb->btn_id = BM_BTN_NONE;
            sb->group = 0;
            sb->rank = 12;
            sb->brief_rank = 9;
            sb->st = m->fl == FL_SHELF ? &ST_BTN_ON : &ST_BTN_UNREAD;
            sb->act = BA_SHELF;
            sb->payload = 99;
            snprintf(sb->full, sizeof(sb->full), " Shelf (+%u) ", (unsigned)shelf_n);
            snprintf(sb->brief, sizeof(sb->brief), " S(+%u) ", (unsigned)shelf_n);
            count = 0;
            for (int i = 0; i < n; i++) {
                if (dragged && i == drain_idx) continue;
                in[count++] = (struct bm_bar_item_in){
                    .btn_id = it[i].btn_id, .group = it[i].group, .rank = it[i].rank,
                    .brief_rank = it[i].brief_rank, .full_w = (uint16_t)mux_text_cols(it[i].full),
                    .brief_w = it[i].brief[0] ? (uint16_t)mux_text_cols(it[i].brief) : 0,
                    .action = (uint8_t)it[i].act, .payload = it[i].payload, .slot_index = (uint8_t)i,
                };
            }
            placed = bm_bar_layout(m->bar, in, count, (uint16_t)(m->tcols > 0 ? m->tcols : 0),
                                   out, MUX_BAR_ITEMS);
        }
    }
    int shelf_anchor = -1;
    for (size_t i = 0; i < placed; i++) {
        enum bar_act a = it[out[i].slot_index].act;
        if ((a == BA_SHELF_ITEM || a == BA_SHELF) && shelf_anchor < 0) shelf_anchor = (int)out[i].x0;
    }
    if (m->floats)
        bm_float_set_shelf_anchor(m->floats, (int16_t)(shelf_anchor >= 0 ? shelf_anchor : 1),
                                  (uint16_t)(row > 0 ? row : 0));
    if (dragged && placed < MUX_BAR_ITEMS) {
        int x = bm_bar_free_spot(out, placed, m->tcols, BM_DRAIN_WIDTH, m->fx->drain_at);
        if (x >= 0)
            out[placed++] = (struct bm_bar_item_out){.x0 = (uint16_t)x, .x1 = (uint16_t)(x + BM_DRAIN_WIDTH),
                                                     .slot_index = (uint8_t)drain_idx};
    }

    if (drain_idx >= 0) {
        bool shown = false;
        for (size_t i = 0; i < placed; i++) {
            if ((int)out[i].slot_index == drain_idx) {
                if (!mux_fx_drain(m, (int)out[i].x0, false)) {
                    draw_bar(m, false);
                    return;
                }
                shown = true;
                break;
            }
        }
        if (!shown) mux_fx_drain(m, 0, false);
    }

    m->nhits = 0;
    for (size_t i = 0; i < placed; i++) {
        const struct bar_item *src = &it[out[i].slot_index];
        bool use_brief = (out[i].flags & BM_BAR_F_BRIEF) != 0;
        const char *t = use_brief && src->brief[0] ? src->brief : src->full;
        int w = (int)out[i].x1 - (int)out[i].x0;
        if (src->act == BA_DRAIN) {
            struct backmux_cell cells[BM_DRAIN_WIDTH];
            mux_fx_drain_cells(m, cells);
            if (m->fx->drain_held) cells[0].ch = '<', cells[BM_DRAIN_WIDTH - 1].ch = '>';
            struct backmux_snapshot bar = {.rows = 1, .cols = BM_DRAIN_WIDTH, .cells = cells};
            comp_blit(m->comp, &bar, row, (int)out[i].x0, 1, w);
        } else {
            mux_put(m, row, (int)out[i].x0, w, t, src->st);
        }
        if (src->act != BA_NONE && m->nhits < MUX_BAR_ITEMS) {
            m->hits[m->nhits++] = (struct bar_hit){(int)out[i].x0, (int)out[i].x1, src->act, (int)src->payload};
        }
    }
}

void mux_draw_bar(struct mux *m, bool effects) {
    bool water = effects && mux_fx_has_water_scene(m);
    bool show = water && bm_bar_btn_visible(m->bar, BM_BTN_DRAIN);
    if (water && !show) mux_fx_drain(m, 0, false);
    draw_bar(m, show);
}

static int hit_x0(const struct mux *m, enum bar_act act) {
    for (int i = 0; i < m->nhits; i++)
        if (m->hits[i].act == act) return m->hits[i].x0;
    return 1;
}

/* DRAIN can be dragged along the bar. A press waits for its release: only
 * a click without a drag opens or closes the outlet. */
void mux_drain_hold(struct mux *m, int col) {
    m->help = false;
    m->fx->drain_held = true;
    m->fx->drain_moved = false;
    m->fx->drain_grab = col - hit_x0(m, BA_DRAIN);
    m->dirty = true;
}

/* True when the held button used this report. */
bool mux_drain_mouse(struct mux *m, int b, int col, bool release) {
    struct mux_fx *f = m->fx;
    if (!f || !f->drain_held) return false;
    bool wheel = (b & 64) != 0, drag = (b & 32) != 0 && (b & 3) != 3;
    if (wheel) return true;
    if (drag && !release) {
        int left = col - f->drain_grab, last = m->tcols - BM_DRAIN_WIDTH;
        left = left > last ? last : left;
        left = left < 0 ? 0 : left;
        if (left != hit_x0(m, BA_DRAIN)) {
            f->drain_moved = true;
            f->drain_at = left;
        }
        m->dirty = true;
        return true;
    }
    /* Any other report ends the drag. A new press or a pointer moving
     * without a button means that the terminal lost the release. */
    f->drain_held = false;
    m->dirty = true;
    if (f->drain_moved) {
        char at[16];
        snprintf(at, sizeof(at), "%d", f->drain_at);
        mux_fx_save_key(m, "fx-drain-at", at);
    } else if (release) {
        mux_bar_click(m, BA_DRAIN, 1);
    }
    return release;
}

void mux_bar_click(struct mux *m, enum bar_act act, int payload) {
    if (act != BA_HELP) m->help_ui.focused = false;
    m->dirty = true;
    switch (act) {
    case BA_LAYOUT: mux_slot_select(m, payload); return;
    case BA_MENU:
        mux_menu_toggle(m, hit_x0(m, BA_MENU));
        return;
    case BA_SHELF:
        mux_shelf_toggle(m, hit_x0(m, BA_SHELF));
        return;
    case BA_SHELF_ITEM:
        mux_floats_unshelve(m, payload, false);
        return;
    case BA_PINNED_PANE: {
        const char *pid = bm_zoom_bar_at(m->zoom_peek, (uint8_t)payload);
        if (pid && pid[0]) {
            struct pane *p = (struct pane *)pane_by_id(m, pid);
            if (p) mux_zoom_pane(m, p);
        }
        return;
    }
    case BA_EFFECTS:
        if (!bm_has_feature(BM_FEAT_FX)) return;
        if (m->fl == FL_FX) m->fl = FL_NONE;
        else mux_fx_menu_open(m, false);
        return;
    case BA_SERVER:
        if (bm_has_feature(BM_FEAT_WEB)) mux_web_toggle(m);
        return;
    case BA_VAULT:
        mux_notice(m, "Vault: run 'backmux vault' or use the CLI");
        return;
    case BA_WEATHER:
        if (m->fl == FL_WEATHER) m->fl = FL_NONE;
        else mux_weather_open(m);
        return;
    case BA_DRAIN:
        for (int i = 0; i < m->nhits; i++)
            if (m->hits[i].act == BA_DRAIN) mux_fx_drain(m, m->hits[i].x0, true);
        return;
    case BA_TTY: case BA_SCROLL: case BA_ENDED:
        m->fl = FL_NONE;
        mux_open_floater(m, FL_MANAGER);
        mux_manager_select_kind(m, act == BA_TTY ? PK_TTY : act == BA_SCROLL ? PK_SCROLL : PK_ENDED);
        return;
    case BA_CHAT:
        m->fl = FL_NONE;
        if (m->chat && chat_visible(m->chat)) chat_put_away(m->chat);
        else mux_chat_key_pressed(m);
        return;
    case BA_CHANGES:
        mux_agents_toggle(m);
        return;
    case BA_TODO:
        if (payload == 1) mux_todo_open_review(m);
        else mux_todo_toggle(m);
        return;
    case BA_STOP_VIEW: (void)mux_command(m, 'V'); return;
    case BA_INFO: (void)mux_command(m, 'i'); return;
    case BA_MOVE:
        if (m->mode == MODE_MOVE) m->mode = MODE_NONE;
        else (void)mux_command(m, 'm');
        return;
    case BA_WINMAP: case BA_ZONEMAP:
        mux_panel_toggle(m, act == BA_WINMAP ? PANEL_WINDOWS : PANEL_ZONES);
        return;
    case BA_LOCK: (void)mux_command(m, '\\'); return;
    case BA_RECORDS:
        if (m->fl == FL_MANAGER || (m->records_background && m->records_win.open)) {
            m->fl = FL_NONE;
            m->records_background = false;
            float_close(&m->records_win);
            if (m->manager) mux_manager_close(m);
        } else {
            (void)mux_command(m, 'r');
        }
        return;
    case BA_EQUAL: (void)mux_command(m, '='); return;
    case BA_SLIDE:
        g_slide = !g_slide;
        if (!g_slide) mux_slide_stop(m);
        mux_fx_save_key(m, "slide", g_slide ? "on" : "off");
        return;
    case BA_HELP:
        m->fl = FL_NONE;
        m->mode = MODE_NONE;
        mux_help_toggle(m);
        return;
    default: return;
    }
}
