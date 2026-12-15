#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"

/* Operator inboxes: where replies go for an agent that runs outside any process
 * (a Claude Code session in a plain terminal, a script). Such a sender has no
 * process to type a reply into, so it gets a name like any process's and an inbox
 * under that name in the store's inbox/ directory:
 *
 *   <name>.who    who the name belongs to (the harness process: name, pid,
 *                 start time), one line; its mtime is when it was last used
 *   <name>.msgs   one line per message: UNIXTIME FROMHEX TEXTHEX
 *   <name>.seen   how far into .msgs has been shown (a byte offset), so
 *                 "the next message" means the next unread one
 *
 * The person's chat name is one too, under the key "person uid N". A rename
 * (backmux_inbox_rename) claims the new name and marks the old .who
 * "renamed": the terminal that answered to it keeps the old name in memory
 * and reads it until it restarts (console/mux_chat.c), then releases it.
 *
 * Why files and no daemon: the sender may not be running when a reply comes,
 * and backmux keeps no process for it. A name and its messages expire after
 * BACKMUX_INBOX_TTL_S unused; nothing is rewritten in place (messages are only
 * appended, and expired ones are skipped on read and removed with their name),
 * so a reader's offset into .msgs stays valid while it waits. */

static int inbox_path(const struct backmux_store *s, const char *name, const char *ext, char *out, size_t n) {
    if (!s || !name || !backmux_valid_alias(name)) {
        errno = EINVAL;
        return -1;
    }
    return backmux_checked_snprintf(out, n, "%s/inbox/%s%s", s->base, name, ext);
}

int backmux_inbox_dir(const struct backmux_store *s, char *out, size_t n) {
    if (!s) {
        errno = EINVAL;
        return -1;
    }
    if (backmux_checked_snprintf(out, n, "%s/inbox", s->base) != 0) return -1;
    if (backmux_mkdir_p_mode(out, 0700) != 0 || backmux_chmod_dir_no_symlink(out, 0700) != 0) return -1;
    return 0;
}

static bool fresh(const struct stat *st) {
    return time(NULL) - st->st_mtime <= BACKMUX_INBOX_TTL_S;
}

/* A name a rename gave up lives only while a terminal reads it (four times
 * a second): once none does - it ended, crashed, or the rename came from the
 * command line with no terminal open - it takes no more messages. */
long backmux_inbox_live_left_s(const struct backmux_store *s, const char *name) {
    char path[BACKMUX_PATH_MAX];
    struct stat st;
    if (inbox_path(s, name, ".who", path, sizeof(path)) != 0) return 0;
    if (lstat(path, &st) != 0 || !S_ISREG(st.st_mode)) return 0;
    long age = (long)(time(NULL) - st.st_mtime);
    long left = BACKMUX_INBOX_TTL_S - age + 1;
    if (left > 0 && backmux_inbox_renamed(s, name) && 11 - age < left) left = 11 - age;
    return left > 0 ? left : 0;
}

bool backmux_inbox_live(const struct backmux_store *s, const char *name) {
    return backmux_inbox_live_left_s(s, name) > 0;
}

int backmux_inbox_msgs_path(const struct backmux_store *s, const char *name, char *out, size_t n) {
    return inbox_path(s, name, ".msgs", out, n);
}

void backmux_inbox_touch(const struct backmux_store *s, const char *name) {
    char path[BACKMUX_PATH_MAX];
    if (inbox_path(s, name, ".who", path, sizeof(path)) == 0) (void)utimensat(AT_FDCWD, path, NULL, AT_SYMLINK_NOFOLLOW);
}

/* Remove a name and its messages (expired, or never fully made). */
static void drop_inbox(const struct backmux_store *s, const char *name) {
    char path[BACKMUX_PATH_MAX];
    if (inbox_path(s, name, ".seen", path, sizeof(path)) == 0) unlink(path);
    if (inbox_path(s, name, ".msgs", path, sizeof(path)) == 0) unlink(path);
    if (inbox_path(s, name, ".who", path, sizeof(path)) == 0) unlink(path);
}

