/* console/mux_keys.c - the prefix's commands, the arrows that follow the
 * prefix (select, move), the name prompt, and the pane list's keys. */
#include "mux.h"
#include "backmux/app.h"
#include "backmux/app_features.h"
#include "backmux/platform.h"
#include "mux_links.h"
#include "mux_share.h"
#include "mux_approval.h"
#include "mux_field.h"

static const char *process_name(const struct pane *p) {
    return p->view_name[0] ? p->view_name : p->name;
}

/* A name typed in place: the active pane's (rename, save), or with
 * PROMPT_CHAT the person's chat name, on the bar (a right-click on it). */
void mux_prompt_open(struct mux *m, enum prompt kind) {
    struct pane *p = kind == PROMPT_CHAT ? NULL : m->active;
    if (kind == PROMPT_CHAT ? !m->me[0] : !p || !p->id[0]) return;
    if (p) m->notice_until = 0;
    m->prompt = kind;
    m->prompt_pane = p;
    snprintf(m->in, sizeof(m->in), "%s", p ? process_name(p) : m->me);
    m->in_cur = strlen(m->in);
    m->in_fresh = true; /* the first key typed replaces the name; Enter or Esc keeps it */
    m->dirty = true;
}

struct chat_update {
    bool renamed;
    char error[200];
};

static void chat_result(void *context, const struct bm_config_result *result, const char *message) {
    struct chat_update *update = context;
    update->renamed = result->renamed_from != NULL;
    if (result->error) snprintf(update->error, sizeof(update->error), "%.*s", (int)strcspn(message, "\n"), message);
}

static void chat_name_done(struct mux *m) {
    if (!m->in[0] || !strcmp(m->in, m->me)) return;
    struct chat_update update = {0};
    int rc = bm_config_apply(BM_CONFIG_SET, "chat-name", m->in, NULL, chat_result, &update);
    if (rc && !update.renamed) {
        mux_notice(m, "not renamed: %s", update.error[0] ? update.error : "cannot access settings");
        return;
    }
    m->next_look = 0;
    if (rc) mux_notice(m, "Chat renamed to %s. Retry backmux config set chat-name %s to save it.", m->in, m->in);
    else mux_notice(m, "Your chat name is %s; messages to %s still arrive", m->in, m->me);
}

/* The installed command handles linked machines and a compositor that
 * predates an executable upgrade. Select the path before making a change. */
int mux_edit_pane(const struct mux *m, const struct pane *p, char *name, char *message, size_t size) {
    if (!p->machine[0] && m->store->kind == STORE_USER_LOCAL && backmux_self_exe_unchanged()) {
        int rc = bm_pane_edit(m->store->base, p->id, name, message, size);
        if (rc != EILSEQ) return rc;
    }
    char target[ID_STR_LEN + ALIAS_MAX_LEN + 2];
    mux_links_target(p, target, sizeof(target));
    char *args[] = {name ? "rename" : "save", target, name, NULL};
    int rc = mux_run_self(args, message, size, NULL, 0);
    if (!rc && message && size) message[0] = 0;
    return rc;
}

static void save_pane(struct mux *m, struct pane *p, bool again) {
    char err[200] = "";
    if (mux_edit_pane(m, p, NULL, err, sizeof(err)) != 0)
        mux_notice(m, "not saved: %s", err[0] ? err : "backmux save failed");
    else if (err[0]) mux_notice(m, "%s", err);
    else if (again) mux_notice(m, "Updated the saved launch record.");
    else mux_notice(m, "saved");
}

/* Whether the pane's launch record is saved. */
static bool pane_saved(const struct mux *m, const struct pane *p) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(m->store->record_dir, p->id, &r, path, sizeof(path)) != 0) return false;
    bool saved = r.saved;
    backmux_free_run_record(&r);
    return saved;
}

