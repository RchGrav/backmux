#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "remote_internal.h"
#include "machine_registry.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"

#include <sys/file.h>

/* runtime/linked_rename.c - backmux remote rename OLD NEW: a new name for a
 * machine that links this one (docs/linked-workspaces.md, section 11,
 * rule 3). A machine added here is renamed by remote_rename.c. Its link names it from its host name, which <store>/links/
 * OLD.from holds; the new name is kept for that host name in the settings,
 * so every later link uses it. The link's connection here ends, and the
 * link connects again under the new name a few seconds later. Streams
 * already open keep running: each has its own connection.
 *
 * What is kept under the old name moves to the new one: held messages,
 * the last command's output, the copies of recordings, and the color.
 * <store>/links/OLD.renamed names the new name, so commands, messages and
 * panes that use the old name still reach the machine
 * (backmux_link_renamed). */

#define STOP_WAIT_MS 3000

static bool exists(const struct backmux_store *store, const char *name, const char *suffix) {
    char path[BACKMUX_PATH_MAX];
    return linked_path(store, name, suffix, path, sizeof(path)) == 0 && backmux_path_exists(path);
}

/* A concurrent link can arrive between probing a name and binding its
 * socket. Keep a separate lock for incoming links, including when the host
 * denies sockets. The outbound .lock contains a PID used by remote unlink. */
int linked_reserve_name(const struct backmux_store *store, const char *home, const char *from,
                        char keep[ALIAS_MAX_LEN + 1]) {
    char key[ALIAS_MAX_LEN + 16], called[ALIAS_MAX_LEN + 2] = "", path[BACKMUX_PATH_MAX];
    const char *base = from;
    snprintf(key, sizeof(key), LINKED_NAME_KEY "%s", from);
    if (home && backmux_settings_get(home, key, called, sizeof(called)) == 0 && backmux_valid_alias(called)) base = called;
    for (unsigned k = 1; k; k++) {
        char suffix[16] = "";
        if (k > 1) snprintf(suffix, sizeof(suffix), "-%u", k);
        if (backmux_checked_snprintf(keep, ALIAS_MAX_LEN + 1, "%.*s%s",
                                      ALIAS_MAX_LEN - (int)strlen(suffix), base, suffix) != 0) return -1;
        struct backmux_remote m;
        int known = home ? backmux_remote_find(home, keep, &m) : 1;
        if (known < 0) return -1;
        if (known == 0) continue;
        if (linked_path(store, keep, ".incoming", path, sizeof(path)) != 0) return -1;
        int lock = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
        if (lock < 0) return -1;
        if (flock(lock, LOCK_EX | LOCK_NB) != 0) {
            int err = errno;
            close(lock);
            if (err == EWOULDBLOCK) continue;
            errno = err;
            return -1;
        }
        /* An offline link can have messages waiting under this name. */
        if (exists(store, keep, ".from")) {
            char *previous = NULL;
            if (linked_path(store, keep, ".from", path, sizeof(path)) != 0 ||
                backmux_read_owned_file_capped(path, ALIAS_MAX_LEN + 1, &previous, NULL) != 0) {
                close(lock);
                return -1;
            }
            bool same = !strcmp(previous, from);
            free(previous);
            if (!same) {
                close(lock);
                continue;
            }
        }
        /* A running peer from an earlier version has no .incoming lock. */
        if (exists(store, keep, ".sock")) {
            char sock[ALIAS_MAX_LEN + 8];
            snprintf(sock, sizeof(sock), "%s.sock", keep);
            int other = linked_socket(store, sock, false);
            if (other >= 0) {
                close(other);
                close(lock);
                continue;
            }
        }
        return lock;
    }
    errno = ENOSPC;
    return -1;
}

static void drop(const struct backmux_store *store, const char *name, const char *suffix) {
    char path[BACKMUX_PATH_MAX];
    if (linked_path(store, name, suffix, path, sizeof(path)) == 0) (void)unlink(path);
}

/* OLD's file or folder with suffix becomes NEW's, unless NEW has one. */
static bool move(const struct backmux_store *store, const char *old, const char *name, const char *suffix) {
    char from[BACKMUX_PATH_MAX], to[BACKMUX_PATH_MAX];
    if (linked_path(store, old, suffix, from, sizeof(from)) || linked_path(store, name, suffix, to, sizeof(to)))
        return false;
    return !backmux_path_exists(from) || (!backmux_path_exists(to) && !rename(from, to));
}

