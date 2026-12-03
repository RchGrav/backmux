/* console/mux_manager_draw.c - the Record Manager on screen: the list of
 * entries with what each is now, the selected entry's details, and the
 * export dialog. Keys and actions are in mux_manager.c. */
#include "mux_manager.h"

static const char *session_name(const struct backmux_session_item *item, char *display) {
    return item->name[0] ? item->name : backmux_run_id_display(item->id, display);
}

static void run_summary(const struct mux_manager *manager, char *text, size_t size) {
    if (!manager->runs_known) snprintf(text, size, "Run count unavailable");
    else if (!manager->run_count) snprintf(text, size, "No recorded runs");
    else snprintf(text, size, "%" PRIu64 " recorded run%s", manager->run_count, manager->run_count == 1 ? "" : "s");
}

/* The place of the pane that shows this process here, "" when none does. */
static void pane_place(const struct mux *m, const char *id, char out[4]) {
    out[0] = '\0';
    for (int s = 0; s < MUX_SLOTS; s++)
        if (m->base[s] && !strcmp(m->base[s]->id, id)) mux_place_address(s, out);
}

/* One or two words for what the entry is now, for the end of its row. */
static void kind_tag(const struct mux *m, size_t index, char *out, size_t size) {
    const struct mux_manager *manager = m->manager;
    int kind = manager->kinds[index];
    char place[4];
    pane_place(m, manager->items[index].id, place);
    if (kind == PK_TTY) snprintf(out, size, "%s", place[0] ? place : "terminal");
    else if (kind == PK_SCROLL) snprintf(out, size, "running");
    else if (kind == PK_ENDED) snprintf(out, size, "ended");
    else if (kind == MUX_MANAGER_LAYOUT) snprintf(out, size, "layout");
    else out[0] = '\0';
}

static void draw_sessions(struct mux *m, int y, int x, int rows, int width, bool compact) {
    struct mux_manager *manager = m->manager;
    int name_width = width - 15;
    if (compact) {
        char heading[96];
        snprintf(heading, sizeof(heading), " %-*.*s Proc Log Rec", name_width, name_width, "Session");
        mux_put(m, y, x, width, heading, &ST_HEAD);
    } else {
        mux_put(m, y, x, width, m->nlay && !m->panel ? "Sessions and layouts" : "Sessions", &ST_HEAD);
    }
    size_t visible = (size_t)rows, first = manager->selected >= visible ? manager->selected + 1 - visible : 0;
    manager->list_x = x, manager->list_w = width, manager->list_top = y + 1, manager->list_rows = rows;
    manager->list_first = first;
    for (size_t i = 0; i < visible && first + i < manager->count; i++) {
        const struct backmux_session_item *item = &manager->items[first + i];
        char text[160], display[ID_DISPLAY_HEX_LEN + 1];
        const char *name = session_name(item, display);
        const struct comp_style *style = first + i == manager->selected ? &ST_SEL : &ST_BOX;
        if (compact) {
            snprintf(text, sizeof(text), "%c%-*.*s  %c   %c   %c", item->saved ? '*' : ' ', name_width, name_width, name,
                     !item->has_record ? ' ' : item->protected ? '+' : '-',
                     !item->log ? ' ' : item->log_protected ? '+' : '-',
                     !item->recording ? ' ' : item->recording_protected ? '+' : '-');
        } else {
            snprintf(text, sizeof(text), " %s%s", item->saved ? "* " : "", name);
        }
        int row = y + 1 + (int)i;
        comp_fill(m->comp, row, x, width, style);
        int used = mux_put(m, row, x, width, text, style);
        char tag[16];
        kind_tag(m, first + i, tag, sizeof(tag));
        int tag_width = mux_text_cols(tag);
        /* the state at the end of the row, when the name leaves room */
        if (!compact && tag[0] && used + 2 + tag_width < width)
            mux_put(m, row, x + width - 1 - tag_width, tag_width, tag, first + i == manager->selected ? style : &ST_BOX_DIM);
    }
}

