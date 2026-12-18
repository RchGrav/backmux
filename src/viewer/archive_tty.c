/* Browse and search the numbered logical lines in a terminal recording. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/log_viewer.h"
#include "archive.h"
#include <poll.h>
#include "viewer.h"

struct archive_view {
    struct archive_search search;
    th_reader *reader;
    struct archive_raw raw;
    const char *title;
    uint64_t selected;
    size_t visible;
    uint64_t *shown;
    char query[VIEWER_FILTER_MAX + 1];
    size_t query_len;
    bool following, timestamps, help, rejected, has_selection, quote_space;
};

static bool refresh(struct archive_view *v) {
    uint64_t first, last;
    if (v->search.stage) return true;
    if (v->reader) {
        if (th_reader_refresh(v->reader) != TH_OK ||
            th_reader_line_range(v->reader, &first, &last) != TH_OK) return false;
    } else if (archive_raw_refresh(&v->raw, &first, &last) != 0) return false;
    v->search.first = first;
    v->search.last = last;
    if (v->following || v->selected < first) v->selected = last;
    return true;
}

static uint64_t ref_at(const struct archive_view *v, size_t index) {
    const struct archive_stage *stage = v->search.stage;
    return stage ? archive_search_ref(stage, index) : v->search.first + (uint64_t)index;
}

static size_t nearest(const struct archive_view *v, size_t count) {
    size_t lo = 0, hi = count;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (ref_at(v, mid) < v->selected) lo = mid + 1;
        else hi = mid;
    }
    if (lo == 0) return 0;
    if (lo == count || v->selected - ref_at(v, lo - 1) <= ref_at(v, lo) - v->selected) return lo - 1;
    return lo;
}

static void draw_text(const char *text, size_t len, size_t cols) {
    size_t end = len < cols ? len : cols;
    /* Stop before any partial UTF-8 sequence at the right edge. */
    while (end < len && end > 0 && ((unsigned char)text[end] & 0xc0) == 0x80) end--;
    size_t at = 0;
    for (size_t i = 0; i < end; i++) {
        unsigned char c = (unsigned char)text[i];
        bool c1 = c == 0xc2 && i + 1 < end && (unsigned char)text[i + 1] >= 0x80 && (unsigned char)text[i + 1] < 0xa0;
        if (c < 0x20 || c == 0x7f || c1) {
            if (i > at) viewer_write_all(STDOUT_FILENO, text + at, i - at);
            viewer_puts(" ");
            if (c1) i++;
            at = i + 1;
        }
    }
    if (end > at) viewer_write_all(STDOUT_FILENO, text + at, end - at);
}