/* The link's connection here ends; true once its socket is gone. */
static bool stop_link(const struct backmux_store *store, const char *old) {
    /* A shared host must keep its working directory even for a long socket path. */
    char sock[BACKMUX_PATH_MAX];
    if (linked_path(store, old, ".sock", sock, sizeof(sock))) return false;
    struct backmux_control ctl = {.wake = -1, .deadline = backmux_monotonic_ms() + STOP_WAIT_MS};
    int fd = backmux_control_socket(sock, &ctl);
    if (fd < 0) return errno == ENOENT || errno == ECONNREFUSED;
    /* The serving side removes the socket once the exchange ends: its removal
     * from the links folder wakes each look (set before asking). Where the
     * folder cannot be watched (out of inotify watches), look every 50 ms. */
    char links[BACKMUX_PATH_MAX];
    struct backmux_event_watch w;
    backmux_event_watch_init(&w);
    bool watched = backmux_checked_snprintf(links, sizeof(links), "%s/links", store->base) == 0 && backmux_event_watch_add_dir(&w, links);
    bool asked = backmux_channel_write(fd, LINKED_RENAMED, strlen(LINKED_RENAMED)) == (ssize_t)strlen(LINKED_RENAMED);
    bool gone = false;
    close(fd);
    for (int64_t until = ctl.deadline, left; asked && !(gone = !exists(store, old, ".sock"));) {
        if ((left = until - backmux_monotonic_ms()) <= 0) break;
        (void)backmux_event_watch_wait(&w, watched ? (int)left : (int)(left < 50 ? left : 50));
    }
    backmux_event_watch_close(&w);
    return gone;
}

int linked_rename(struct registry_call *c, const struct backmux_store *store, const char *home,
                  const char *old, const char *name) {
    char path[BACKMUX_PATH_MAX], host[ALIAS_MAX_LEN + 2] = "", key[ALIAS_MAX_LEN + 16];
    int fd = linked_path(store, old, ".from", path, sizeof(path)) == 0 ? open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW) : -1;
    ssize_t k = fd >= 0 ? read(fd, host, sizeof(host) - 1) : -1;
    if (fd >= 0) close(fd);
    host[k > 0 ? k : 0] = '\0';
    host[strcspn(host, "\n")] = '\0';
    if (!backmux_valid_alias(host)) {
        c->error = "read_failed";
        fprintf(c->err, "backmux: cannot read the original host name for %s.\n", old);
        return 1;
    }
    snprintf(key, sizeof(key), LINKED_NAME_KEY "%s", host);
    int color = backmux_remote_color_get(home, old);
    char old_color[ALIAS_MAX_LEN + 8], new_color[ALIAS_MAX_LEN + 8], value[4];
    snprintf(old_color, sizeof(old_color), "color.%s", old);
    snprintf(new_color, sizeof(new_color), "color.%s", name);
    snprintf(value, sizeof(value), "%d", color);
    const char *keys[] = {key, old_color, new_color};
    const char *values[] = {strcmp(name, host) ? name : NULL, NULL, color >= 0 ? value : NULL};
    if (backmux_settings_put_many(home, keys, values, 3)) {
        c->error = "write_failed";
        fprintf(c->err, "backmux: error: cannot save the settings: %s\n", strerror(errno));
        return 1;
    }
    c->rename.changed = true;
    c->color = backmux_remote_color_name(color < 0 ? 0 : color);
    bool stopped = stop_link(store, old);
    c->rename.reconnect_pending = !stopped;
    if (linked_path(store, name, ".from", path, sizeof(path)) || !remote_write_whole(path, host, strlen(host))) {
        c->rename.incomplete = true;
        fprintf(c->err, "backmux: saved the new name but cannot publish the incoming link for %s.\n", name);
        return 0;
    }
    const char *suffixes[] = {".queue", ".said", ".as"};
    for (size_t i = 0; i < sizeof(suffixes) / sizeof(*suffixes); i++) {
        if (!move(store, old, name, suffixes[i])) {
            c->rename.incomplete = true;
            fprintf(c->err, "backmux: cannot move %s%s to %s%s.\n", old, suffixes[i], name, suffixes[i]);
        }
    }
    char from[BACKMUX_PATH_MAX], to[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(from, sizeof(from), "%s/links/cache/%s", store->base, old) == 0 &&
        backmux_checked_snprintf(to, sizeof(to), "%s/links/cache/%s", store->base, name) == 0 &&
        backmux_path_exists(from) && rename(from, to) != 0) {
        c->rename.incomplete = true;
        fprintf(c->err, "backmux: cannot move the recording cache from %s to %s.\n", old, name);
    }
    drop(store, name, ".renamed");
    drop(store, old, ".from");
    drop(store, old, ".list");
    drop(store, old, ".status");
    if (linked_path(store, old, ".renamed", path, sizeof(path)) || !remote_write_whole(path, name, strlen(name))) {
        c->rename.incomplete = true;
        fprintf(c->err, "backmux: cannot redirect the previous machine name %s.\n", old);
    }
    if (stopped) fprintf(c->out, "Renamed %s to %s.\n", old, name);
    else fprintf(c->out, "Renamed %s to %s. Its link takes the new name when it connects again.\n", old, name);
    return 0;
}