/* The selected entry's details, on at most `rows` rows. */
static void draw_selected(struct mux *m, int y, int x, int width, int rows) {
    const struct mux_manager *manager = m->manager;
    const struct backmux_session_item *item = &manager->items[manager->selected];
    char text[320], display[ID_DISPLAY_HEX_LEN + 1], log[16], recording[16];
    const char *name = session_name(item, display);
    snprintf(text, sizeof(text), "%s%s", name, item->saved ? "  [Saved]" : "");
    mux_put(m, y, x, width, text, &ST_HEAD);
    int kind = manager->kinds[manager->selected];
    char place[4];
    pane_place(m, item->id, place);
    if (kind == PK_TTY && place[0]) snprintf(text, sizeof(text), "Running terminal, pane %s", place);
    else snprintf(text, sizeof(text), "%s", kind == PK_TTY ? "Running terminal" : kind == PK_SCROLL ? "Running, no terminal"
                                            : kind == PK_ENDED ? "Ended" : "No process record");
    mux_put(m, y + 1, x, width, text, &ST_BOX);
    run_summary(manager, text, sizeof(text));
    if (item->created_ns > 0) {
        char stamp[40] = "";
        size_t used = strlen(text);
        backmux_format_rfc3339_utc_from_ns(item->created_ns, stamp, sizeof(stamp));
        if (strlen(stamp) >= 19) snprintf(text + used, sizeof(text) - used, ", created %.10s", stamp);
    }
    mux_put(m, y + 2, x, width, text, &ST_BOX_DIM);
    const char *enter = !mux_manager_enter_opens(m) ? (manager->run_count ? "Enter  Play latest run" : NULL)
                        : kind == PK_SCROLL ? "Enter  Open output in a pane"
                        : kind == PK_ENDED ? "Enter  Relaunch (, plays the latest run)"
                        : place[0] ? "Enter  Select its pane" : "Enter  Attach as a pane";
    if (enter) mux_put(m, y + 3, x, width, enter, &ST_KEY);

    mux_put(m, y + 4, x, width, "Purge protection", &ST_HEAD);
    snprintf(text, sizeof(text), "%c  Process     %s", item->has_record ? 'p' : ' ',
             !item->has_record ? "No record" : item->protected ? "Keep" : "Purge allowed");
    mux_put(m, y + 5, x, width, text, &ST_BOX);
    mux_human_bytes(item->log_bytes, log, sizeof(log));
    snprintf(text, sizeof(text), "%c  Log         %-13s  %s", item->log ? 'l' : ' ',
             !item->log ? "No log" : item->log_protected ? "Keep" : "Purge allowed", item->log ? log : "");
    mux_put(m, y + 6, x, width, text, &ST_BOX);
    mux_human_bytes(item->recording_bytes, recording, sizeof(recording));
    snprintf(text, sizeof(text), "%c  Recording   %-13s  %s", item->recording ? 't' : ' ',
             !item->recording ? "No recording" : item->recording_protected ? "Keep" : "Purge allowed", item->recording ? recording : "");
    mux_put(m, y + 7, x, width, text, &ST_BOX);
    mux_put(m, y + 8, x, width, "Purge can remove ended items.", &ST_BOX_DIM);
    mux_put(m, y + 9, x, width, "Purge all can stop running processes.", &ST_BOX_DIM);
    if (!manager->detail.id[0] || rows < 14) return;
    const struct pick *d = &manager->detail;
    snprintf(text, sizeof(text), "Directory  %.200s", d->working);
    mux_put(m, y + 11, x, width, text, &ST_BOX);
    /* the command on two rows, broken at a space when it has one in reach */
    snprintf(text, sizeof(text), "Command    %.120s%s%.180s", d->program, d->args[0] ? " " : "", d->args);
    int length = (int)strlen(text), first = length;
    if (length > width && width > 0) {
        first = width;
        for (int i = width; i > width / 2; i--)
            if (text[i] == ' ') { first = i; break; }
    }
    char head[320];
    snprintf(head, sizeof(head), "%.*s", first, text);
    mux_put(m, y + 12, x, width, head, &ST_BOX);
    if (first < length) mux_put(m, y + 13, x, width, text + first + (text[first] == ' '), &ST_BOX);
}

