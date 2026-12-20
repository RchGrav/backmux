/* Translate a validated application request into existing compositor operations. */
#include "mux.h"
#include "bus.h"
#include "mux_share.h"
#include "mux_approval.h"
#include "backmux/app.h"
#include "backmux/core.h"

static const char *boolean(bool b) { return b ? "true" : "false"; }

void bm_workspace_reply(struct mux *m, int status, const char *text) {
    mux_answer(m, status, text);
}

char *bm_workspace_state(struct mux *m) {
    char *text = NULL;
    size_t size;
    FILE *f = open_memstream(&text, &size);
    if (!f) return NULL;
    fprintf(f, "{\"zone\":%d,\"primary\":%s,\"shared\":%s,\"view\":{\"left\":%d,\"top\":%d,"
               "\"width\":%d,\"height\":%d,\"grid\":%s,\"zoom\":%s,\"dividers\":[",
            mux_view_zone(m) + 1, boolean(m->bus && bus_role(m->bus) == BUS_PRIMARY), boolean(m->bus),
            m->vx % MUX_ZONE, m->vy % MUX_ZONE, mux_view_w(m), mux_view_h(m), boolean(m->grid), boolean(mux_is_zoomed(m)));
    for (int i = 0; !mux_is_zoomed(m) && i < m->ndiv; i++) {
        struct mux_divider *d = &m->div[i];
        fprintf(f, "%s{\"divider\":\"D%d\",\"axis\":\"%s\",\"cell\":%d}", i ? "," : "", i + 1,
                d->across ? "vertical" : "horizontal", d->at);
    }
    fputs("]},\"zones\":[", f);
    for (int z = 0; z < MUX_ZONES; z++) {
        fprintf(f, "%s{\"zone\":%d,\"layout\":", z ? "," : "", z + 1);
        if (*m->zone_layout[z]) {
            fputc('"', f);
            backmux_json_escape(f, m->zone_layout[z]);
            fputc('"', f);
        } else fputs("null", f);
        fputc('}', f);
    }
    fputs("],\"panes\":[", f);
    int count = 0;
    for (int rank = 0; rank < MUX_SLOTS; rank++) {
        int s = mux_rank_slot(rank);
        struct pane *p = m->base[s];
        if (!p) continue;
        char home[4];
        mux_place_address(s, home);
        fprintf(f, "%s{\"home\":\"%sz%c\",\"zone\":%d,\"target\":\"", count++ ? "," : "", home + 1, home[0], rank / 36 + 1);
        backmux_json_escape(f, p->id);
        if (*p->machine) {
            fputc('@', f);
            backmux_json_escape(f, p->machine);
        }
        fputc('"', f);
        if (backmux_valid_id(p->broker)) fprintf(f, ",\"broker\":\"%s\"", p->broker);
        if (p->view_name[0]) {
            fputs(",\"view_name\":\"", f);
            backmux_json_escape(f, p->view_name);
            fputc('"', f);
        }
        fputs(",\"name\":\"", f);
        backmux_json_escape(f, p->name);
        fprintf(f, "\",\"visible\":%s,\"connected\":%s,\"active\":%s,\"locked\":%s,\"axis\":\"%c\",\"rect\":",
                boolean(p->visible), boolean(p->rfd >= 0), boolean(m->active == p), boolean(mux_pane_locked(p)),
                m->wide[mux_slot_window(s)] ? 'H' : 'V');
        if (p->visible) fprintf(f, "{\"col\":%d,\"row\":%d,\"cols\":%d,\"rows\":%d}", p->col,p->row,p->cols,p->rows);
        else fputs("null", f);
        fputc('}', f);
    }
    fputs("]}", f);
    if (fclose(f)) return free(text), NULL;
    return text;
}