/* The program that owns an inbox: the first word of its .who key ("claude
 * 1234 5678" names the harness that sent from outside any process). */
int backmux_inbox_owner(const struct backmux_store *s, const char *name, char *program, size_t n) {
    char path[BACKMUX_PATH_MAX];
    if (!backmux_valid_alias(name) || inbox_path(s, name, ".who", path, sizeof(path)) != 0) return -1;
    char *text = NULL;
    size_t tlen = 0;
    if (backmux_read_owned_file_capped(path, 512, &text, &tlen) != 0) return -1;
    size_t w = strcspn(text, " \n");
    int rc = w > 0 && w < n ? 0 : -1;
    if (rc == 0) snprintf(program, n, "%.*s", (int)w, text);
    free(text);
    return rc;
}

int backmux_inbox_find(const struct backmux_store *s, const char *key, char *name, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    if (backmux_inbox_dir(s, dir, sizeof(dir)) != 0) return -1;
    DIR *d = opendir(dir);
    if (!d) return -1;
    int found = 1;
    const struct dirent *e;
    while ((e = readdir(d))) {
        size_t len = strlen(e->d_name);
        if (len <= 4 || strcmp(e->d_name + len - 4, ".who") != 0 || len - 4 > ALIAS_MAX_LEN) continue;
        char who[ALIAS_MAX_LEN + 1];
        memcpy(who, e->d_name, len - 4);
        who[len - 4] = '\0';
        if (!backmux_valid_alias(who)) continue;
        char path[BACKMUX_PATH_MAX];
        struct stat st;
        if (inbox_path(s, who, ".who", path, sizeof(path)) != 0 || lstat(path, &st) != 0 || !S_ISREG(st.st_mode)) continue;
        if (!fresh(&st)) {
            drop_inbox(s, who); /* expired: the name and its messages go */
            continue;
        }
        char *text = NULL;
        size_t tlen = 0;
        if (found == 1 && backmux_read_owned_file_capped(path, 512, &text, &tlen) == 0) {
            while (tlen > 0 && (text[tlen - 1] == '\n' || text[tlen - 1] == '\r')) text[--tlen] = '\0';
            if (!strcmp(text, key) && backmux_checked_snprintf(name, n, "%s", who) == 0) found = 0;
        }
        free(text);
    }
    closedir(d);
    if (found == 0) backmux_inbox_touch(s, name);
    return found;
}

int backmux_inbox_claim(const struct backmux_store *s, const char *name, const char *key) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    if (backmux_inbox_dir(s, dir, sizeof(dir)) != 0 || inbox_path(s, name, ".who", path, sizeof(path)) != 0) return -1;
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return -1; /* EEXIST: someone has the name */
    size_t kl = strlen(key);
    int rc = backmux_write_all(fd, key, kl) == 0 && backmux_write_all(fd, "\n", 1) == 0 ? 0 : -1;
    int saved = errno;
    close(fd);
    if (rc != 0) {
        unlink(path);
        errno = saved;
    }
    return rc;
}

void backmux_inbox_person_key(char *key, size_t n) {
    snprintf(key, n, "person uid %ld", (long)getuid());
}

/* Whether name was given up by a rename: its .who says "renamed". */
bool backmux_inbox_renamed(const struct backmux_store *s, const char *name) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    size_t tlen = 0;
    if (inbox_path(s, name, ".who", path, sizeof(path)) != 0 || backmux_read_owned_file_capped(path, 512, &text, &tlen) != 0)
        return false;
    bool renamed = !strncmp(text, "renamed ", 8);
    free(text);
    return renamed;
}

