/* console/mux_recovery.c - thin C adapter for Rust-owned post-crash Lost
 * session discovery, ephemeral crash_map.json placement persistence, batch
 * recall, and sudo re-elevation guidance (crates/backmux-app/src/recovery.rs). */
#include "mux.h"
#include "backmux/app_recovery.h"

void mux_recovery_open(struct mux *m) {
    struct backmux_store sys;
    const char *sys_base = NULL;
    memset(&sys, 0, sizeof(sys));
    if (m->store && m->store->kind != STORE_SYSTEM_MANAGED && backmux_init_system_store(&sys) == 0 && sys.base[0]) {
        sys_base = sys.base;
    }
    m->recovery = bm_recovery_open(m->store ? m->store->base : "", sys_base);
}

void mux_recovery_close(struct mux *m) {
    if (m->recovery) {
        bm_recovery_close(m->recovery);
        m->recovery = NULL;
    }
}

void mux_recovery_persist_map(struct mux *m) {
    if (!m->recovery || m->dry) {
        return;
    }
    struct bm_crash_slot slots[MUX_MAX_PANES];
    uint16_t count = 0;
    for (int s = 0; s < MUX_SLOTS && count < MUX_MAX_PANES; s++) {
        const struct pane *p = m->base[s];
        if (!p || p->ended || !p->id[0] || p->machine[0]) {
            continue;
        }
        int r = mux_slot_rank(s);
        struct bm_crash_slot *dst = &slots[count++];
        memset(dst, 0, sizeof(*dst));
        snprintf(dst->id, sizeof(dst->id), "%s", p->id);
        snprintf(dst->name, sizeof(dst->name), "%.*s", (int)(sizeof(dst->name) - 1), p->name);
        dst->zone = (uint8_t)(r / 36);
        dst->window = (uint8_t)((r % 36) / 4);
        dst->subquad = (uint8_t)(r % 4);
        dst->wide = m->wide[mux_slot_window(s)];
    }
    bm_crash_map_save(m->recovery, slots, count);
}

void mux_recovery_startup(struct mux *m) {
    if (!m->recovery || m->dry) {
        return;
    }
    bm_recovery_scan(m->recovery);
    if (bm_recovery_should_auto_open(m->recovery)) {
        m->fl = FL_RECOVERY;
        m->dirty = true;
    }
}

void mux_recovery_open_menu(struct mux *m) {
    if (!m->recovery) {
        return;
    }
    bm_recovery_scan(m->recovery);
    if (bm_recovery_count(m->recovery) == 0) {
        mux_notice(m, "No Lost sessions from prior boots.");
        return;
    }
    m->fl = FL_RECOVERY;
    m->dirty = true;
}

static bool id_in_list(const char *id, char ids[][ID_STR_LEN], uint16_t n) {
    for (uint16_t i = 0; i < n; i++) {
        if (!strcmp(id, ids[i])) {
            return true;
        }
    }
    return false;
}

static void execute_recovery(struct mux *m, bool all_user, const char *sudo_id) {
    uint16_t count = bm_recovery_count(m->recovery);
    char recovered_ids[MUX_MAX_PANES][ID_STR_LEN];
    uint16_t n_rec = 0;
    uint16_t n_ok = 0;
    uint16_t n_fail = 0;
    uint16_t n_sudo = 0;

    for (uint16_t i = 0; i < count; i++) {
        struct bm_recovery_item it;
        if (!bm_recovery_item(m->recovery, i, &it)) {
            continue;
        }
        if ((it.flags & BM_REC_SUDO) != 0) {
            n_sudo++;
            continue;
        }
        bool want = all_user || ((it.flags & BM_REC_SELECTED) != 0);
        if (!want) {
            continue;
        }
        if (!mux_start_again(m, it.id, it.name)) {
            n_fail++;
            continue;
        }
        if (n_rec < MUX_MAX_PANES) {
            snprintf(recovered_ids[n_rec++], ID_STR_LEN, "%.*s", ID_STR_LEN - 1, it.id);
        }
        if ((it.flags & BM_REC_TERMINAL) != 0) {
            int target_slot = -1;
            if (it.prior_slot >= 0 && it.prior_slot < MUX_SLOTS) {
                struct pane *occ = m->base[it.prior_slot];
                if (occ && !id_in_list(occ->id, recovered_ids, n_rec)) {
                    int dst = mux_new_place(m, mux_view_zone(m));
                    if (dst >= 0) {
                        mux_base_put(m, occ, dst);
                    }
                }
                if (!m->base[it.prior_slot]) {
                    target_slot = (int)it.prior_slot;
                }
            }
            if (mux_open_pane_id(m, it.id, it.name, target_slot)) {
                if (target_slot >= 0) {
                    m->wide[mux_slot_window(target_slot)] = it.wide;
                }
            } else if (target_slot >= 0) {
                (void)mux_open_pane_id(m, it.id, it.name, -1);
            }
        }
        n_ok++;
    }
    m->fl = FL_NONE;
    mux_relayout(m);
    if (n_ok > 0 && n_sudo > 0 && sudo_id && sudo_id[0]) {
        mux_notice(m, "Recovered %u session(s)%s (sudo: sudo backmux recall %s)",
                   (unsigned)n_ok, n_fail ? ", some failed" : "", sudo_id);
    } else if (n_ok > 0) {
        mux_notice(m, "Recovered %u session(s)%s",
                   (unsigned)n_ok, n_fail ? ", some failed" : "");
    } else if (n_fail > 0) {
        mux_notice(m, "Failed to recover %u session(s)", (unsigned)n_fail);
    } else if (sudo_id && sudo_id[0]) {
        mux_notice(m, "Requires elevation: sudo backmux recall %s", sudo_id);
    }
    m->dirty = true;
}

