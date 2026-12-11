/* console/folder_browser.c - reusable folder browser and New Folder dialog
 * state, filesystem operations, path completion, keyboard and mouse logic.
 * Rendering lives in folder_browser_draw.c. */
#include "folder_browser.h"
#include "mux_field.h"
#include <dirent.h>
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static void free_entries(struct folder_browser *fb) {
    for (size_t i = 0; i < fb->count; i++) free(fb->entries[i]);
    free(fb->entries);
    fb->entries = NULL;
    fb->count = 0;
    fb->selected = 0;
    fb->scroll = 0;
}

static bool is_dir_path(const char *path) {
    struct stat st;
    return path && path[0] && stat(path, &st) == 0 && S_ISDIR(st.st_mode);
}

static int cmp_entry(const void *a, const void *b) {
    const char *sa = *(const char *const *)a;
    const char *sb = *(const char *const *)b;
    return strcmp(sa, sb);
}

static void join_path(char *out, size_t n, const char *base, const char *child) {
    if (!strcmp(base, "/")) snprintf(out, n, "/%s", child);
    else snprintf(out, n, "%s/%s", base, child);
}

static void parent_dir(const char *dir, char *out, size_t n) {
    if (!dir || !dir[0] || !strcmp(dir, "/")) {
        snprintf(out, n, "/");
        return;
    }
    size_t len = strlen(dir);
    while (len > 1 && dir[len - 1] == '/') len--;
    const char *slash = NULL;
    for (size_t i = 0; i < len; i++)
        if (dir[i] == '/') slash = dir + i;
    if (!slash || slash == dir) snprintf(out, n, "/");
    else snprintf(out, n, "%.*s", (int)(slash - dir), dir);
}

static bool read_entries(struct folder_browser *fb) {
    free_entries(fb);
    DIR *d = opendir(fb->dir);
    if (!d) {
        snprintf(fb->status, sizeof(fb->status), "Cannot open folder: %s", strerror(errno));
        return false;
    }
    size_t cap = 32;
    char **list = calloc(cap, sizeof(*list));
    if (!list) {
        closedir(d);
        return false;
    }
    size_t count = 0;
    bool has_parent = strcmp(fb->dir, "/") != 0;
    if (has_parent) {
        list[count] = strdup("..");
        if (list[count]) count++;
    }
    struct dirent *de;
    while ((de = readdir(d)) != NULL) {
        const char *name = de->d_name;
        if (!strcmp(name, ".") || !strcmp(name, "..")) continue;
        if (!fb->show_hidden && name[0] == '.') continue;
        char full[BACKMUX_PATH_MAX];
        join_path(full, sizeof(full), fb->dir, name);
        if (!is_dir_path(full)) continue;
        if (count == cap) {
            size_t next_cap = cap * 2;
            char **grown = realloc(list, next_cap * sizeof(*grown));
            if (!grown) break;
            list = grown;
            cap = next_cap;
        }
        list[count] = strdup(name);
        if (list[count]) count++;
    }
    closedir(d);
    size_t sort_start = has_parent && count > 0 ? 1 : 0;
    if (count > sort_start + 1) qsort(list + sort_start, count - sort_start, sizeof(*list), cmp_entry);
    fb->entries = list;
    fb->count = count;
    fb->selected = 0;
    fb->scroll = 0;
    return true;
}

static void normalize_dir(const char *path, char *out, size_t n) {
    char resolved[BACKMUX_PATH_MAX];
    if (path && path[0] && realpath(path, resolved) && is_dir_path(resolved)) {
        snprintf(out, n, "%s", resolved);
        return;
    }
    snprintf(out, n, "%s", path ? path : "/");
    size_t len = strlen(out);
    while (len > 1 && out[len - 1] == '/') out[--len] = '\0';
}