static int draw(struct archive_view *v, enum viewer_key key, size_t rows, size_t cols) {
    size_t page = rows > 3 ? rows - 3 : 1;
    uint64_t *shown = calloc(page, sizeof(*shown));
    if (!shown) return -1;
    archive_search_collect(&v->search);
    pthread_mutex_lock(&v->search.mutex);
    const struct archive_stage *stage = v->search.stage;
    size_t count = stage ? stage->before.count + stage->after.count :
                   v->search.first ? (size_t)(v->search.last - v->search.first + 1) : 0;
    bool done = !stage || stage->done, failed = stage && stage->failed;
    size_t selected = nearest(v, count);
    v->has_selection = count > 0;
    if (count) {
        if (v->following) selected = count - 1;
        if (key == VIEWER_KEY_TOP) selected = 0;
        else if (key == VIEWER_KEY_BOTTOM) selected = count - 1;
        else if (key == VIEWER_KEY_UP || key == VIEWER_KEY_WHEEL_UP) { if (selected) selected--; }
        else if (key == VIEWER_KEY_DOWN || key == VIEWER_KEY_WHEEL_DOWN) { if (selected + 1 < count) selected++; }
        else if (key == VIEWER_KEY_PAGE_UP) selected = selected > page ? selected - page : 0;
        else if (key == VIEWER_KEY_PAGE_DOWN) selected += page < count - 1 - selected ? page : count - 1 - selected;
        v->selected = ref_at(v, selected);
    }
    size_t top = selected > page / 2 ? selected - page / 2 : 0;
    if (count > page && top > count - page) top = count - page;
    size_t visible = count - top < page ? count - top : page;
    free(v->shown);
    v->shown = shown;
    v->visible = visible;
    for (size_t i = 0; i < visible; i++) shown[i] = ref_at(v, top + i);
    pthread_mutex_unlock(&v->search.mutex);

    viewer_frame_begin();
    viewer_puts("\033[H\033[J\033[1m");
    draw_text("Log viewer  ", 12, cols);
    if (cols > 12) draw_text(v->title, strlen(v->title), cols - 12);
    viewer_puts("\033[0m\033[2;1H");
    if (v->query_len) {
        draw_text("Filter: ", 8, cols);
        if (cols > 8) draw_text(v->query, v->query_len, cols - 8);
    }
    if (v->help) {
        const char *const help[] = {
            "Type to filter. Backspace removes the last character.",
            "Space or click excludes lines like the selected line.",
            v->reader ? "Enter opens playback. Esc returns to the results." : "This log has no playback timeline.",
            "Ctrl-V then Space adds a space to the search.",
            "Up Down PgUp PgDn Home End move through matches.",
            v->reader ? "Ctrl-T toggles timestamps. Ctrl-R clears the filter." : "Ctrl-R clears the filter.",
            "Esc closes the viewer.",
        };
        for (size_t i = 0; i < sizeof(help) / sizeof(help[0]) && i < page; i++) {
            char row[24];
            snprintf(row, sizeof(row), "\033[%zu;1H", i + 3);
            viewer_puts(row);
            viewer_put_capped(help[i], cols);
        }
    } else {
        for (size_t i = 0; i < visible; i++) {
            const char *text;
            size_t len, prefix_len = 0;
            char prefix[80], position[30];
            snprintf(position, sizeof(position), "\033[%zu;1H", i + 3);
            viewer_puts(position);
            if (shown[i] == v->selected) viewer_puts("\033[7m");
            if (v->timestamps && v->reader) {
                th_line_info info;
                if (th_get_line_version(v->reader, shown[i], TH_NO_TIME, &info) == TH_OK)
                    prefix_len = backmux_logidx_format_time(info.first_ns / 1000, BACKMUX_TS_DATE, false, prefix, sizeof(prefix));
            }
            if (prefix_len) draw_text(prefix, prefix_len, cols);
            if (prefix_len < cols && v->reader && th_read_line_text(v->reader, shown[i], &text, &len) == TH_OK) {
                draw_text(text, len, cols - prefix_len);
            } else if (!v->reader) {
                char line[8192];
                size_t width = cols < sizeof(line) - 4 ? cols + 4 : sizeof(line);
                if (archive_raw_line(&v->raw, shown[i], line, width, &len) == 0)
                    draw_text(line, len, cols);
            }
            viewer_puts("\033[0m");
        }
    }
    char footer[120], position[30];
    const char *unit = stage ? (count == 1 ? "match" : "matches") : (count == 1 ? "line" : "lines");
    if (v->rejected) snprintf(footer, sizeof(footer), "Cannot change filter");
    else if (failed) snprintf(footer, sizeof(footer), "Search incomplete. A line could not be read.");
    else if (!done) snprintf(footer, sizeof(footer), "Searching  %zu %s so far", count, unit);
    else if (stage && !count) snprintf(footer, sizeof(footer), "No matching lines");
    else snprintf(footer, sizeof(footer), "%zu %s    Ctrl-H Help    Esc Close", count, unit);
    if (rows > 2) {
        snprintf(position, sizeof(position), "\033[%zu;1H\033[7m", rows);
        viewer_puts(position);
        viewer_put_capped(footer, cols);
    }
    viewer_puts("\033[0m");
    return viewer_frame_end();
}

static void pause_exclusions(struct archive_search *search) {
    if (search->stage && !search->stage->query) archive_search_pop(search);
}

static void resume_exclusions(struct archive_view *v) {
    if (v->search.exclusion_count && archive_search_push(&v->search, NULL, v->selected) != 0)
        v->rejected = true;
}