/* Save applies even when the process name changed in the prompt. */
static void prompt_done(struct mux *m) {
    struct pane *p = m->prompt_pane;
    enum prompt kind = m->prompt;
    m->prompt = PROMPT_NONE;
    m->prompt_pane = NULL;
    if (kind == PROMPT_CHAT) {
        chat_name_done(m);
        return;
    }
    if (!p || mux_base_slot(m, p) < 0) return;
    bool changed = !m->in_fresh && m->in[0] && strcmp(m->in, process_name(p)) != 0;
    char err[200];
    if (changed) {
        if (mux_edit_pane(m, p, m->in, err, sizeof(err)) != 0) {
            mux_notice(m, "not renamed: %s", err[0] ? err : "backmux rename failed");
            return;
        }
        if (p->view_name[0]) {
            snprintf(p->view_name, sizeof(p->view_name), "%s", m->in);
            mux_notice(m, "View renamed. The title shows the broker.");
        } else {
            snprintf(p->name, sizeof(p->name), "%s", m->in);
            if (m->chat && p == m->active) chat_set_screen(m->chat, p->scr, p->name);
        }
        m->advertise = true;
        if (err[0]) mux_notice(m, "%s", err);
        if (kind != PROMPT_SAVE) {
            return;
        }
    }
    if (kind == PROMPT_SAVE) save_pane(m, p, false);
}

/* A pane's name is printable text without spaces. */
static bool name_byte(unsigned char b) {
    return b > 0x20 && b != 0x7f;
}

/* A chat name is letters, digits, - and _ (backmux_valid_alias). */
static bool chat_byte(unsigned char b) {
    return isalnum(b) || b == '-' || b == '_';
}

/* The name is a text field (mux_field.h). It shows the name as it is
 * until a key edits it: a character typed first replaces the whole name,
 * and the other keys of a field (Backspace, the arrows) edit it in place. */
void mux_prompt_key(struct mux *m, const unsigned char *k, size_t n) {
    m->dirty = true;
    if (m->prompt == PROMPT_END) {
        if (n == 1 && (k[0] == '\r' || k[0] == '\n')) mux_end_answer(m, true);
        else if (n == 1 && (k[0] == 27 || k[0] == 3)) mux_end_answer(m, false);
        return;
    }
    if (n == 1 && k[0] == 0x1b) { /* Esc: nothing renamed, nothing saved */
        m->prompt = PROMPT_NONE;
        m->prompt_pane = NULL;
        return;
    }
    if (n == 1 && (k[0] == '\r' || k[0] == '\n')) {
        prompt_done(m);
        return;
    }
    bool (*allowed)(unsigned char) = m->prompt == PROMPT_CHAT ? chat_byte : name_byte;
    if (m->in_fresh && n && allowed(k[0])) {
        m->in[0] = '\0';
        m->in_cur = 0;
    }
    if (mux_field_key(m->in, ALIAS_MAX_LEN, &m->in_cur, k, n, allowed) != FIELD_OTHER) m->in_fresh = false;
}

/* An arrow, plain or with a modifier: 'A' up 'B' down 'C' right 'D' left,
 * *mod xterm's number (1 plain, 2 Shift, 3 Alt, 7 Ctrl-Alt); with letters,
 * h j k l as arrows (H J K L with Shift). 0 if not one. */
char mux_arrow_of(const unsigned char *k, size_t n, int *mod, bool letters) {
    *mod = 1;
    if (n == 3 && k[0] == 0x1b && (k[1] == '[' || k[1] == 'O') && k[2] >= 'A' && k[2] <= 'D') return (char)k[2];
    if (n == 6 && k[0] == 0x1b && k[1] == '[' && k[2] == '1' && k[3] == ';' && k[5] >= 'A' && k[5] <= 'D') {
        *mod = k[4] - '0';
        return (char)k[5];
    }
    if (n == 4 && k[0] == 0x1b && k[1] == 0x1b && (k[2] == '[' || k[2] == 'O') && k[3] >= 'A' && k[3] <= 'D') { /* Esc-prefixed: Alt */
        *mod = 3;
        return (char)k[3];
    }
    if (!letters || n != 1) return 0;
    static const char from[] = "hjklHJKL", to[] = "DBACDBAC";
    const char *hit = strchr(from, k[0]);
    if (!hit || !k[0]) return 0;
    *mod = hit - from >= 4 ? 2 : 1;
    return to[hit - from];
}

static void leave_mode(struct mux *m) {
    m->mode = MODE_NONE;
    mux_help_close(m);
    m->dirty = true;
}

static int window_of_digit(unsigned char c) {
    return c >= '1' && c <= '9' ? c - '1' : -1;
}

/* The view goes to window w (0-8) of the zone in view; the first pane there
 * becomes the active one. */
static void go_to_window(struct mux *m, int w) {
    if (mux_window_count(m, w) == 0) {
        mux_notice(m, "pane %d is empty", mux_window_key(w));
        return;
    }
    mux_align(m, w);
    mux_focus_in_view(m);
}

