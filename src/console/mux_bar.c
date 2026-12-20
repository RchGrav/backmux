/* console/mux_bar.c - the bar along the bottom: its items, how they shorten
 * and drop on a narrow terminal, and what a click on each does. */
#include "mux.h"
#include "mux_fx.h"

/* ---- the bar -------------------------------------------------------------
 * Every item has a full and a short form and a rank. When the terminal is
 * too narrow, items go to their short forms, least useful first, and then
 * the least useful go altogether - so what is left is always whole. */
struct bar_item {
    char full[176], brief[48];
    int rank;       /* higher stays longer before dropping */
    int brief_rank; /* higher stays in full form longer before shortening */
    int group;      /* 0 left, 1 middle, 2 right */
    const struct comp_style *st;
    enum bar_act act;
    bool use_brief, gone;
};

static int bar_width(const struct bar_item *it, int n) {
    int w = 2, last = -1; /* a margin each end */
    for (int i = 0; i < n; i++) {
        if (it[i].gone) continue;
        w += mux_text_cols(it[i].use_brief ? it[i].brief : it[i].full);
        if (last >= 0) w += it[i].group == last ? 1 : 3; /* a space within a group, more between */
        last = it[i].group;
    }
    return w;
}

static void draw_bar(struct mux *m, bool try_drain) {
    int row = m->trows - 1;
    comp_fill(m->comp, row, 0, m->tcols, &ST_BAR);
    struct bar_item it[MUX_BAR_ITEMS];
    int n = 0;
#define ITEM(g, r, s, a) (memset(&it[n], 0, sizeof(it[n])), it[n].group = (g), it[n].rank = (r), it[n].brief_rank = (r), \
                          it[n].st = (s), it[n].act = (a), &it[n++])
    struct bar_item *b;
    /* far left: the view's size, " 2x2 " (a click opens the zoom bar);
     * green while the active pane is zoomed. Why always there: the bar
     * never shifts, and a zoom shows where it can be undone. */
    b = ITEM(0, 11, mux_is_zoomed(m) ? &ST_BTN_ZOOM : &ST_BTN_OFF, BA_SIZE);
    mux_zoom_size_label(m, b->full, sizeof(b->full));
    /* left: the counters of running terminals, running processes without a
     * terminal, and ended processes (each opens the Record Manager at the
     * first of its kind), the person's chat, Info */
    b = ITEM(0, 9, &ST_CNT_TTY, BA_TTY);
    snprintf(b->full, sizeof(b->full), "[%d]", m->n_tty);
    b = ITEM(0, 7, &ST_CNT_SCROLL, BA_SCROLL);
    snprintf(b->full, sizeof(b->full), "[%d]", m->n_scroll);
    b = ITEM(0, 6, &ST_CNT_ENDED, BA_ENDED);
    snprintf(b->full, sizeof(b->full), "[%d]", m->n_ended);
    if (m->chat && m->me[0] && m->prompt == PROMPT_CHAT) {
        /* a new chat name being typed (mux_keys.c): room for it, and the
         * cursor is drawn by mux_draw.c */
        b = ITEM(0, 12, m->in_fresh ? &ST_NB_FRESH : &ST_NB_EDIT, BA_CHAT);
        snprintf(b->full, sizeof(b->full), " %-12s ", m->in);
    } else if (m->chat && m->me[0]) {
        bool open = chat_visible(m->chat);
        int unread = open ? 0 : chat_unread(m->chat);
        b = ITEM(0, 10, open ? &ST_BTN_CHAT : unread ? &ST_BTN_UNREAD : &ST_BTN_OFF, BA_CHAT);
        b->brief_rank = strlen(m->me) > 9 ? 5 : 9;
        if (unread) {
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
        b = ITEM(0, 9, cst, BA_CHANGES);
        b->brief_rank = 6;
        if (cb.unread_agents > 0) {
            snprintf(b->full, sizeof(b->full), " Agents \xe2\x97\x8f%zu ", cb.total_files);
            snprintf(b->brief, sizeof(b->brief), " A\xe2\x97\x8f%zu ", cb.total_files);
        } else if (cb.total_agents > 0) {
            snprintf(b->full, sizeof(b->full), " Agents %zu ", cb.total_agents);
            snprintf(b->brief, sizeof(b->brief), " A%zu ", cb.total_agents);
        } else {
            snprintf(b->full, sizeof(b->full), " Agents ");
            snprintf(b->brief, sizeof(b->brief), " A ");
        }
    }
    if (m->todo) {
        struct bm_todo_bar tb = bm_todo_bar(m->todo);
        const struct comp_style *tst = tb.open ? &ST_BTN_ON : tb.attention_count ? &ST_BTN_UNREAD : &ST_BTN_OFF;
        b = ITEM(0, 9, tst, BA_TODO);
        b->brief_rank = 6;
        if (tb.attention_count > 0) {
            snprintf(b->full, sizeof(b->full), " Todo \xe2\x97\x8f%zu ", tb.attention_count);
            snprintf(b->brief, sizeof(b->brief), " T\xe2\x97\x8f%zu ", tb.attention_count);
        } else if (tb.active_count > 0) {
            snprintf(b->full, sizeof(b->full), " Todo %zu ", tb.active_count);
            snprintf(b->brief, sizeof(b->brief), " T%zu ", tb.active_count);
        } else {
            snprintf(b->full, sizeof(b->full), " Todo ");
            snprintf(b->brief, sizeof(b->brief), " T ");
        }
    }
    b = ITEM(0, 9, g_info ? &ST_BTN_INFO : &ST_BTN_OFF, BA_INFO);
    b->brief_rank = 7;
    snprintf(b->full, sizeof(b->full), " Info ");
    if (!m->first_run_hint) snprintf(b->brief, sizeof(b->brief), " i ");
    /* Where the view is, pinned next to Info so changing windows or load
     * never shifts it: two 3x3 braille maps, the windows in view on the left
     * and the zone on the right. A click on the left one opens or closes
     * the Window Panel, on the right one Terminal zones (mux_panels.c);
     * a map is lit while its panel is open. */
    int zone = mux_view_zone(m);
    bool z_view[9] = {false}, in_view[MUX_MAX_WINDOWS] = {false};
    z_view[zone] = true;
    int vw = mux_view_w(m);
    for (int q = 0; q < vw * mux_view_h(m); q++) in_view[mux_slot_window((m->vy + q / vw) * MUX_MAP + m->vx + q % vw) % 9] = true;
    static const unsigned bit[2][3] = {{0x01, 0x02, 0x04}, {0x08, 0x10, 0x20}};
    for (int map = 0; map < 2; map++) {
        const bool *lit = map == 0 ? in_view : z_view;
        unsigned dots[2] = {0, 0};
        for (int w = 0; w < 9; w++)
            if (lit[w]) dots[(w % 3) / 2] |= bit[(w % 3) % 2][w / 3];
        bool open = mux_panel_lit(m, map == 0 ? PANEL_WINDOWS : PANEL_ZONES);
        b = ITEM(0, 8, open ? &ST_WIN_CUR : &ST_WIN, map == 0 ? BA_WINMAP : BA_ZONEMAP);
        char *o = b->full;
        for (int k = 0; k < 2; k++) o += backmux_utf8_encode(0x2800 + dots[k], o, 4);
        *o = '\0';
    }
    struct bar_item *drain = NULL;
    if (try_drain) {
        drain = ITEM(0, 7, &ST_BAR, BA_DRAIN);
        strcpy(drain->full, FX_DRAIN_LABEL);
    }
    enum bm_weather_button_state weather = m->fx
        ? bm_weather_button(&m->fx->details, m->fx->fx_enabled && m->fx->fx_weather, m->now) : BM_WX_HIDDEN;
    if (weather != BM_WX_HIDDEN) {
        const struct bm_weather_details *d = &m->fx->details;
        static const struct comp_style red = {BACKMUX_ATTR_BOLD, 231, 124};
        bool pulse = weather == BM_WX_PULSE;
        b = ITEM(0, 12, pulse ? &red : m->fl == FL_WEATHER ? &ST_BTN_ON : &ST_BTN_OFF, BA_WEATHER);
        b->brief_rank = 8;
        strcpy(b->full, d->unread ? " ! ALERT " : d->emergency ? " Alert * " : " Weather ");
        strcpy(b->brief, d->unread ? "!WX" : d->emergency ? "WX*" : " WX");
    }
    b = ITEM(0, 6, m->fl == FL_FX ? &ST_BTN_ON : &ST_BTN_OFF, BA_EFFECTS);
    strcpy(b->full, " Effects ");
    strcpy(b->brief, "FX");
    /* Fit the controls first so changing the active process or starting
     * a recording cannot move the buttons. */
    struct bar_item *active = NULL, *recording = NULL;
    if (!mux_info_on(m) && m->active) {
        char at[BACKMUX_LABEL_MAX];
        mux_position_label(m, m->active, at);
        active = ITEM(0, 0, &ST_WIN_CUR, BA_NONE);
        active->gone = true;
        snprintf(active->full, sizeof(active->full), " %s %.24s ", at, m->active->name);
        snprintf(active->brief, sizeof(active->brief), " %s ", at);
    }
    if (m->first_run_hint) {
        char key[16];
        mux_key_label(m->prefix, key);
        b = ITEM(1, 11, &ST_WIN_CUR, BA_NONE);
        snprintf(b->full, sizeof(b->full), "%s /: agents and setup", key);
    }
    if (m->recording_bytes) {
        char size[24];
        mux_human_bytes(m->recording_bytes, size, sizeof(size));
        recording = ITEM(2, 0, &ST_BAR_DIM, BA_NONE);
        recording->gone = true;
        snprintf(recording->full, sizeof(recording->full), "REC %s", size);
    }
    /* the Record Manager: highlighted while it is open */
    b = ITEM(2, 6, m->fl == FL_MANAGER ? &ST_BTN_ON : &ST_BTN_OFF, BA_RECORDS);
    b->brief_rank = 8;
    snprintf(b->full, sizeof(b->full), " Records ");
    if (!m->first_run_hint) snprintf(b->brief, sizeof(b->brief), " R ");
    /* right: the toggles that act on the focused pane, help, the machine */
    /* Move (Ctrl-Space m): lit while the arrows move the active pane. Why a
     * button and not only the lit ?: the arrows then do not reach the
     * program, and a person who forgot would move a pane when they meant
     * shell history. */
    b = ITEM(2, 5, m->mode == MODE_MOVE ? &ST_MODE : &ST_BTN_OFF, BA_MOVE);
    snprintf(b->full, sizeof(b->full), " Move ");
    snprintf(b->brief, sizeof(b->brief), " M ");
    b = ITEM(2, 3, mux_pane_locked(m->active) ? &ST_BTN_ON : &ST_BTN_OFF, BA_LOCK);
    snprintf(b->full, sizeof(b->full), " Lock ");
    snprintf(b->brief, sizeof(b->brief), " L ");
    b = ITEM(2, 1, g_slide ? &ST_BTN_ON : &ST_BTN_OFF, BA_SLIDE);
    snprintf(b->full, sizeof(b->full), " Slide ");
    snprintf(b->brief, sizeof(b->brief), " ~ ");
    b = ITEM(2, 5, m->grid ? &ST_BTN_ON : &ST_BTN_OFF, BA_EQUAL);
    snprintf(b->full, sizeof(b->full), " = ");
    b = ITEM(2, 6, m->help ? &ST_BTN_ON : &ST_BTN_OFF, BA_HELP); /* highlighted while keyboard help is shown */
    snprintf(b->full, sizeof(b->full), " ? ");
    if (m->view_session[0]) {
        b = ITEM(2, 12, &ST_MODE, BA_STOP_VIEW);
        snprintf(b->full, sizeof(b->full), " Stop sharing ");
        snprintf(b->brief, sizeof(b->brief), " Stop share ");
    }
    if (!m->first_run_hint && m->sys_total) {
        b = ITEM(2, 5, &ST_BAR, BA_NONE);
        b->brief_rank = 4;
        if (m->sys_cpu >= 0) snprintf(b->brief, sizeof(b->brief), "%3d%%", m->sys_cpu);
        else snprintf(b->brief, sizeof(b->brief), "  --");
        memcpy(b->full, "CPU ", 4);
        memcpy(b->full + 4, b->brief, strlen(b->brief) + 1);
    }
    if (!m->first_run_hint && m->mem_total) {
        char used[16], total[16];
        mux_human_bytes(m->mem_used, used, sizeof(used));
        mux_human_bytes(m->mem_total, total, sizeof(total));
        b = ITEM(2, 5, &ST_BAR, BA_NONE);
        b->brief_rank = 4;
        snprintf(b->full, sizeof(b->full), "MEM %4s/%s", used, total);
        snprintf(b->brief, sizeof(b->brief), "%4s", used);
    }
    time_t now = time(NULL);
    struct tm tmv;
    if (localtime_r(&now, &tmv)) {
        b = ITEM(2, 2, &ST_BAR_DIM, BA_NONE);
        strftime(b->full, sizeof(b->full), "%H:%M", &tmv);
    }
#undef ITEM
    /* fit: short forms first, least useful first; then drop the least useful */
    for (int rank = 0; rank <= 12 && bar_width(it, n) > m->tcols; rank++)
        for (int i = 0; i < n && bar_width(it, n) > m->tcols; i++)
            if (it[i].brief_rank == rank && it[i].brief[0]) it[i].use_brief = true;
    for (int rank = 0; rank <= 12 && bar_width(it, n) > m->tcols; rank++)
        for (int i = n - 1; i >= 0 && bar_width(it, n) > m->tcols; i--)
            if (it[i].rank == rank) it[i].gone = true;
    if (active) {
        active->gone = false;
        active->use_brief = bar_width(it, n) > m->tcols;
        active->gone = bar_width(it, n) > m->tcols;
    }
    if (recording) {
        recording->gone = false;
        recording->gone = bar_width(it, n) > m->tcols;
    }
    if (drain && !drain->gone) {
        int left = 1;
        for (struct bar_item *a = it; a < drain; a++)
            if (!a->gone) left += 1 + mux_text_cols(a->use_brief ? a->brief : a->full);
        if (!mux_fx_drain(m, left, false)) {
            draw_bar(m, false);
            return;
        }
    }
    /* left from the left edge, right against the right one, the middle
     * centered between them */
    int wl = 0, wm = 0, wr = 0, cl = 0, cm = 0, cr = 0;
    for (int i = 0; i < n; i++) {
        if (it[i].gone) continue;
        int w = mux_text_cols(it[i].use_brief ? it[i].brief : it[i].full);
        if (it[i].group == 0) wl += w + (cl++ ? 1 : 0);
        else if (it[i].group == 1) wm += w + (cm++ ? 1 : 0);
        else wr += w + (cr++ ? 1 : 0);
    }
    int xl = 1, xr = m->tcols - 1 - wr;
    int xm = xl + wl + ((xr - (xl + wl)) - wm) / 2;
    if (xm < xl + wl + (cl ? 2 : 0)) xm = xl + wl + (cl ? 2 : 0);
    m->nhits = 0;
    int x[3] = {xl, xm, xr};
    for (int i = 0; i < n; i++) {
        if (it[i].gone) continue;
        const char *t = it[i].use_brief ? it[i].brief : it[i].full;
        int g = it[i].group, w = mux_text_cols(t);
        if (it[i].act == BA_DRAIN) {
            struct backmux_cell cells[BM_DRAIN_WIDTH];
            mux_fx_drain_cells(m, cells);
            struct backmux_snapshot bar = {.rows = 1, .cols = BM_DRAIN_WIDTH, .cells = cells};
            comp_blit(m->comp, &bar, row, x[g], 1, w);
        } else mux_put(m, row, x[g], w, t, it[i].st);
        if (it[i].act != BA_NONE && m->nhits < MUX_BAR_ITEMS)
            m->hits[m->nhits++] = (struct bar_hit){x[g], x[g] + w, it[i].act};
        x[g] += w + 1;
    }
}