static void handle_recovery_action(struct mux *m, uint8_t act, const char *sudo_id) {
    if (act == BM_REC_ACT_CLOSE) {
        m->fl = FL_NONE;
    } else if (act == BM_REC_ACT_DISMISS) {
        m->fl = FL_NONE;
        mux_notice(m, "Dismissed Lost sessions for this boot (Menu -> Recover Lost... to reopen)");
    } else if (act == BM_REC_ACT_SUDO_HINT) {
        if (sudo_id && sudo_id[0]) {
            mux_notice(m, "Requires elevation: sudo backmux recall %s", sudo_id);
        }
    } else if (act == BM_REC_ACT_RECOVER_SELECTED) {
        execute_recovery(m, false, sudo_id);
    } else if (act == BM_REC_ACT_RECOVER_ALL_USER) {
        execute_recovery(m, true, sudo_id);
    }
    m->dirty = true;
}

void mux_recovery_draw(struct mux *m) {
    if (!m->recovery) {
        return;
    }
    uint16_t arows = (uint16_t)(m->arows > 0 ? m->arows : 0);
    uint16_t tcols = (uint16_t)(m->tcols > 0 ? m->tcols : 0);
    uint16_t y = 0, x = 0, h = 0, w = 0;
    bm_recovery_place(m->recovery, arows, tcols, &y, &x, &h, &w);
    mux_draw_frame(m, y, x, h, w, "Recover Lost Sessions", NULL);

    uint16_t count = bm_recovery_count(m->recovery);
    uint16_t sel = bm_recovery_selected_index(m->recovery);
    int inner_w = (int)w - 2;
    int list_rows = (int)h - 4;
    if (list_rows < 1) {
        list_rows = 1;
    }
    comp_fill(m->comp, y + 1, x + 1, inner_w, &ST_BOX_DIM);
    mux_put(m, y + 1, x + 2, inner_w - 2, "Sel Slot Handle          Detail", &ST_BOX_DIM);

    uint16_t first = (int)sel >= list_rows ? (uint16_t)((int)sel - list_rows + 1) : 0;
    for (int i = 0; i < list_rows && (uint16_t)(first + i) < count; i++) {
        uint16_t idx = (uint16_t)(first + i);
        struct bm_recovery_item it;
        if (!bm_recovery_item(m->recovery, idx, &it)) {
            continue;
        }
        bool is_sudo = (it.flags & BM_REC_SUDO) != 0;
        bool is_sel = (it.flags & BM_REC_SELECTED) != 0;
        const struct comp_style *st = idx == sel ? &ST_SEL : &ST_BOX;
        char line[512];
        const char *mark = is_sudo ? "[!]" : (is_sel ? "[x]" : "[ ]");
        const char *badge = is_sudo ? "[sudo] " : "";
        snprintf(line, sizeof(line), "%s %-4s %-15.15s %s%.200s %.120s",
                 mark, it.slot_label, it.name, badge,
                 it.cwd[0] ? it.cwd : "-",
                 it.workload[0] ? it.workload : "");
        comp_fill(m->comp, y + 2 + i, x + 1, inner_w, st);
        mux_put(m, y + 2 + i, x + 2, inner_w - 2, line, st);
    }

    if (h >= 4) {
        char hint[192] = "";
        size_t hlen = bm_recovery_sudo_hint(m->recovery, hint, sizeof(hint));
        const char *footer = (hlen > 0 && hint[0])
            ? hint
            : "Space toggle  a all  Enter recover  d dismiss  Esc close";
        comp_fill(m->comp, y + h - 2, x + 1, inner_w, &ST_BOX_DIM);
        mux_put(m, y + h - 2, x + 2, inner_w - 2, footer, &ST_BOX_DIM);
    }
}

void mux_recovery_key(struct mux *m, const unsigned char *k, size_t n) {
    if (!m->recovery) {
        m->fl = FL_NONE;
        return;
    }
    char sudo_id[ID_STR_LEN] = "";
    uint8_t act = bm_recovery_key(m->recovery, k, n, sudo_id, sizeof(sudo_id));
    handle_recovery_action(m, act, sudo_id);
}

void mux_recovery_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (!m->recovery || release || (b & 96) != 0) {
        return;
    }
    uint16_t arows = (uint16_t)(m->arows > 0 ? m->arows : 0);
    uint16_t tcols = (uint16_t)(m->tcols > 0 ? m->tcols : 0);
    char sudo_id[ID_STR_LEN] = "";
    uint8_t act = bm_recovery_click(m->recovery, (uint16_t)row, (uint16_t)col, arows, tcols,
                                    sudo_id, sizeof(sudo_id));
    handle_recovery_action(m, act, sudo_id);
}