/* A key while the arrows select (MODE_NAV) or move (MODE_MOVE). True when
 * the key was used. False when it ended the mode and is still to be
 * handled as usual: only arrows, 1-9 while moving, Enter and Esc are used
 * here, so no other key is held back from the program. */
bool mux_mode_key(struct mux *m, const unsigned char *k, size_t n) {
    m->dirty = true;
    mux_help_close(m);
    if (n == 1 && (k[0] == 0x1b || k[0] == '\r' || k[0] == '\n')) {
        leave_mode(m);
        return true;
    }
    int mod = 1;
    char dir = mux_arrow_of(k, n, &mod, false);
    int w = m->mode == MODE_MOVE && n == 1 ? window_of_digit(k[0]) : -1;
    struct pane *f = m->active;
    if ((!dir || mod != 1) && w < 0) {
        leave_mode(m);
        return false;
    }
    if (m->mode == MODE_NAV) {
        struct pane *to = mux_neighbor(m, dir);
        if (to) mux_set_focus(m, to);
        else (void)mux_shift(m, dir);
    } else if (dir) {
        (void)mux_move_pane(m, dir); /* says why when it cannot */
    } else if (!f) {
        mux_notice(m, "no pane here to move");
    } else {
        const char *why = mux_base_to_window(m, f, w);
        if (why) mux_notice(m, "%s", why);
        else {
            mux_relayout(m);
            if (!f->visible) mux_focus_in_view(m); /* sent away: the view stays */
            leave_mode(m);
        }
    }
    return true;
}

/* Handle input for a floating window that is not chat. seq is one byte or
 * one complete escape sequence. */
void mux_floater_key(struct mux *m, const unsigned char *seq, size_t n) {
    bool esc = n == 1 && seq[0] == 0x1b;
    bool up = n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'A';
    bool down = n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'B';
    bool enter = n == 1 && (seq[0] == '\r' || seq[0] == '\n');
    m->dirty = true;
    if (m->fl == FL_MANAGER) {
        mux_manager_key(m, seq, n);
        return;
    }
    if (m->fl == FL_WEATHER) {
        mux_weather_key(m, seq, n);
        return;
    }
    if (m->fl == FL_SCENE) {
        mux_scene_key(m, seq, n);
        return;
    }
    if (m->fl == FL_SPEED) {
        mux_speed_key(m, seq, n);
        return;
    }
    if (m->fl == FL_MENU) {
        mux_menu_key(m, seq, n);
        return;
    }
    if (m->fl == FL_BUTTONS) {
        mux_buttons_key(m, seq, n);
        return;
    }
    if (m->fl == FL_SHELF) {
        mux_shelf_key(m, seq, n);
        return;
    }
    if (esc) {
        m->fl = FL_NONE;
        return;
    }
    switch (m->fl) {
    case FL_JUMP: {
        int rows = mux_pane_total(m);
        if (up && m->pick_sel > 0) m->pick_sel--;
        else if (down && m->pick_sel + 1 < rows) m->pick_sel++;
        else if (enter) {
            for (int r = 0, k = 0; r < MUX_SLOTS; r++) { /* the order the list is drawn in */
                struct pane *p = m->base[mux_rank_slot(r)];
                if (p && k++ == m->pick_sel) mux_set_focus(m, p);
            }
            m->fl = FL_NONE;
        }
        return;
    }
    default:
        return;
    }
}

static void open_floater(struct mux *m, enum floater f, const struct pane *here) {
    if (m->chat && f != FL_NONE) chat_put_away(m->chat); /* the list and the Record Manager are up alone */
    mux_panels_stop(m); /* the map panels are hidden while either is up */
    mux_changes_hide(m);
    mux_todo_hide(m);
    mux_web_hide(m);
    mux_launcher_hide(m);
    /* Attaching from the Record Manager adds
     * a pane: inline, the terminal goes to the alternate screen before the
     * manager draws, so the person's own screen - their lines above the
     * launch, which no pane holds - is never drawn over and comes back as it
     * was on leaving. */
    if (f == FL_MANAGER && m->assumed) mux_go_alt(m);
    m->pick_sel = 0;
    m->fl = f;
    if (f == FL_MANAGER) mux_manager_open(m, here);
    m->dirty = true;
}

void mux_open_floater(struct mux *m, enum floater f) {
    open_floater(m, f, NULL);
}

void mux_pane_detach(struct mux *m, struct pane *p) {
    (void)mux_pane_frame(p, CONSOLE_FRAME_DETACH, NULL, 0);
    p->detach_ms = m->now ? m->now : 1;
}

