#include "mux.h"
#include "play_search.h"
#include "backmux/recording.h"

void play_search_close(struct play_search *s) {
    if (s->watching) backmux_event_watch_close(&s->watch);
    th_search_close(s->worker);
    th_state_destroy(s->exact);
    free(s->map);
    free(s->path);
    *s = (struct play_search){0};
}

/* The run index changes only at run boundaries. Between them a live
 * recording appends to its tail, which is replaced when a chunk seals.
 * Rearm before reading the new range, including after a replacement. */
void play_search_watch(struct play_search *s) {
    if (!s->path) return;
    if (s->watching) {
        backmux_event_watch_close(&s->watch);
        // More than one write can land in the same final beat.
        s->source_changed = true;
    }
    backmux_event_watch_init(&s->watch);
    s->watching = true;
    (void)backmux_event_watch_add_file(&s->watch, -1, s->path);
    size_t n = strlen(s->path);
    if (n < 6 || strcmp(s->path + n - 5, ".runs")) return;
    char file[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(file, sizeof(file), "%.*s.th6.tail", (int)(n - 5), s->path)) return;
    char *tail = strrchr(file, '.');
    *tail = '\0';
    (void)backmux_event_watch_add_file(&s->watch, -1, file);
    *tail = '.';
    if (!backmux_event_watch_add_file(&s->watch, -1, file)) {
        char *slash = strrchr(file, '/');
        if (slash) *slash = '\0';
        (void)backmux_event_watch_add_dir_create(&s->watch, slash ? file : ".");
        if (slash) *slash = '/';
        (void)backmux_event_watch_add_file(&s->watch, -1, file);
    }
}

static void edit(struct play_search *s, int action, const th_hit *hit) {
    if (s->worker) th_search_edit(s->worker, s->query, action, hit, s->height > 0 ? (size_t)s->height : 20, ++s->generation);
}

void play_search_open(struct play_search *s, const char *path, th_scope scope) {
    if (s->worker && scope.row < 0 && !s->open) {
        s->open = true;
        return;
    }
    play_search_close(s);
    s->open = true;
    s->scope = scope;
    if (path && *path) {
        s->path = strdup(path);
        play_search_watch(s);
        s->worker = th_search_open(path, scope);
    }
    edit(s, scope.row < 0 && scope.center == scope.end ? 3 : 0, NULL);
}

static bool land(struct play_search *s) {
    if (!s->worker || s->page.generation != s->generation || s->page.failed ||
        !th_search_row(s->worker, s->page.selected, &s->hit)) return false;
    s->open = false;
    s->landed = true;
    return true;
}

bool play_search_update(struct play_search *s) {
    if (!s->open || !s->worker) return false;
    s->page = th_search_page(s->worker);
    if (!s->pending_enter || s->page.generation != s->generation || !s->page.done) return false;
    s->pending_enter = false;
    return th_search_issue(s->worker) == TH_SEARCH_OK && land(s);
}