void mux_draw_bar(struct mux *m, bool effects) {
    draw_bar(m, effects && mux_fx_has_water_scene(m, false));
}

/* A button on the bar: what its key does. */
void mux_bar_click(struct mux *m, enum bar_act act) {
    bool help_was_shown = m->help;
    m->help = false;
    m->dirty = true;
    switch (act) {
    case BA_EFFECTS:
        if (m->fl == FL_FX) m->fl = FL_NONE;
        else mux_fx_menu_open(m, false);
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
    case BA_CHAT: /* the person's name: chat open, or put away */
        m->fl = FL_NONE;
        if (m->chat && chat_visible(m->chat)) chat_put_away(m->chat);
        else mux_chat_key_pressed(m);
        return;
    case BA_CHANGES:
        mux_agents_toggle(m);
        return;
    case BA_TODO:
        mux_todo_toggle(m);
        return;
    case BA_STOP_VIEW: (void)mux_command(m, 'V'); return;
    case BA_INFO: (void)mux_command(m, 'i'); return;
    case BA_MOVE:
        if (m->mode == MODE_MOVE) m->mode = MODE_NONE;
        else (void)mux_command(m, 'm');
        return;
    case BA_WINMAP: case BA_ZONEMAP: /* a map panel, or closes it when it is open */
        mux_panel_toggle(m, act == BA_WINMAP ? PANEL_WINDOWS : PANEL_ZONES);
        return;
    case BA_SIZE: mux_panel_toggle(m, PANEL_ZOOM); return;
    case BA_LOCK: (void)mux_command(m, '\\'); return;
    case BA_RECORDS: /* the Record Manager, as Ctrl-Space r opens it, or closes it when it is open */
        if (m->fl == FL_MANAGER) m->fl = FL_NONE;
        else (void)mux_command(m, 'r');
        return;
    case BA_EQUAL: (void)mux_command(m, '='); return;
    case BA_SLIDE: /* pane slides and movements on or off, kept in config */
        g_slide = !g_slide;
        if (!g_slide) mux_slide_stop(m);
        mux_fx_save_key(m, "slide", g_slide ? "on" : "off");
        return; /* the button shows on or off: no notice repeats it */
    case BA_HELP: /* shows keyboard help, or closes it when it is shown */
        if (help_was_shown) return;
        m->fl = FL_NONE;
        m->mode = MODE_NONE;
        m->help = true;
        return;
    default: return;
    }
}