static void exclude_selected(struct archive_view *v) {
    struct archive_search *search = &v->search;
    if (!v->has_selection) return;
    if (search->exclusion_count == BACKMUX_LOG_VIEWER_MAX_EXAMPLES) {
        v->rejected = true;
        return;
    }
    pause_exclusions(search);
    search->exclusions[search->exclusion_count++] = (struct archive_exclusion){.ref = v->selected};
    if (archive_search_push(search, NULL, v->selected) != 0) {
        search->exclusion_count--;
        v->rejected = true;
        resume_exclusions(v);
    }
}

/* A discarded prefix can be reconstructed in one pass. If the reader
 * cannot start, keep the displayed filter consistent with the results. */
static void restore_query(struct archive_view *v) {
    const struct archive_stage *stage = v->search.stage;
    size_t length = stage ? strlen(stage->query) : 0;
    if (v->query_len > length && archive_search_push(&v->search, v->query, v->selected) != 0) {
        v->query_len = length;
        v->query[length] = 0;
        v->rejected = true;
    }
    resume_exclusions(v);
}

static void filter_key(struct archive_view *v, enum viewer_key key, unsigned char ch) {
    if (key == VIEWER_KEY_NONE) return;
    v->rejected = false;
    if (key == VIEWER_KEY_QUOTE) {
        v->quote_space = true;
        return;
    }
    if (v->quote_space && key == VIEWER_KEY_TOGGLE) key = VIEWER_KEY_PRINTABLE, ch = ' ';
    v->quote_space = false;
    if (key == VIEWER_KEY_RESET) {
        while (v->search.stage) archive_search_pop(&v->search);
        v->search.exclusion_count = 0;
        v->query_len = 0;
        v->query[0] = 0;
        (void)refresh(v);
    } else if (key == VIEWER_KEY_TOGGLE) {
        exclude_selected(v);
    } else if (key == VIEWER_KEY_BACKSPACE && v->query_len) {
        pause_exclusions(&v->search);
        do {
            ch = (unsigned char)v->query[--v->query_len];
        } while (v->query_len && (ch & 0xc0) == 0x80);
        v->query[v->query_len] = 0;
        while (v->search.stage && strlen(v->search.stage->query) > v->query_len)
            archive_search_pop(&v->search);
        restore_query(v);
    } else if (key == VIEWER_KEY_PRINTABLE && v->search.first) {
        if (v->query_len >= VIEWER_FILTER_MAX) return;
        pause_exclusions(&v->search);
        v->query[v->query_len] = (char)ch;
        v->query[v->query_len + 1] = 0;
        if (archive_search_push(&v->search, v->query, v->selected) == 0) v->query_len++;
        else {
            v->query[v->query_len] = 0;
            v->rejected = true;
        }
        resume_exclusions(v);
    }
}

/* Raw offsets may move when the index grows. Stop the readers before
 * changing the shared array and reconstruct their stages at the same row. */
static void grow(struct archive_view *v) {
    while (v->search.stage) archive_search_pop(&v->search);
    if (!refresh(v)) { v->rejected = true; return; }
    restore_query(v);
}