bool play_search_key(struct play_search *s, const unsigned char *key, size_t n) {
    if (!s->open || !n) return false;
    s->pending_enter = false;
    if (s->help) { s->help = false; return true; }
    if (key[0] == 6 && s->worker && s->scope.row >= 0) {
        s->scope.row = s->scope.col = -1;
        th_search_source(s->worker, s->scope);
        edit(s, 0, NULL);
        return true;
    }
    if (key[0] == 8) {s->help = true; return true;}
    if (key[0] == 22) {s->quote = true; return true;}

    s->quote = false;
    int action = 0;
    if (key[0] == 27 && n > 1) {
        if (n == 4 && !memcmp(key, "\033[2~", 4)) action = 4;
        else if (n == 4 && !memcmp(key, "\033[3~", 4)) action = 5;
        else switch (key[n - 1]) {
        case 'A': action = -1; break;
        case 'B': action = 1; break;
        case 'H': action = -3; break;
        case 'F': action = 3; break;
        case '~': action = key[2] == '5' ? -2 : key[2] == '6' ? 2 : key[2] == '1' ? -3 : 3; break;
        default: return true;
        }
    } else if (s->going) {
        size_t len = strlen(s->number);
        if (key[0] == 27) s->going = false;
        else if (key[0] == 13) {
            th_hit h = {.line = strtoull(s->number, NULL, 10)};
            edit(s, 7, &h);
            s->going = false;
        } else if (key[0] == 127 && len) s->number[len - 1] = 0;
        else if (key[0] >= '0' && key[0] <= '9' && len + 1 < sizeof(s->number)) {
            s->number[len] = (char)key[0];
            s->number[len + 1] = 0;
        }
        return true;
    } else {
        size_t len = strlen(s->query);
        switch (key[0]) {
        case 27: case 3: s->open = false; return true;
        case 10: case 13:
            if (!land(s) && s->worker && (s->page.generation != s->generation || !s->page.done))
                s->pending_enter = true;
            return true;
        case 7: s->going = true; s->number[0] = 0; return true;
        case 12: s->numbers = !s->numbers; return true;
        case 20: s->stamp = (s->stamp + 1) % 3; return true;
        case 21: s->zone = (s->zone + 1) % 3; return true;
        case 23: s->wrap = !s->wrap; return true;
        case 25: s->source = !s->source; return true;
        case 26: action = 5; break;
        case 18: action = 6; s->query[0] = 0; break;
        case 127:
            if (len) {
                do { --len; } while (len && (s->query[len] & 0xc0) == 0x80);
                s->query[len] = 0;
            } else if (s->page.examples) action = 5;
            break;
        default:
            if (key[0] < 32 || len + n >= sizeof(s->query)) return true;
            memcpy(s->query + len, key, n);
            s->query[len + n] = 0;
        }
    }
    th_hit example;
    const th_hit *selected = NULL;
    if (action == 4 && s->worker && s->page.generation == s->generation &&
        th_search_row(s->worker, s->page.selected, &example)) selected = &example;
    edit(s, action, selected);
    return true;
}

bool play_search_mouse(struct play_search *s, int b, int row, int col) {
    if (!s->open) return false;
    s->pending_enter = false;
    if (s->help) { s->help = false; return true; }
    if (row < s->top || row >= s->top + s->height || col < s->left || col >= s->left + s->width)
        return false;
    if (b & 64) edit(s, b & 1 ? 1 : -1, NULL);
    else if (!(b & 35) && s->worker && s->map && s->page.generation == s->generation) {
        th_hit h;
        if (th_search_row(s->worker, s->map[row - s->top], &h)) edit(s, 4, &h);
    }
    return true;
}

bool play_search_frame(struct play_search *s, th_reader *reader, th_play *play, struct backmux_snapshot *frame,
                       int cols, int rows) {
    if (!s->landed) return false;
    if (!s->exact && th_state_create(&s->exact, 1, 1) != TH_OK) return false;
    return th_search_frame(s->hit, reader, play, s->exact, cols, rows) == TH_OK &&
           backmux_recording_snapshot(s->exact, frame);
}

static void prefix(struct play_search *s, th_hit h, char out[128]) {
    char stamp[64] = "", number[32] = "";
    if (s->stamp) {
        if (s->zone == 2) snprintf(stamp, sizeof(stamp), "%.3fs ", (double)(h.at - s->scope.start) / 1e9);
        else {
            time_t t = (time_t)(h.at / 1000000000);
            struct tm tm;
            if (s->zone ? gmtime_r(&t, &tm) : localtime_r(&t, &tm))
                strftime(stamp, sizeof(stamp), s->stamp == 1 ? "%T " : "%F %T ", &tm);
        }
    }
    if (s->numbers) snprintf(number, sizeof(number), "%llu ", (unsigned long long)h.line);
    snprintf(out, 128, "%s%s%s", stamp, number, s->source ? (h.logical ? "Line " : "Screen ") : "");
}

static size_t fit(const char *text, int width) {
    size_t i = 0, len = strlen(text);
    while (i < len) {
        uint32_t cp;
        size_t n = comp_utf8_next(text + i, len - i, &cp);
        width -= cp < 128 ? 1 : backmux_char_width(cp);
        if (width < 0) break;
        i += n;
    }
    return i;
}