/* Dispatch a key following the prefix. Return 1 to detach the last pane.
 * Unrecognized command keys are consumed; repeating the prefix forwards it. */
int mux_command(struct mux *m, unsigned char key) {
    /* the active pane, while it is on screen: with an empty zone or window
     * shown, it is elsewhere, and the keys act on nothing out of sight */
    struct pane *f = m->active && m->active->visible ? m->active : NULL;
    bool was_help = m->help, was_help_focused = m->help_ui.focused, was_latched = m->help_ui.latched;
    int was_page = m->help_ui.latched_page;
    mux_help_close(m);
    m->mode = MODE_NONE;
    m->prompt = PROMPT_NONE;
    m->prompt_pane = NULL;
    m->fl = FL_NONE;
    m->dirty = true;
    if (key == m->prefix) { /* the prefix twice: one is the program's, locked or not */
        mux_to_pane(m, &key, 1);
        return 0;
    }
    if (key == m->detach_key) {
        /* Detach acts on the active pane, as every pane key does: the keys go
         * to its broker, as plain attach sends them. The broker closes the
         * connection - the pane lets go and the rest close up; the last one
         * leaves the terminal - or, when an attach runs nested inside that
         * process (backmux attach typed in a shell), hands the keys inward:
         * the innermost attach, the one on screen, lets go first. */
        if (!f) mux_notice(m, "no pane here to detach");
        else mux_pane_detach(m, f);
        return 0;
    }
    switch (key) {
    case 'I':
        mux_image_start(m, false);
        return 0;
    case 'v': /* A terminal emulator can consume Ctrl-V before it reaches the program. */
        if (f && !mux_play_on(m, f) && !mux_scroll_on(m, f)) {
            const unsigned char paste = 0x16;
            (void)mux_pane_send(f, &paste, 1);
        }
        return 0;
    case 'V':
        m->view_session[0] = 0;
        mux_motion_cancel(m);
        mux_notice(m, "Terminal access off.");
        return 0;
    case 'x': /* leave the terminal: every pane lets go, every process keeps running */
        return 1;
    case 'e':
        if (!bm_has_feature(BM_FEAT_FX)) {
            mux_notice(m, "Effects require a full-screen console with FluiTTY effects enabled.");
            return 0;
        }
        if (m->assumed) mux_go_alt(m);
        if (!m->scene.percent) {
            m->scene.percent = 100;
            m->scene.inhabitants = true;
        }
        m->scene.row = 0;
        m->speed_drag = false;
        mux_open_floater(m, FL_SCENE);
        m->dirty = true;
        return 0;
    case 'p':
        m->speed_drag = false;
        mux_open_floater(m, FL_SPEED);
        m->dirty = true;
        return 0;
    case 'c':
        mux_chat_key_pressed(m);
        return 0;
    case 'd':
        if (bm_has_feature(BM_FEAT_AI)) {
            mux_changes_toggle(m);
        } else {
            mux_notice(m, "Agents are not enabled in this build.");
        }
        return 0;
    case 'A':
        if (bm_has_feature(BM_FEAT_AI)) {
            mux_agents_toggle(m);
        } else {
            mux_notice(m, "Agents are not enabled in this build.");
        }
        return 0;
    case 'o':
        if (bm_has_feature(BM_FEAT_AI)) {
            mux_todo_toggle(m);
        } else {
            mux_notice(m, "Todo is not enabled in this build.");
        }
        return 0;
    case 'a':
        mux_approval_authorize_newest(m);
        return 0;
    case '?':
        m->help = was_help;
        m->help_ui.focused = was_help_focused;
        m->help_ui.latched = was_latched;
        m->help_ui.latched_page = was_page;
        if (!m->actions_popup) mux_help_toggle(m);
        return 0;
    case 's': { /* save the zone in view over its layout; with none yet, or a linked machine's, ask for a name */
        const char *why = NULL;
        char name[BACKMUX_AT_MACHINE_MAX];
        snprintf(name, sizeof(name), "%s", m->zone_layout[mux_view_zone(m)]);
        if (!name[0] || strchr(name, '@')) {
            mux_open_floater(m, FL_MANAGER);
            mux_manager_name_layout(m);
        } else if (mux_layout_save(m, name, &why)) {
            mux_notice(m, "saved layout %s", name);
        } else {
            mux_notice(m, "not saved: %s", why ? why : "cannot write it");
        }
        return 0;
    }
    case 'k': /* end the active pane's process: an idle shell at once, else asked first (mux_end.c) */
        if (!f) mux_notice(m, "no process on screen to end");
        else mux_end_ask(m, f);
        return 0;
    case 'S': /* save under a name: the Record Manager asks for the name */
        mux_open_floater(m, FL_MANAGER);
        mux_manager_name_layout(m);
        return 0;
    case 'r': /* the Record Manager: every process record, to attach, start, play, or export */
        mux_open_floater(m, FL_MANAGER);
        return 0;
    case 'R': { /* cycle full-compositor capture: GUI (no effects) -> Full + effects (session) -> Off */
        if (!bm_has_feature(BM_FEAT_PLAYER)) {
            mux_notice(m, "Playback is not enabled in this build.");
            return 0;
        }
        char msg[160] = "";
        (void)bm_comp_capture_cycle(m->comp_cap, m->trows, m->tcols, msg, sizeof(msg));
        if (msg[0]) mux_notice(m, "%s", msg);
        return 0;
    }
    case '[': /* attach a pane, as ] detaches one: the Record Manager at the running terminals */
        mux_open_floater(m, FL_MANAGER);
        mux_manager_select_kind(m, PK_TTY);
        return 0;
    case 'm': /* move the active pane: the arrows a quad, 1-9 to a window */
        if (f) m->mode = MODE_MOVE;
        else mux_notice(m, "no pane here to move");
        return 0;
    case 'h':
        if (f) open_floater(m, FL_MANAGER, f);
        else mux_notice(m, "Select a pane first.");
        return 0;
    case 'f':
        if (!bm_has_feature(BM_FEAT_PLAYER)) {
            mux_notice(m, "Playback is not enabled in this build.");
            return 0;
        }
        if (f) mux_play_find(m);
        return 0;
    case ',': /* open playback for the active pane, going back from the end */
        if (!bm_has_feature(BM_FEAT_PLAYER)) {
            mux_notice(m, "Playback is not enabled in this build.");
            return 0;
        }
        if (f) mux_play_enter(m);
        return 0;
    case 'z': /* the active pane fills the screen, and back */
        mux_zoom_toggle(m);
        return 0;
    case 'Z': /* the zoom bar: the view's width and height */
        mux_panel_toggle(m, PANEL_ZOOM);
        return 0;
    case 'b': /* the bar */
        g_bar = !g_bar;
        mux_relayout(m);
        return 0;
    case 'i': /* Info: the name bars */
        g_info = !g_info;
        mux_relayout(m);
        return 0;
    case 'g': /* go to a pane by name */
        mux_open_floater(m, FL_JUMP);
        return 0;
    case '\r': /* a new pane: your shell, in the first empty window of the zone */
    case '\n':
        mux_new_terminal(m, -1);
        return 0;
    case '/': /* a new pane: Native Agent Launcher picker */
        if (bm_has_feature(BM_FEAT_AI)) {
            mux_launcher_toggle(m);
        } else {
            mux_notice(m, "Agent Launcher is not enabled in this build.");
        }
        return 0;
    case 't':
        mux_panel_toggle(m, PANEL_ZONES);
        return 0;
    case 'n':
        if (f) mux_prompt_open(m, PROMPT_RENAME);
        return 0;
    case ';': /* the first save asks for a name; saved already, it updates at once */
        if (f && pane_saved(m, f)) save_pane(m, f, true);
        else if (f) mux_prompt_open(m, PROMPT_SAVE);
        return 0;
    case '\\':
        if (f) mux_set_locked(f, !mux_pane_locked(f));
        return 0;
    case '=': /* the pure grid, and back to the divider positions (mux_adjust.c) */
        mux_adjust_toggle(m);
        return 0;
    case 'w': /* the Window Panel on or off, as its map on the bar */
        mux_panel_toggle(m, PANEL_WINDOWS);
        return 0;
    default: {
        char tk[16] = "";
        const char *home = backmux_console_home();
        if (home && home[0] && backmux_settings_get(home, "todo-key", tk, sizeof(tk)) == 0 &&
            tk[0] && !tk[1] && key == (unsigned char)tk[0]) {
            if (bm_has_feature(BM_FEAT_AI)) {
                mux_todo_toggle(m);
            } else {
                mux_notice(m, "Todo is not enabled in this build.");
            }
            return 0;
        }
        if (window_of_digit(key) >= 0) go_to_window(m, window_of_digit(key));
        else if (key != 27) mux_notice(m, "Unknown key. Press the prefix and ? for help.");
        return 0;
    }
    }
}