int backmux_log_archive_tty(const char *path, const char *title, bool follow, bool plain_output,
                            const struct backmux_view_events *events) {
    if (!isatty(STDIN_FILENO) || !isatty(STDOUT_FILENO)) return 1;
    struct archive_view v = {.title = title, .following = follow, .raw = {.fd = -1}};
    int fd;
    v.reader = viewer_open_archive(path, &fd);
    int rc = -1;
    if (archive_search_init(&v.search, path) != 0) goto close_reader;
    if (!v.reader || (plain_output && !refresh(&v))) {
        if (v.reader) th_reader_close(v.reader), v.reader = NULL;
        if (fd >= 0) close(fd), fd = -1;
        if (!plain_output || archive_raw_open(&v.raw, path) != 0 || !refresh(&v)) {
            rc = 1;
            goto close_search;
        }
        v.search.raw = &v.raw;
    } else if (!plain_output) (void)refresh(&v);
    int watch_fd = -1;
    char archive[BACKMUX_PATH_MAX] = "";
    if (v.reader && strlen(path) > 4)
        (void)backmux_checked_snprintf(archive, sizeof(archive), "%.*s.thst", (int)strlen(path) - 4, path);
    if (follow) {
        watch_fd = events->watch(events->context, v.reader ? fd : v.raw.fd, v.reader ? archive : path);
        (void)refresh(&v);
    } else v.selected = v.search.first;
    struct raw_terminal raw;
    if (viewer_raw_terminal_enter(&raw) == 0) {
        enum viewer_key key = VIEWER_KEY_NONE;
        struct viewer_state size = {0};
        do {
            (void)viewer_refresh_terminal_size(&size);

            rc = draw(&v, key, size.rows ? size.rows : 24, size.cols ? size.cols : 80);
            if (rc != 0) break;
            unsigned char ch;
            struct pollfd fds[] = {{.fd = STDIN_FILENO, .events = POLLIN},
                                   {.fd = v.search.updates[0], .events = POLLIN},
                                   {.fd = watch_fd, .events = POLLIN}};
            key = VIEWER_KEY_NONE;
            int ready = poll(fds, 3, -1);
            if (ready < 0 && errno != EINTR) { rc = -1; break; }
            if (ready <= 0) continue;
            if (fds[1].revents) {
                char signals[512];
                while (read(fds[1].fd, signals, sizeof(signals)) > 0) {}
            }
            if (fds[2].revents) {
                events->drain(events->context);
                grow(&v);
                continue;
            }
            if (!fds[0].revents) continue;
            struct viewer_pointer pointer = {0};
            key = viewer_read_key(&ch, -1, &pointer);
            if (!v.help && key == VIEWER_KEY_POINTER && !pointer.motion && !pointer.release &&
                pointer.row >= 3 && pointer.row - 3 < v.visible) {
                v.selected = v.shown[pointer.row - 3];
                v.following = false;
                key = VIEWER_KEY_TOGGLE;
            }
            if (!v.help && key == VIEWER_KEY_DOWN && ch && v.reader) {
                uint64_t run_id = 0, line_id = 0;
                th_line_info info;
                if (v.has_selection && th_get_line_version(v.reader, v.selected, TH_NO_TIME, &info) == TH_OK) {
                    run_id = info.run_id;
                    line_id = v.selected;
                } else if (!v.has_selection && th_reader_run_count(v.reader, &run_id) == TH_OK && run_id > 0) {
                    line_id = 0;
                }
                if (run_id > 0) {
                    viewer_raw_terminal_leave(&raw);
                    v.rejected = events->play(archive, run_id, line_id) != 0;
                    if (viewer_raw_terminal_enter(&raw) != 0) { rc = -1; break; }
                }
                key = VIEWER_KEY_NONE;
                continue;
            }
            if (v.help && key != VIEWER_KEY_NONE && key != VIEWER_KEY_QUIT) {
                v.help = false;
                key = VIEWER_KEY_NONE;
            } else if (key == VIEWER_KEY_HELP) v.help = true;
            else if (key == VIEWER_KEY_TS_CYCLE) v.timestamps = !v.timestamps;
            else if (key == VIEWER_KEY_SUSPEND) {
                viewer_raw_terminal_leave(&raw);
                raise(SIGTSTP);
                if (viewer_raw_terminal_enter(&raw) != 0) { rc = -1; break; }
            } else {
                if (key == VIEWER_KEY_UP || key == VIEWER_KEY_WHEEL_UP || key == VIEWER_KEY_PAGE_UP || key == VIEWER_KEY_TOP)
                    v.following = false;
                if (key == VIEWER_KEY_BOTTOM) v.following = follow;
                filter_key(&v, key, ch);
            }
        } while (key != VIEWER_KEY_QUIT);
    }
    viewer_raw_terminal_leave(&raw);
close_search:
    free(v.shown);
    archive_search_close(&v.search);
close_reader:
    if (v.reader) th_reader_close(v.reader);
    if (fd >= 0) close(fd);
    archive_raw_close(&v.raw);
    return rc;
}