static void draw_export(struct mux *m, struct comp_want *want) {
    struct mux_manager *manager = m->manager;
    int w = m->tcols > 72 ? 70 : m->tcols - 2;
    if (w < 22 || m->arows < 8) return;
    int y = (m->arows - 8) / 2, x = (m->tcols - w) / 2, width = w - 4;
    enum export_kind kind = manager->export_kind;
    if (manager->export_step == EXPORT_FORMAT) {
        char run[64];
        if (manager->export_run) snprintf(run, sizeof(run), "HTML and MP4 use run %" PRIu64 ".", manager->export_run);
        else snprintf(run, sizeof(run), "HTML and MP4 use the latest run.");
        mux_draw_frame(m, y, x, 8, w, "Export", "Up/Down Select  Enter  Esc");
        const struct backmux_session_item *item = &manager->items[manager->selected];
        mux_put(m, y + 1, x + 2, width, "Choose a file type", &ST_HEAD);
        int row = y + 2;
        for (int i = item->recording ? EXPORT_HTML : EXPORT_LOG; i <= (item->log ? EXPORT_LOG : EXPORT_ARCHIVE); i++) {
            const struct comp_style *style = i == (int)kind ? &ST_SEL : &ST_BOX;
            comp_fill(m->comp, row, x + 2, width, style);
            mux_put(m, row++, x + 2, width, export_choices[i].label, style);
        }
        if (item->recording) mux_put(m, y + 6, x + 2, width, run, &ST_BOX_DIM);
        return;
    }
    bool done = manager->export_step == EXPORT_DONE, saving = manager->export_step == EXPORT_SAVING;
    const char *title = done ? "Export complete" : saving ? "Exporting" : "Save export";
    const char *hint = done ? "Enter Close  Esc" : saving ? "Esc Hide" : "Enter Save  Esc Back";
    mux_draw_frame(m, y, x, 8, w, title, hint);
    mux_put(m, y + 1, x + 2, width, export_choices[kind].label, &ST_HEAD);
    mux_put(m, y + 2, x + 2, width, done ? "Saved file" : "Filename", &ST_BOX);
    const char *path = manager->input[0] ? manager->input : export_choices[kind].filename;
    size_t len = strlen(path);
    if (len >= (size_t)width) {
        path += len - (size_t)width + 1;
        while ((*path & 0xc0) == 0x80) path++;
    }
    if (!saving && !done) comp_fill(m->comp, y + 3, x + 2, width, &ST_NB_EDIT);
    int used = mux_put(m, y + 3, x + 2, width, path, saving || done ? &ST_BOX : &ST_NB_EDIT);
    char cwd[BACKMUX_PATH_MAX], folder[BACKMUX_PATH_MAX + 22];
    if (manager->input[0] != '/' && getcwd(cwd, sizeof(cwd))) {
        snprintf(folder, sizeof(folder), "Current folder: %s", cwd);
        mux_put(m, y + 4, x + 2, width, folder, &ST_BOX_DIM);
    }
    if (saving || done) {
        if (kind <= EXPORT_VIDEO) {
            unsigned percent = done ? 100 : mux_export_percent(m);
            int cells = width - 8, filled = cells * (int)percent / 100;
            char bar[72] = {'['};
            memset(bar + 1, '=', (size_t)filled);
            memset(bar + 1 + filled, ' ', (size_t)(cells - filled));
            snprintf(bar + 1 + cells, sizeof(bar) - 1 - (size_t)cells, "] %u%%", percent);
            mux_put(m, y + 5, x + 2, width, bar, &ST_KEY);
        }
        if (saving) mux_put(m, y + 6, x + 2, width, "Export continues if you close this dialog.", &ST_BOX_DIM);
    } else {
        const char *detail = manager->status[0] ? manager->status : kind == EXPORT_VIDEO ? "Requires FFmpeg with libx264." : "Type a filename or press Enter for the suggestion.";
        mux_put(m, y + 6, x + 2, width, detail, &ST_BOX_DIM);
        want->cursor_row = y + 3;
        want->cursor_col = x + 2 + (manager->input[0] ? used : 0);
        want->cursor_style = 0;
        want->cursor_visible = true;
    }
}