bool folder_browser_navigate(struct folder_browser *fb, const char *path) {
    if (!fb || !path || !path[0]) return false;
    char candidate[BACKMUX_PATH_MAX];
    if (path[0] == '~' && (path[1] == '\0' || path[1] == '/')) {
        const char *home = getenv("HOME");
        if (home && home[0]) snprintf(candidate, sizeof(candidate), "%s%s", home, path + 1);
        else snprintf(candidate, sizeof(candidate), "%s", path);
    } else if (path[0] == '/') {
        snprintf(candidate, sizeof(candidate), "%s", path);
    } else {
        join_path(candidate, sizeof(candidate), fb->dir[0] ? fb->dir : "/", path);
    }
    if (!is_dir_path(candidate)) {
        snprintf(fb->status, sizeof(fb->status), "Folder not found: %.120s", candidate);
        return false;
    }
    normalize_dir(candidate, fb->dir, sizeof(fb->dir));
    snprintf(fb->location, sizeof(fb->location), "%s", fb->dir);
    fb->loc_cursor = strlen(fb->location);
    fb->status[0] = '\0';
    return read_entries(fb);
}

void folder_browser_open(struct folder_browser *fb, const char *initial_dir) {
    memset(fb, 0, sizeof(*fb));
    fb->open = true;
    fb->focus = FB_FOCUS_LIST;
    char cwd[BACKMUX_PATH_MAX];
    if (initial_dir && initial_dir[0] && folder_browser_navigate(fb, initial_dir)) return;
    if (getcwd(cwd, sizeof(cwd)) && folder_browser_navigate(fb, cwd)) return;
    const char *home = getenv("HOME");
    if (home && home[0] && folder_browser_navigate(fb, home)) return;
    (void)folder_browser_navigate(fb, "/");
}

void folder_browser_close(struct folder_browser *fb) {
    if (!fb) return;
    free_entries(fb);
    fb->open = false;
    fb->new_open = false;
}

void folder_browser_toggle_hidden(struct folder_browser *fb) {
    if (!fb) return;
    fb->show_hidden = !fb->show_hidden;
    fb->status[0] = '\0';
    (void)read_entries(fb);
}

bool folder_browser_complete(struct folder_browser *fb) {
    if (!fb) return false;
    char raw[BACKMUX_PATH_MAX];
    if (fb->location[0] == '~' && (fb->location[1] == '\0' || fb->location[1] == '/')) {
        const char *home = getenv("HOME");
        if (home && home[0]) snprintf(raw, sizeof(raw), "%s%s", home, fb->location + 1);
        else snprintf(raw, sizeof(raw), "%s", fb->location);
    } else {
        snprintf(raw, sizeof(raw), "%s", fb->location);
    }
    char dir[BACKMUX_PATH_MAX], prefix[BACKMUX_PATH_MAX];
    const char *slash = strrchr(raw, '/');
    if (!slash) {
        snprintf(dir, sizeof(dir), "%s", fb->dir[0] ? fb->dir : "/");
        snprintf(prefix, sizeof(prefix), "%s", raw);
    } else if (slash == raw) {
        snprintf(dir, sizeof(dir), "/");
        snprintf(prefix, sizeof(prefix), "%s", slash + 1);
    } else {
        snprintf(dir, sizeof(dir), "%.*s", (int)(slash - raw), raw);
        snprintf(prefix, sizeof(prefix), "%s", slash + 1);
    }
    DIR *d = opendir(dir);
    if (!d) return false;
    size_t plen = strlen(prefix);
    char common[BACKMUX_PATH_MAX] = "";
    size_t matches = 0;
    struct dirent *de;
    while ((de = readdir(d)) != NULL) {
        const char *name = de->d_name;
        if (!strcmp(name, ".") || !strcmp(name, "..")) continue;
        if (name[0] == '.' && prefix[0] != '.' && !fb->show_hidden) continue;
        if (strncmp(name, prefix, plen) != 0) continue;
        char full[BACKMUX_PATH_MAX];
        join_path(full, sizeof(full), dir, name);
        if (!is_dir_path(full)) continue;
        if (matches == 0) {
            snprintf(common, sizeof(common), "%s", name);
        } else {
            size_t k = 0;
            while (common[k] && name[k] && common[k] == name[k]) k++;
            common[k] = '\0';
        }
        matches++;
    }
    closedir(d);
    if (matches == 0) return false;
    char next[BACKMUX_PATH_MAX];
    join_path(next, sizeof(next), dir, common);
    if (matches == 1 && strcmp(next, "/") != 0 && strlen(next) + 1 < sizeof(next)) {
        size_t nl = strlen(next);
        next[nl] = '/';
        next[nl + 1] = '\0';
    }
    if (!strcmp(next, fb->location)) return false;
    snprintf(fb->location, sizeof(fb->location), "%s", next);
    fb->loc_cursor = strlen(fb->location);
    fb->status[0] = '\0';
    return true;
}