int backmux_inbox_rename(const struct backmux_store *s, const char *from, const char *to, const char *key) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX], line[ALIAS_MAX_LEN + 16];
    if (!backmux_valid_alias(from) || !backmux_valid_alias(to) || backmux_inbox_dir(s, dir, sizeof(dir)) != 0 ||
        inbox_path(s, from, ".who", path, sizeof(path)) != 0) {
        errno = EINVAL;
        return -1;
    }
    if (!strcmp(from, to)) return 0;
    if (backmux_inbox_renamed(s, to)) drop_inbox(s, to); /* an old name of this account's, taken back */
    if (backmux_run_name_exists(s, to, NULL)) {
        errno = EEXIST;
        return -1;
    }
    if (backmux_inbox_claim(s, to, key) != 0) return -1;
    /* the old name: no longer found by key, still live while a terminal
     * touches it; written whole, so a reader never sees half a line */
    int n = snprintf(line, sizeof(line), "renamed %s\n", to);
    int fd = backmux_open_unique_temp(dir, "who", 0600, tmp, sizeof(tmp));
    if (fd < 0) return -1;
    int rc = backmux_write_all(fd, line, (size_t)n);
    if (close(fd) != 0) rc = -1;
    if (rc == 0 && rename(tmp, path) != 0) rc = -1;
    if (rc != 0) unlink(tmp);
    return rc;
}

void backmux_inbox_release(const struct backmux_store *s, const char *name) {
    if (backmux_inbox_renamed(s, name)) drop_inbox(s, name);
}

int backmux_inbox_deliver(const struct backmux_store *s, const char *name, const char *from, const char *text, size_t len) {
    char path[BACKMUX_PATH_MAX];
    if (!backmux_inbox_live(s, name)) {
        errno = ENOENT;
        return -1;
    }
    if (inbox_path(s, name, ".msgs", path, sizeof(path)) != 0) return -1;
    if (len > BACKMUX_INBOX_MAX_TEXT) {
        errno = EMSGSIZE;
        return -1;
    }
    size_t fl = strlen(from);
    size_t cap = 32 + fl * 2 + len * 2 + 3;
    char *line = malloc(cap);
    if (!line) return -1;
    int n = snprintf(line, cap, "%lld ", (long long)time(NULL));
    backmux_hex_encode((const unsigned char *)from, fl, line + n, cap - (size_t)n);
    n += (int)(fl * 2);
    line[n++] = ' ';
    backmux_hex_encode((const unsigned char *)text, len, line + n, cap - (size_t)n);
    n += (int)(len * 2);
    line[n++] = '\n';
    int fd = backmux_open_append_no_symlink(path);
    int rc = -1;
    if (fd >= 0) {
        /* One write per message, under a lock, so concurrent senders never
         * interleave and a reader never sees half a line it keeps. */
        (void)flock(fd, LOCK_EX);
        rc = backmux_write_all(fd, line, (size_t)n);
        (void)flock(fd, LOCK_UN);
        close(fd);
    }
    free(line);
    if (rc == 0) backmux_inbox_touch(s, name);
    return rc;
}

static int unhex(const char *h, size_t hl, char *out) {
    for (size_t i = 0; i < hl; i += 2) {
        int v = 0;
        for (int k = 0; k < 2; k++) {
            char c = h[i + (size_t)k];
            int d = c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
            if (d < 0) return -1;
            v = v * 16 + d;
        }
        out[i / 2] = (char)v;
    }
    return 0;
}

off_t backmux_inbox_size(const struct backmux_store *s, const char *name) {
    char path[BACKMUX_PATH_MAX];
    struct stat st;
    if (inbox_path(s, name, ".msgs", path, sizeof(path)) != 0 || lstat(path, &st) != 0 || !S_ISREG(st.st_mode)) return 0;
    return st.st_size;
}