void mux_manager_draw(struct mux *m, struct comp_want *want) {
    struct mux_manager *manager = m->manager;
    want->cursor_visible = false;
    manager->list_rows = 0;
    if (manager->export_step) {
        draw_export(m, want);
        return;
    }
    if (manager->player) {
        if (recording_player_draw(manager->player, m->comp, want, m->arows, m->tcols, m->now) == 0) return;
        recording_player_close(manager->player);
        manager->player = NULL;
        if (manager->playback_only) { m->fl = FL_NONE; return; }
        snprintf(manager->status, sizeof(manager->status), "Could not read the recording.");
    }
    int w = m->tcols > 92 ? 90 : m->tcols - 2, h = m->arows - 2;
    if (w < 22 || h < 7) return;
    int x = (m->tcols - w) / 2;
    if (!manager->count) {
        int y = (m->arows - 4) / 2;
        mux_draw_frame(m, y, x, 4, w, "Record Manager", "Esc Close");
        char name[BACKMUX_PATH_MAX + 16];
        snprintf(name, sizeof(name), "Layout name %s", manager->input);
        mux_put(m, y + 1, x + 2, w - 4, manager->naming ? name : manager->status[0] ? manager->status : "No sessions", &ST_BOX_DIM);
        return;
    }
    bool compact = w < 66 || h < 15, show_legend = compact && h >= 8;
    int reserved = compact ? 6 + show_legend : 5;
    int minimum = compact ? reserved + 1 : h < 18 ? h : 18; /* 18: room for the details' 14 rows */
    if (manager->count < (size_t)(h - reserved)) {
        int needed = (int)manager->count + reserved;
        h = needed < minimum ? minimum : needed;
    }
    int y = (m->arows - h) / 2;
    const char *enter = mux_manager_enter_opens(m) ? "Enter Open" : "Enter Play";
    char hint[64];
    if (!compact) snprintf(hint, sizeof(hint), m->panel ? "Up/Down Select  Esc Close" : "Up/Down Select  n Save layout  Esc Close");
    else snprintf(hint, sizeof(hint), w >= 38 ? "Up/Down Select  %s  Esc" : "%s  Esc", enter);
    mux_draw_frame(m, y, x, h, w, "Record Manager", hint);
    if (compact) {
        draw_sessions(m, y + 1, x + 2, h - reserved, w - 4, true);
        if (show_legend) {
            const char *legend = w >= 36 ? "+ Keep  - Purge allowed  * Saved" : w >= 27 ? "+ Keep  - Purge allowed" : "+ Keep  - Purge";
            mux_put(m, y + h - 5, x + 2, w - 4, legend, &ST_BOX_DIM);
        }
        mux_put(m, y + h - 4, x + 2, w - 4, "p Proc l Log t Rec s Save/unsave", &ST_BOX);
    } else {
        int list_width = (w - 4) * 2 / 5, separator = x + 3 + list_width;
        draw_sessions(m, y + 1, x + 2, h - 5, list_width, false);
        for (int row = y + 1; row <= y + h - 4; row++)
            comp_put(m->comp, row, separator, 0x2502, &ST_FRAME);
        if (mux_manager_on_layout(m)) mux_manager_draw_layout(m, y + 1, separator + 2, w - 7 - list_width);
        else draw_selected(m, y + 1, separator + 2, w - 7 - list_width, h - 4);
    }
    const struct backmux_session_item *item = &manager->items[manager->selected];
    const char *export = item->recording || item->log ? "x Export" : "";
    const char *play = item->recording ? ", Play  " : "";
    char actions[128];
    const char *save = item->saved ? "s Unsave session" : "s Save session";
    if (mux_manager_on_layout(m)) snprintf(actions, sizeof(actions), "Enter Load  s Save over  d Default  n New layout");
    else if (compact) snprintf(actions, sizeof(actions), "%s%s%s", item->has_record ? "r Relaunch  e Edit  " : "", play, export);
    else if (item->has_record) snprintf(actions, sizeof(actions), "%s  r Relaunch  e Edit settings  %s%s", save, play, export);
    else snprintf(actions, sizeof(actions), "%s%s", play, export);
    mux_put(m, y + h - 3, x + 2, w - 4, actions, &ST_BOX);
    if (manager->editing || manager->naming) {
        int used = mux_put(m, y + h - 2, x + 2, w - 4, manager->naming ? "Layout name" : "Setting", &ST_HEAD) + 1;
        used += mux_put(m, y + h - 2, x + 2 + used, w - 4 - used, manager->input, &ST_NB_EDIT);
        want->cursor_row = y + h - 2;
        want->cursor_col = x + 2 + used;
        want->cursor_style = 0;
        want->cursor_visible = want->cursor_col < x + w - 1;
    } else if (manager->status[0]) {
        mux_put(m, y + h - 2, x + 2, w - 4, manager->status, &ST_BOX_DIM);
    } else if (compact) {
        char text[80];
        run_summary(manager, text, sizeof(text));
        mux_put(m, y + h - 2, x + 2, w - 4, text, &ST_BOX_DIM);
    }
}