bool folder_browser_create_dir(struct folder_browser *fb) {
    if (!fb) return false;
    const char *name = fb->new_name;
    if (!name[0]) {
        snprintf(fb->new_error, sizeof(fb->new_error), "Enter a folder name.");
        return false;
    }
    if (!strcmp(name, ".") || !strcmp(name, "..") || strchr(name, '/')) {
        snprintf(fb->new_error, sizeof(fb->new_error), "Folder name cannot contain '/' or be '.' or '..'.");
        return false;
    }
    char full[BACKMUX_PATH_MAX];
    join_path(full, sizeof(full), fb->dir, name);
    if (mkdir(full, 0755) != 0) {
        snprintf(fb->new_error, sizeof(fb->new_error), "%s", strerror(errno));
        return false;
    }
    fb->new_open = false;
    fb->new_name[0] = '\0';
    fb->new_cursor = 0;
    fb->new_error[0] = '\0';
    fb->focus = FB_FOCUS_LIST;
    return folder_browser_navigate(fb, full);
}

static void open_new_dialog(struct folder_browser *fb) {
    fb->new_open = true;
    fb->new_name[0] = '\0';
    fb->new_cursor = 0;
    fb->new_focus = FB_NEW_INPUT;
    fb->new_error[0] = '\0';
}

static void enter_selected(struct folder_browser *fb) {
    if (!fb->count || fb->selected >= fb->count) return;
    const char *entry = fb->entries[fb->selected];
    char next[BACKMUX_PATH_MAX];
    if (!strcmp(entry, "..")) parent_dir(fb->dir, next, sizeof(next));
    else join_path(next, sizeof(next), fb->dir, entry);
    (void)folder_browser_navigate(fb, next);
}

static void ensure_visible(struct folder_browser *fb) {
    size_t rows = fb->rect_list.h > 0 ? (size_t)fb->rect_list.h : 8;
    if (fb->selected < fb->scroll) fb->scroll = fb->selected;
    else if (fb->selected >= fb->scroll + rows) fb->scroll = fb->selected - rows + 1;
}

static void new_dialog_key(struct folder_browser *fb, const unsigned char *key, size_t len) {
    bool enter = len == 1 && (key[0] == '\r' || key[0] == '\n');
    bool esc = len == 1 && key[0] == 27;
    bool tab = len == 1 && key[0] == '\t';
    bool shift_tab = len == 3 && !memcmp(key, "\033[Z", 3);
    int mod = 0;
    char arrow = mux_arrow_of(key, len, &mod, false);
    if (esc) {
        fb->new_open = false;
        fb->new_error[0] = '\0';
        return;
    }
    if (tab || arrow == 'B' || (fb->new_focus != FB_NEW_INPUT && arrow == 'C')) {
        fb->new_focus = (enum folder_new_focus)((fb->new_focus + 1) % FB_NEW_COUNT);
        return;
    }
    if (shift_tab || arrow == 'A' || (fb->new_focus != FB_NEW_INPUT && arrow == 'D')) {
        fb->new_focus = (enum folder_new_focus)((fb->new_focus + FB_NEW_COUNT - 1) % FB_NEW_COUNT);
        return;
    }
    if (enter || (fb->new_focus != FB_NEW_INPUT && len == 1 && key[0] == ' ')) {
        if (fb->new_focus == FB_NEW_CANCEL) {
            fb->new_open = false;
            fb->new_error[0] = '\0';
        } else {
            (void)folder_browser_create_dir(fb);
        }
        return;
    }
    if (fb->new_focus == FB_NEW_INPUT) {
        fb->new_error[0] = '\0';
        (void)mux_field_key(fb->new_name, sizeof(fb->new_name) - 1, &fb->new_cursor, key, len, NULL);
    }
}

