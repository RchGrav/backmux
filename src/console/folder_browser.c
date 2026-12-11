/* console/folder_browser.c - reusable folder browser and New Folder dialog
 * state, filesystem operations, path completion, keyboard and mouse logic.
 * Rendering lives in folder_browser_draw.c. */
#include "folder_browser.h"
#include "mux_field.h"
#include "backmux/core.h"
#include <dirent.h>
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static bool has_ctrl(const char *s) {
    if (!s) return false;
    for (const unsigned char *p = (const unsigned char *)s; *p; p++) {
        if (*p < 0x20 || *p == 0x7f) return true;
        if (*p == 0xc2 && p[1] >= 0x80 && p[1] <= 0x9f) return true;
    }
    return false;
}

static void free_list(char **entries, size_t count) {
    for (size_t i = 0; i < count; i++) free(entries[i]);
    free(entries);
}

static void free_entries(struct folder_browser *fb) {
    free_list(fb->entries, fb->count);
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

static bool join_path(char *out, size_t n, const char *base, const char *child) {
    if (!strcmp(base, "/")) return backmux_checked_snprintf(out, n, "/%s", child) == 0;
    return backmux_checked_snprintf(out, n, "%s/%s", base, child) == 0;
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

bool folder_browser_resolve_path(const char *path, const char *base_dir, char *out, size_t n) {
    if (!path || !path[0] || !out || !n || has_ctrl(path)) return false;
    if (path[0] == '~' && (path[1] == '\0' || path[1] == '/')) {
        const char *home = getenv("HOME");
        if (home && home[0]) return backmux_checked_snprintf(out, n, "%s%s", home, path + 1) == 0;
        return backmux_checked_snprintf(out, n, "%s", path) == 0;
    }
    if (path[0] == '/') return backmux_checked_snprintf(out, n, "%s", path) == 0;
    char cwd[BACKMUX_PATH_MAX];
    const char *base = (base_dir && base_dir[0]) ? base_dir : (getcwd(cwd, sizeof(cwd)) ? cwd : "/");
    return join_path(out, n, base, path);
}

/* Note: opendir/stat run synchronously on the UI thread; directories are
 * read on navigation and toggle only, never polled on a timer. */
static bool read_entries_for(const char *dir, bool show_hidden, char ***out_list, size_t *out_count,
                             char *err, size_t err_n) {
    DIR *d = opendir(dir);
    if (!d) {
        snprintf(err, err_n, "Cannot open folder: %s", strerror(errno));
        return false;
    }
    size_t cap = 32;
    char **list = calloc(cap, sizeof(*list));
    if (!list) {
        closedir(d);
        snprintf(err, err_n, "Out of memory.");
        return false;
    }
    size_t count = 0;
    bool has_parent = strcmp(dir, "/") != 0;
    if (has_parent) {
        list[count] = strdup("..");
        if (list[count]) count++;
    }
    struct dirent *de;
    while ((de = readdir(d)) != NULL) {
        const char *name = de->d_name;
        if (!strcmp(name, ".") || !strcmp(name, "..")) continue;
        if (!show_hidden && name[0] == '.') continue;
        char full[BACKMUX_PATH_MAX];
        if (!join_path(full, sizeof(full), dir, name) || !is_dir_path(full)) continue;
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
    *out_list = list;
    *out_count = count;
    return true;
}

static bool read_entries(struct folder_browser *fb) {
    char **list = NULL;
    size_t count = 0;
    if (!read_entries_for(fb->dir, fb->show_hidden, &list, &count, fb->status, sizeof(fb->status)))
        return false;
    free_entries(fb);
    fb->entries = list;
    fb->count = count;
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
    if (has_ctrl(path)) {
        snprintf(fb->status, sizeof(fb->status), "Folder path cannot contain control characters.");
        return false;
    }
    char candidate[BACKMUX_PATH_MAX];
    if (!folder_browser_resolve_path(path, fb->dir[0] ? fb->dir : NULL, candidate, sizeof(candidate))) {
        snprintf(fb->status, sizeof(fb->status), "Folder path is too long.");
        return false;
    }
    if (!is_dir_path(candidate)) {
        snprintf(fb->status, sizeof(fb->status), "Folder not found: %.120s", candidate);
        return false;
    }
    char next_dir[BACKMUX_PATH_MAX];
    normalize_dir(candidate, next_dir, sizeof(next_dir));
    char **list = NULL;
    size_t count = 0;
    if (!read_entries_for(next_dir, fb->show_hidden, &list, &count, fb->status, sizeof(fb->status)))
        return false; /* keep previous readable fb->dir and entries intact */
    free_entries(fb);
    snprintf(fb->dir, sizeof(fb->dir), "%s", next_dir);
    snprintf(fb->location, sizeof(fb->location), "%s", fb->dir);
    fb->loc_cursor = strlen(fb->location);
    fb->entries = list;
    fb->count = count;
    fb->status[0] = '\0';
    return true;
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
    if (!fb || !fb->location[0]) return false;
    char raw[BACKMUX_PATH_MAX];
    if (!folder_browser_resolve_path(fb->location, fb->dir[0] ? fb->dir : "/", raw, sizeof(raw)))
        return false;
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
        if (!join_path(full, sizeof(full), dir, name) || !is_dir_path(full)) continue;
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
    if (!join_path(next, sizeof(next), dir, common)) return false;
    if (matches == 1 && strcmp(next, "/") != 0 && strlen(next) + 1 < sizeof(next)) {
        size_t nl = strlen(next);
        next[nl] = '/';
        next[nl + 1] = '\0';
    }
    if (!strcmp(next, fb->location)) {
        if (matches > 1) {
            snprintf(fb->status, sizeof(fb->status), "%zu matching folders.", matches);
            return true; /* keep focus on Location while ambiguous */
        }
        return false;
    }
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
    if (has_ctrl(name)) {
        snprintf(fb->new_error, sizeof(fb->new_error), "Folder name cannot contain control characters.");
        return false;
    }
    if (!strcmp(name, ".") || !strcmp(name, "..") || strchr(name, '/')) {
        snprintf(fb->new_error, sizeof(fb->new_error), "Folder name cannot contain '/' or be '.' or '..'.");
        return false;
    }
    char full[BACKMUX_PATH_MAX];
    if (!join_path(full, sizeof(full), fb->dir, name)) {
        snprintf(fb->new_error, sizeof(fb->new_error), "Folder path is too long.");
        return false;
    }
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

void folder_browser_enter_selected(struct folder_browser *fb) {
    if (!fb || !fb->count || fb->selected >= fb->count) return;
    const char *entry = fb->entries[fb->selected];
    char next[BACKMUX_PATH_MAX];
    if (!strcmp(entry, "..")) parent_dir(fb->dir, next, sizeof(next));
    else if (!join_path(next, sizeof(next), fb->dir, entry)) {
        snprintf(fb->status, sizeof(fb->status), "Folder path is too long.");
        return;
    }
    (void)folder_browser_navigate(fb, next);
}

void folder_browser_go_parent(struct folder_browser *fb) {
    if (!fb) return;
    char up[BACKMUX_PATH_MAX];
    parent_dir(fb->dir, up, sizeof(up));
    (void)folder_browser_navigate(fb, up);
}

const char *folder_browser_path(const struct folder_browser *fb) {
    return fb ? fb->dir : "";
}