int backmux_inbox_read(const struct backmux_store *s, const char *name, off_t from_off, off_t *end_off, backmux_inbox_fn fn, void *ctx) {
    char path[BACKMUX_PATH_MAX];
    if (end_off) *end_off = from_off;
    if (inbox_path(s, name, ".msgs", path, sizeof(path)) != 0) return -1;
    struct stat st;
    int fd = backmux_open_owned_file_no_symlink(path, &st);
    if (fd < 0) return errno == ENOENT ? 0 : -1;
    if (st.st_size <= from_off) {
        close(fd);
        return 0;
    }
    /* Bound the scan to the observed size. A long-lived inbox may contain
     * hours of history even when a waiter needs only the first unread row. */
    FILE *file = fdopen(fd, "r");
    if (!file) {
        close(fd);
        return -1;
    }
    off_t pos = from_off;
    char *line = NULL;
    size_t cap = 0;
    time_t now = time(NULL);
    int result = 0;
    if (fseeko(file, pos, SEEK_SET) != 0) result = -1;
    while (result >= 0 && pos < st.st_size) {
        ssize_t size = getline(&line, &cap, file);
        if (size < 0) {
            if (!feof(file)) result = -1;
            break;
        }
        if (size > st.st_size - pos || line[size - 1] != '\n') break;
        line[size - 1] = '\0';
        char *sp1 = strchr(line, ' '), *sp2 = sp1 ? strchr(sp1 + 1, ' ') : NULL;
        int rc = 0;
        if (sp1 && sp2) {
            long long at = strtoll(line, NULL, 10);
            size_t fl = (size_t)(sp2 - sp1 - 1), tl = strlen(sp2 + 1);
            /* Hex decoding in place only writes behind the read position. */
            char *from = sp1 + 1, *text = sp2 + 1;
            if (fl % 2 == 0 && tl % 2 == 0 && now - (time_t)at <= BACKMUX_INBOX_TTL_S &&
                unhex(from, fl, from) == 0 && unhex(text, tl, text) == 0) {
                size_t clean = backmux_strip_controls(text, tl / 2);
                text[clean] = '\0';
                from[backmux_strip_controls(from, fl / 2)] = '\0';
                result = 1;
                if (fn) rc = fn((time_t)at, from, text, clean, ctx);
            }
        }
        if (rc < 0) break;
        pos += size;
        if (rc > 0) break;
    }
    int saved = errno;
    free(line);
    fclose(file);
    if (end_off) *end_off = pos;
    if (pos > from_off) backmux_inbox_touch(s, name);
    if (result < 0) errno = saved;
    return result;
}

off_t backmux_inbox_seen(const struct backmux_store *s, const char *name) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    size_t len = 0;
    if (inbox_path(s, name, ".seen", path, sizeof(path)) != 0 || backmux_read_owned_file_capped(path, 64, &text, &len) != 0)
        return 0;
    long long v = strtoll(text, NULL, 10);
    free(text);
    off_t size = backmux_inbox_size(s, name);
    return v < 0 ? 0 : (off_t)v > size ? size : (off_t)v;
}

static int mark_seen_locked(const struct backmux_store *s, const char *name, off_t off, const char *dir) {
    char path[BACKMUX_PATH_MAX], line[32];
    if (inbox_path(s, name, ".seen", path, sizeof(path)) != 0) return -1;
    if (off <= backmux_inbox_seen(s, name)) return 0; /* never moves back */
    int n = snprintf(line, sizeof(line), "%lld\n", (long long)off);
    /* temp file, then rename: a reader never sees a half-written offset */
    char tmp[BACKMUX_PATH_MAX];
    int fd = backmux_open_unique_temp(dir, "seen", 0600, tmp, sizeof(tmp));
    if (fd < 0) return -1;
    int rc = backmux_write_all(fd, line, (size_t)n);
    if (close(fd) != 0) rc = -1;
    if (rc == 0 && rename(tmp, path) != 0) rc = -1;
    if (rc != 0) unlink(tmp);
    return rc;
}

int backmux_inbox_mark_seen(const struct backmux_store *s, const char *name, off_t off) {
    char dir[BACKMUX_PATH_MAX];
    if (off == 0) return 0;
    if (backmux_inbox_dir(s, dir, sizeof(dir)) != 0) return -1;
    /* A slower reader must not replace a newer offset with an older one. */
    int lock = backmux_store_lock(dir);
    if (lock < 0) return -1;
    int rc = mark_seen_locked(s, name, off, dir);
    int saved = errno;
    backmux_store_unlock(lock);
    errno = saved;
    return rc;
}