enum folder_browser_action folder_browser_key(struct folder_browser *fb, const unsigned char *key, size_t len) {
    if (!fb || !fb->open || !len) return FB_OPEN;
    if (fb->new_open) {
        new_dialog_key(fb, key, len);
        return FB_OPEN;
    }
    bool enter = len == 1 && (key[0] == '\r' || key[0] == '\n');
    bool esc = len == 1 && key[0] == 27;
    bool tab = len == 1 && key[0] == '\t';
    bool shift_tab = len == 3 && !memcmp(key, "\033[Z", 3);
    int mod = 0;
    char arrow = mux_arrow_of(key, len, &mod, false);
    if (esc) return FB_CANCELLED;
    if (fb->focus == FB_FOCUS_LOCATION) {
        if (tab) {
            if (!folder_browser_complete(fb)) fb->focus = FB_FOCUS_LIST;
            return FB_OPEN;
        }
        if (shift_tab) {
            fb->focus = FB_FOCUS_CANCEL;
            return FB_OPEN;
        }
        if (arrow == 'B') {
            fb->focus = FB_FOCUS_LIST;
            return FB_OPEN;
        }
        if (enter) {
            if (folder_browser_navigate(fb, fb->location)) fb->focus = FB_FOCUS_LIST;
            return FB_OPEN;
        }
        fb->status[0] = '\0';
        (void)mux_field_key(fb->location, sizeof(fb->location) - 1, &fb->loc_cursor, key, len, NULL);
        return FB_OPEN;
    }
    if (tab) {
        fb->focus = (enum folder_browser_focus)((fb->focus + 1) % FB_FOCUS_COUNT);
        return FB_OPEN;
    }
    if (shift_tab) {
        fb->focus = (enum folder_browser_focus)((fb->focus + FB_FOCUS_COUNT - 1) % FB_FOCUS_COUNT);
        return FB_OPEN;
    }
    if (fb->focus == FB_FOCUS_LIST) {
        if (arrow == 'A') {
            if (fb->selected > 0) {
                fb->selected--;
                ensure_visible(fb);
            } else {
                fb->focus = FB_FOCUS_LOCATION;
            }
            return FB_OPEN;
        }
        if (arrow == 'B') {
            if (fb->selected + 1 < fb->count) {
                fb->selected++;
                ensure_visible(fb);
            } else {
                fb->focus = FB_FOCUS_HIDDEN;
            }
            return FB_OPEN;
        }
        if (len == 4 && !memcmp(key, "\033[5~", 4)) { /* PgUp */
            size_t step = fb->rect_list.h > 1 ? (size_t)fb->rect_list.h - 1 : 6;
            fb->selected = fb->selected > step ? fb->selected - step : 0;
            ensure_visible(fb);
            return FB_OPEN;
        }
        if (len == 4 && !memcmp(key, "\033[6~", 4)) { /* PgDn */
            size_t step = fb->rect_list.h > 1 ? (size_t)fb->rect_list.h - 1 : 6;
            if (fb->count) fb->selected = fb->selected + step < fb->count ? fb->selected + step : fb->count - 1;
            ensure_visible(fb);
            return FB_OPEN;
        }
        if (enter || arrow == 'C') {
            enter_selected(fb);
            return FB_OPEN;
        }
        if (arrow == 'D' || (len == 1 && (key[0] == 127 || key[0] == 8))) {
            char up[BACKMUX_PATH_MAX];
            parent_dir(fb->dir, up, sizeof(up));
            (void)folder_browser_navigate(fb, up);
            return FB_OPEN;
        }
        return FB_OPEN;
    }
    if (arrow == 'A') {
        fb->focus = fb->focus == FB_FOCUS_HIDDEN ? FB_FOCUS_LIST : FB_FOCUS_HIDDEN;
        return FB_OPEN;
    }
    if (arrow == 'B') {
        if (fb->focus == FB_FOCUS_HIDDEN) fb->focus = FB_FOCUS_SELECT;
        return FB_OPEN;
    }
    if (fb->focus >= FB_FOCUS_NEW && arrow == 'C') {
        if (fb->focus < FB_FOCUS_CANCEL) fb->focus = (enum folder_browser_focus)(fb->focus + 1);
        return FB_OPEN;
    }
    if (fb->focus >= FB_FOCUS_NEW && arrow == 'D') {
        if (fb->focus > FB_FOCUS_NEW) fb->focus = (enum folder_browser_focus)(fb->focus - 1);
        return FB_OPEN;
    }
    if (enter || (len == 1 && key[0] == ' ')) {
        if (fb->focus == FB_FOCUS_HIDDEN) folder_browser_toggle_hidden(fb);
        else if (fb->focus == FB_FOCUS_NEW) open_new_dialog(fb);
        else if (fb->focus == FB_FOCUS_SELECT) {
            if (strcmp(fb->location, fb->dir) != 0 && !folder_browser_navigate(fb, fb->location)) return FB_OPEN;
            return FB_SELECTED;
        } else if (fb->focus == FB_FOCUS_CANCEL) return FB_CANCELLED;
    }
    return FB_OPEN;
}