static const char *apply(struct mux *m, const struct bm_workspace_change *c) {
    const char *action = c->action, *why = NULL;
    if (mux_approval_active(m)) return "A permission request is open.";
    int z = c->zone < 0 ? mux_view_zone(m) : c->zone;
    if (!strcmp(action, "zone.show")) {
        mux_go_zone(m, z);
    } else if (!strcmp(action, "window.show")) {
        mux_align(m, c->window);
        mux_focus_in_view(m);
    } else if (!strcmp(action, "window.axis")) {
        int w = z * 9 + c->window;
        if (m->wide[w] != c->on) mux_change_edges(m, w);
    } else if (!strcmp(action, "window.swap")) {
        mux_windows_swap(m, c->from, c->to);
        mux_move_layout(m);
        mux_focus_in_view(m);
    } else if (!strcmp(action, "view.set")) {
        if (mux_is_zoomed(m) && (c->width > 0 || c->height > 0)) mux_zoom_exit(m);
        if (c->width > 0 || c->height > 0)
            mux_view_size_set(m, c->width > 0 ? c->width : mux_view_w(m), c->height > 0 ? c->height : mux_view_h(m));
        if (c->grid >= 0 && m->grid != c->grid) mux_adjust_toggle(m);
        mux_view_to(m, c->left < 0 ? m->vx : z % 3 * MUX_ZONE + c->left,
                    c->top < 0 ? m->vy : z / 3 * MUX_ZONE + c->top);
        mux_focus_in_view(m);
    } else if (!strcmp(action, "view.divider")) {
        if (c->divider < 0 || c->divider >= m->ndiv || mux_is_zoomed(m)) return "The divider is unavailable.";
        if (m->grid) mux_adjust_toggle(m);
        mux_split_ratios(m, m->adj_ratio[0], m->adj_ratio[1]);
        mux_band_drag(m, c->divider, c->cell);
        mux_move_layout(m);
    } else if (!strcmp(action, "layout.save")) {
        if (!mux_layout_save_zone(m, c->target, z, &why)) return why ? why : "Cannot save the layout.";
    } else if (!strcmp(action, "layout.load")) {
        if (!backmux_valid_alias(c->target) || (*c->other && !backmux_valid_alias(c->other)))
            return "Invalid layout or machine name.";
        if (!mux_layout_load(m, *c->other ? c->other : NULL, c->target, z, NULL, &why))
            return why ? why : "Cannot load the layout.";
        if (m->layout_partial) return m->layout_result;
    } else {
        int slot = -1;
        struct pane *p = mux_find(m, c->target, &slot, &why);
        if (!p) return why ? why : "No pane occupies that home.";
        if (!strcmp(action, "pane.move") || !strcmp(action, "pane.swap")) {
            int to = -1;
            if (!strcmp(action, "pane.move")) {
                to = mux_parse_position(m, c->other);
                if (to < 0) return "Invalid pane home.";
            } else if (!mux_find(m, c->other, &to, &why))
                return why ? why : "No pane occupies that home.";
            why = mux_base_send(m, p, to);
            if (why) return why;
            mux_move_layout(m);
            mux_focus_in_view(m);
        } else if (!strcmp(action, "pane.focus")) mux_set_focus(m, p);
        else if (!strcmp(action, "pane.lock")) mux_set_locked(p, c->on);
        else if (!strcmp(action, "pane.detach")) {
            if (p->rfd < 0) return "Select the terminal connected to this pane.";
            mux_pane_detach(m, p);
        } else if (!strcmp(action, "pane.zoom")) {
            if (c->on && (!mux_is_zoomed(m) || strcmp(bm_zoom_pane_id(m->zoom_peek), p->id) != 0))
                mux_zoom_pane(m, p);
            else if (!c->on && mux_is_zoomed(m))
                mux_zoom_exit(m);
            if (mux_is_zoomed(m) != c->on) return "This pane cannot zoom.";
        } else return "Unknown workspace action.";
    }
    m->advertise = m->dirty = true;
    return NULL;
}

int bm_workspace_apply(struct mux *m, const struct bm_workspace_change *change, char *why, size_t capacity) {
    if (!strcmp(change->action, "pane.attach")) {
        if (mux_approval_active(m)) {
            snprintf(why, capacity, "A permission request is open.");
            return -1;
        }
        char path[BACKMUX_PATH_MAX];
        struct backmux_run_record record;
        if (backmux_load_record_by_id(m->store->record_dir, change->target, &record, path, sizeof(path))) {
            snprintf(why, capacity, "The process is unavailable in this terminal.");
            return -1;
        }
        bool same = !strcmp(record.execution_id, change->execution);
        backmux_free_run_record(&record);
        if (!same) {
            snprintf(why, capacity, "The process execution changed.");
            return -1;
        }
        int rc = mux_open_request(m, change->target, change->other, true, NULL, NULL, why, capacity);
        if (rc == 0) m->advertise = m->dirty = true;
        return rc;
    }
    const char *error = apply(m, change);
    if (!error) return 0;
    snprintf(why, capacity, "%s", error);
    return -1;
}

static bool is_dir_path(const char *path) {
    struct stat st;
    return path && path[0] && stat(path, &st) == 0 && S_ISDIR(st.st_mode);
}

/* Arm a fresh watch on ~/.config/backmux (and config if present), or on the
 * nearest existing parent directory for subdir creation only so normal $HOME
 * file writes (e.g. shell history) never wake mux, and old macOS vnodes are
 * released before re-arming. */
void mux_arm_config_watch(struct mux *m, const char *home) {
    if (!m) return;
    backmux_event_watch_close(&m->cfg_watch);
    if (!home || !*home) return;
    char bm_dir[BACKMUX_PATH_MAX], cfg_dir[BACKMUX_PATH_MAX], cfg_file[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(bm_dir, sizeof(bm_dir), "%s/.config/backmux", home) == 0 && is_dir_path(bm_dir)) {
        (void)backmux_event_watch_add_dir_create(&m->cfg_watch, bm_dir);
        if (backmux_checked_snprintf(cfg_file, sizeof(cfg_file), "%s/config", bm_dir) == 0)
            (void)backmux_event_watch_add_file(&m->cfg_watch, -1, cfg_file);
        return;
    }
    if (backmux_checked_snprintf(cfg_dir, sizeof(cfg_dir), "%s/.config", home) == 0 && is_dir_path(cfg_dir)) {
        (void)backmux_event_watch_add_dir_subdirs(&m->cfg_watch, cfg_dir, "backmux");
        return;
    }
    if (is_dir_path(home))
        (void)backmux_event_watch_add_dir_subdirs(&m->cfg_watch, home, ".config");
}