static void search_bar(const struct play_search *s, struct compositor *c, int y, int x, int cols,
                       const char *state, bool absent, const struct comp_style *style) {
    const char *label = s->going ? " Line " : s->scope.row >= 0 ? " History " : " Find ";
    const char *text = s->going ? s->number : s->query;
    char count[48];
    snprintf(count, sizeof(count), "  Exclusions %zu", s->page.examples);
    const char *hints[] = {
        "  Ins hide  Del undo  Enter seek  Ctrl-C close  Ctrl-H help",
        "  Ins hide  Del undo  Enter seek  Ctrl-H help",
        "  Enter seek  Ctrl-H help", "  Ctrl-H help", ""
    };
    const char *region[] = {
        "  Ctrl-F whole recording  Esc close  Ctrl-H help",
        "  Ctrl-F whole recording  Esc close", "  Ctrl-F whole recording", "  Ctrl-F all", ""
    };
    int width = 0;
    for (size_t n = strlen(text), i = 0; i < n;) {
        uint32_t cp;
        i += comp_utf8_next(text + i, n - i, &cp);
        width += cp < 128 ? 1 : backmux_char_width(cp);
    }
    int room = cols - (int)(strlen(label) + strlen(state) + 2);
    int reserve = width < 8 ? width : 8;
    if (absent || room < reserve + (int)strlen(count)) count[0] = 0;
    room -= (int)strlen(count);
    const char **hint = absent ? region : hints;
    int budget = room - (width < room ? width : reserve);
    while (**hint && (int)strlen(*hint) > budget) hint++;
    if (s->help) {
        const char *back = "Press any key to return.";
        comp_text(c, y, x, cols, back, strlen(back), style);
        return;
    }
    room -= (int)strlen(*hint);
    const bool clipped = width > room;
    if (clipped) room--;
    for (size_t n = strlen(text); n && width > room;) {
        uint32_t cp;
        size_t step = comp_utf8_next(text, n, &cp);
        width -= cp < 128 ? 1 : backmux_char_width(cp);
        n -= step;
        text += step;
    }
    char msg[768];
    if (room < 0) snprintf(msg, sizeof(msg), "%s", state);
    else snprintf(msg, sizeof(msg), "%s%s%s  %s%s%s", label, clipped ? "…" : "", text, state, count, *hint);
    comp_text(c, y, x, cols, msg, strlen(msg), style);
}

