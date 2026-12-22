#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "remote_internal.h"

#include <dirent.h>

/* A new account may have no settings or layouts yet. Arm the first
 * existing parent and check each missing directory again on the way back.
 * A directory created during setup is then watched or has queued an event. */
static bool watch_dir(struct backmux_event_watch *w, char *path) {
    if (backmux_event_watch_add_dir_updates(w, path)) return true;
    if (errno != ENOENT) return false;
    char *slash = strrchr(path, '/');
    if (!slash || slash == path) return false;
    *slash = '\0';
    bool parent = watch_dir(w, path);
    *slash = '/';
    return parent && (backmux_event_watch_add_dir_updates(w, path) || errno == ENOENT);
}

#ifdef __APPLE__
/* A directory vnode reports entry changes. Appending to an existing
 * file requires a watch on that file as well. */
static bool watch_file(struct backmux_event_watch *w, const char *path) {
    return backmux_event_watch_add_file(w, -1, path) || errno == ENOENT;
}

static bool watch_chat_files(struct backmux_event_watch *w, const struct backmux_store *store,
                             const char *dir, const struct linked_person *person) {
    char path[BACKMUX_PATH_MAX];
    DIR *d = opendir(dir);
    bool ok = d || errno == ENOENT;
    for (struct dirent *e; d && (e = readdir(d));) {
        size_t len = strlen(e->d_name);
        if (len < 5 || strcmp(e->d_name + len - 4, ".log")) continue;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0 || !watch_file(w, path))
            ok = false;
    }
    if (d) closedir(d);
    if (!person->me[0]) return ok;
    if (backmux_inbox_msgs_path(store, person->me, path, sizeof(path)) != 0 || !watch_file(w, path)) ok = false;
    if (backmux_chat_path(store, person->me, "active", path, sizeof(path)) != 0 || !watch_file(w, path)) ok = false;
    if (backmux_chat_path(store, person->me, "draft", path, sizeof(path)) != 0 || !watch_file(w, path)) ok = false;
    return ok;
}
#endif

/* User stores put recordings and process records in the same directory.
 * Only the foreground job can change the advertised list during PTY output.
 * Keep all rename, creation and removal events, including record replacement. */
static bool record_write(const char *name, void *ctx) {
    if (strlen(name) <= ID_HEX_LEN || name[ID_HEX_LEN] != '.') return true;
    const char *suffix = name + ID_HEX_LEN;
    if (!strcmp(suffix, ".log") || !strcmp(suffix, ".th6") ||
        !strcmp(suffix, ".th6.tail") || !strcmp(suffix, ".th6.closing")) return false;
    if (strcmp(suffix, ".output")) return true;
    const struct linked_terminals *terms = ctx;
    for (size_t i = 0; i < terms->count; i++) {
        if (strncmp(name, terms->items[i].id, ID_HEX_LEN)) continue;
        pid_t group = 0;
        (void)backmux_proc_foreground_group(terms->items[i].root, &group);
        return group != terms->items[i].group;
    }
    return true;
}

bool linked_watch_paths(struct backmux_event_watch *w, const struct backmux_store *store,
                        const char *home, const char *name, const struct linked_person *person, struct linked_terminals *terms) {
    char path[BACKMUX_PATH_MAX];
    bool ok = backmux_event_watch_add_filtered_dir(w, store->record_dir, record_write, terms);
    if (linked_path(store, name, ".queue", path, sizeof(path)) != 0 || !watch_dir(w, path)) ok = false;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/inbox", store->base) != 0 || !watch_dir(w, path)) ok = false;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/chat", store->base) != 0 || !watch_dir(w, path)) ok = false;
#ifdef __APPLE__
    else if (!watch_chat_files(w, store, path, person)) ok = false;
#else
    (void)person;
#endif
    if (!home) return ok;
    if (backmux_layouts_dir(home, path, sizeof(path)) != 0 || !watch_dir(w, path)) ok = false;
    if (backmux_settings_path(home, path, sizeof(path)) != 0) return false;
#ifdef __APPLE__
    if (!watch_file(w, path)) ok = false;
#endif
    char *slash = strrchr(path, '/');
    if (!slash) return false;
    *slash = '\0';
    return watch_dir(w, path) && ok;
}