static bool hit(const struct folder_rect *r, int col, int row) {
    return r->w > 0 && r->h > 0 && row >= r->y && row < r->y + r->h && col >= r->x && col < r->x + r->w;
}

enum folder_browser_action folder_browser_mouse(struct folder_browser *fb, int b, int col, int row, bool release) {
    if (!fb || !fb->open || release) return FB_OPEN;
    if (fb->new_open) {
        if ((b & ~28) != 0) return FB_OPEN;
        if (hit(&fb->rect_new_input, col, row)) fb->new_focus = FB_NEW_INPUT;
        else if (hit(&fb->rect_new_create, col, row)) {
            fb->new_focus = FB_NEW_CREATE;
            (void)folder_browser_create_dir(fb);
        } else if (hit(&fb->rect_new_cancel, col, row)) {
            fb->new_open = false;
            fb->new_error[0] = '\0';
        }
        return FB_OPEN;
    }
    if ((b & 64) != 0) { /* scroll wheel */
        if (hit(&fb->rect_list, col, row) && fb->count) {
            if (b & 1) {
                if (fb->selected + 1 < fb->count) fb->selected++;
            } else if (fb->selected > 0) {
                fb->selected--;
            }
            ensure_visible(fb);
        }
        return FB_OPEN;
    }
    if ((b & ~28) != 0) return FB_OPEN;
    if (hit(&fb->rect_loc, col, row)) {
        fb->focus = FB_FOCUS_LOCATION;
    } else if (hit(&fb->rect_list, col, row)) {
        size_t idx = fb->scroll + (size_t)(row - fb->rect_list.y);
        fb->focus = FB_FOCUS_LIST;
        if (idx < fb->count) {
            if (fb->selected == idx) enter_selected(fb);
            else fb->selected = idx;
        }
    } else if (hit(&fb->rect_hidden, col, row)) {
        fb->focus = FB_FOCUS_HIDDEN;
        folder_browser_toggle_hidden(fb);
    } else if (hit(&fb->rect_new, col, row)) {
        fb->focus = FB_FOCUS_NEW;
        open_new_dialog(fb);
    } else if (hit(&fb->rect_select, col, row)) {
        fb->focus = FB_FOCUS_SELECT;
        if (strcmp(fb->location, fb->dir) != 0 && !folder_browser_navigate(fb, fb->location)) return FB_OPEN;
        return FB_SELECTED;
    } else if (hit(&fb->rect_cancel, col, row)) {
        fb->focus = FB_FOCUS_CANCEL;
        return FB_CANCELLED;
    }
    return FB_OPEN;
}

const char *folder_browser_path(const struct folder_browser *fb) {
    return fb ? fb->dir : "";
}