void play_search_draw(struct play_search *s, struct compositor *c, int y, int x, int rows, int cols,
                      uint64_t at, uint64_t end) {
    if (!s->open || rows < 2 || cols < 2) return;
    if (s->worker) {
        if (s->page.done && s->page.generation == s->generation &&
            (s->source_changed || s->scope.end != end || (s->scope.row >= 0 && s->scope.center != at && !s->landed))) {
            s->source_changed = false;
            s->scope.end = end;
            s->scope.center = at;
            th_search_source(s->worker, s->scope);
            s->page.done = false;
            edit(s, 0, NULL);
        }
    }
    const struct comp_style normal = {0, 252, 234}, focus = {BACKMUX_ATTR_BOLD, 231, 24}, bar = {0, 159, 236};
    uint16_t *b = s->page.bounds;
    s->top = b[0]; s->left = b[1];
    int bottom = b[2] < rows - 2 ? b[2] : rows - 2;
    int right = b[3] < cols - 1 ? b[3] : cols - 1;
    if (!s->page.generation) { bottom = rows - 2; right = cols - 1; }
    bool absent = s->scope.row >= 0 && (!s->page.generation || b[0] == UINT16_MAX);
    if (absent) {
        s->top = 0;
        bottom = -1;
    }
    int height = bottom - s->top + 1;
    s->width = right - s->left + 1;
    if (height < 0 || s->width < 1) height = 0;
    if (height != s->height) {
        free(s->map);
        s->map = height ? calloc((size_t)height, sizeof(*s->map)) : NULL;
        s->height = height;
        edit(s, 0, NULL);
    }
    for (int i = 0; i < height; i++) {
        if (s->map) s->map[i] = SIZE_MAX;
        comp_fill(c, y + s->top + i, x + s->left, s->width, &normal);
    }
    if (s->help) {
        const char *compact[] = {
            "Search controls", "Type to refine", "Backspace to broaden", "Space joins words",
            "Insert or click to exclude",
            "Ctrl-Z undo   Ctrl-R reset", "Ctrl-F whole recording", "Up Down Home End", "Enter seek   Esc close",
            "f returns to results"
        };
        const char *help[] = {
            "Search controls", "Type to refine   Backspace to broaden   Space joins words",
            "Insert or click excludes similar rows   Ctrl-Z undoes the last exclusion",
            "Ctrl-R resets the query and exclusions   Ctrl-G selects a line or row",
            "Up Down PgUp PgDn move   Home selects the first match   End follows the newest",
            "Ctrl-L numbers   Ctrl-T timestamp   Ctrl-U time zone or elapsed",
            "Ctrl-W wrapping   Ctrl-Y source   Enter seeks   Ctrl-C closes   f returns",
            "Ctrl-F switches from region history to the whole recording",
            "Ctrl-P play or pause   Ctrl-B rewind   Ctrl-N forward"
        };
        const char **keys = cols < 78 ? compact : help;
        int count = cols < 78 ? (int)(sizeof(compact) / sizeof(*compact)) : (int)(sizeof(help) / sizeof(*help));
        for (int i = 0; i < rows - 1; i++) {
            comp_fill(c, y + i, x, cols, &normal);
            if (i < count) comp_text(c, y + i, x, cols, keys[i], strlen(keys[i]), &normal);
        }
    }
    int line = s->help ? height : 0;
    for (size_t i = s->wrap ? s->page.selected : 0; s->worker && line < height; i++) {
        th_hit h;
        const char *t = th_search_row(s->worker, i, &h);
        if (!t) break;
        char label[128];
        prefix(s, h, label);
        const struct comp_style *style = i == s->page.selected ? &focus : &normal;
        do {
            int row = y + s->top + line, col = x + s->left;
            if (s->map) s->map[line] = i;
            comp_fill(c, row, col, s->width, style);
            int used = comp_text(c, row, col, s->width, label, strlen(label), style);
            size_t n = fit(t, s->width - used);
            const char *match = s->query[0] ? strstr(t, s->query) : NULL;
            if (match && (size_t)(match - t) + strlen(s->query) <= n) {
                const struct comp_style mark = {BACKMUX_ATTR_BOLD, 222, style->bg};
                used += comp_text(c, row, col + used, s->width - used, t, (size_t)(match - t), style);
                used += comp_text(c, row, col + used, s->width - used, match, strlen(s->query), &mark);
                match += strlen(s->query);
                comp_text(c, row, col + used, s->width - used, match, n - (size_t)(match - t), style);
            } else comp_text(c, row, col + used, s->width - used, t, n, style);
            line++;
            t += n;
            label[0] = 0;
            if (!n) break;
        } while (s->wrap && *t && line < height);
    }
    const bool waiting = !s->page.done || s->page.generation != s->generation;
    const char *state = !s->worker ? "Unavailable" : s->pending_enter ? "Seeking" : waiting ? "Searching" :
        s->page.failed ? "Read error" : absent ? "No region" : !s->page.count ? "No matches" : "Ready";
    if (s->worker && !waiting && !s->page.failed && !absent) {
        switch (th_search_issue(s->worker)) {
        case TH_SEARCH_MISSING: state = "Match unavailable"; break;
        case TH_SEARCH_NO_TERMS: state = "No words to exclude"; break;
        case TH_SEARCH_LIMIT: state = "Limit 8  Ctrl-Z undo"; break;
        case TH_SEARCH_NO_EXAMPLES: state = "Nothing to undo"; break;
        }
    }
    comp_fill(c, y + rows - 1, x, cols, &bar);
    search_bar(s, c, y + rows - 1, x, cols, state, absent, &bar);
}
