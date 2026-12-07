#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "remote_internal.h"

#include <dirent.h>
#include <sys/file.h>

/* runtime/linked_chat.c - chat history across linked machines
 * (docs/linked-workspaces.md, section 12, rule 5).
 *
 * The link sends this machine's conversation logs (<store>/chat/NAME.log,
 * which console/mux_chat.c writes) to the other machine a line at a time,
 * "c NAME OFFSET LINE", OFFSET being where the line starts in NAME.log.
 * When the link starts, it sends at most the last CHAT_TAIL bytes of each,
 * as "h" lines: history, where "c" is a line written while the link is up.
 * The other machine keeps the lines in <store>/links/chat-ID.log, ID being
 * this store's ID, each line once: <store>/links/chat-ID.seen holds
 * "machine NAME", this machine's name there, then "NAME END" for each log,
 * the end of the last line kept. <store>/links/chat-ID.past holds where the
 * last "h" line kept ends in chat-ID.log: a workspace shows the lines after
 * it that the person received as new (section 12, rule 8). A lock
 * (chat-ID.lock) orders two links from one machine. A workspace merges the
 * copies into its chat history by time (console/mux_chat.c). */

#define CHAT_TAIL (256 * 1024)
#define CHAT_LINE_MAX (64 * 1024)

/* ---- sending ------------------------------------------------------------- */

static struct linked_chat_log *find_log(struct linked_chat_feed *f, const char *name) {
    for (int i = 0; i < f->n; i++)
        if (!strcmp(f->logs[i].name, name)) return &f->logs[i];
    if (f->n == LINKED_CHAT_LOGS) return NULL;
    struct linked_chat_log *l = &f->logs[f->n++];
    snprintf(l->name, sizeof(l->name), "%s", name);
    l->sent = -1; /* not started */
    return l;
}

/* The new whole lines of one log, as "c" lines into out. */
static size_t collect_log(const char *path, struct linked_chat_log *l, char *out, size_t cap) {
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) != 0 || !S_ISREG(st.st_mode)) {
        if (fd >= 0) close(fd);
        return 0;
    }
    bool skip_part = false;
    if (l->sent < 0 || l->sent > st.st_size) { /* first look, or the log started again */
        if (l->sent < 0) l->tail_end = st.st_size;
        l->sent = st.st_size > CHAT_TAIL ? st.st_size - CHAT_TAIL : 0;
        skip_part = l->sent > 0; /* a line cut by the tail is not sent */
    }
    size_t used = 0;
    char *buf = malloc(CHAT_LINE_MAX + 1);
    while (buf && l->sent < st.st_size) {
        ssize_t r = pread(fd, buf, CHAT_LINE_MAX, l->sent);
        if (r <= 0) break;
        char *nl = memchr(buf, '\n', (size_t)r);
        if (!nl) {
            if ((size_t)r < CHAT_LINE_MAX) break; /* a line still being written */
            l->sent += r;                         /* too long: passed over */
            skip_part = true;
            continue;
        }
        size_t len = (size_t)(nl - buf);
        if (!skip_part) {
            char head[ALIAS_MAX_LEN + 40];
            int hn = snprintf(head, sizeof(head), "%c %s %lld ", l->sent < l->tail_end ? 'h' : 'c', l->name, (long long)l->sent);
            if (used + (size_t)hn + len + 1 > cap) break; /* the rest next time */
            memcpy(out + used, head, (size_t)hn), used += (size_t)hn;
            memcpy(out + used, buf, len), used += len;
            out[used++] = '\n';
        }
        skip_part = false;
        l->sent += (off_t)len + 1;
    }
    free(buf);
    close(fd);
    return used;
}

size_t linked_chat_collect(const struct backmux_store *store, struct linked_chat_feed *f, char *out, size_t cap) {
    char dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", store->base) != 0) return 0;
    DIR *d = opendir(dir);
    size_t used = 0;
    for (struct dirent *e; d && (e = readdir(d));) {
        size_t n = strlen(e->d_name);
        char name[ALIAS_MAX_LEN + 1], path[BACKMUX_PATH_MAX];
        if (n <= 4 || n - 4 > ALIAS_MAX_LEN || strcmp(e->d_name + n - 4, ".log")) continue;
        snprintf(name, sizeof(name), "%.*s", (int)(n - 4), e->d_name);
        struct linked_chat_log *l = backmux_valid_alias(name) ? find_log(f, name) : NULL;
        if (l && backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) == 0)
            used += collect_log(path, l, out + used, cap - used);
    }
    if (d) closedir(d);
    return used;
}

/* ---- keeping the other machine's ------------------------------------------- */

struct seen {
    char machine[ALIAS_MAX_LEN + 1];
    struct {
        char name[ALIAS_MAX_LEN + 1];
        long long end;
    } logs[LINKED_CHAT_LOGS];
    int n;
};

static void read_seen(const char *path, struct seen *s) {
    char *text = NULL;
    memset(s, 0, sizeof(*s));
    if (backmux_read_owned_file_no_symlink(path, &text) != 0) return;
    char *save = NULL;
    for (char *line = strtok_r(text, "\n", &save); line; line = strtok_r(NULL, "\n", &save)) {
        char word[ALIAS_MAX_LEN + 1];
        long long end = 0;
        if (sscanf(line, "machine %64s", word) == 1) memcpy(s->machine, word, sizeof(word));
        else if (sscanf(line, "%64s %lld", word, &end) == 2 && s->n < LINKED_CHAT_LOGS && backmux_valid_alias(word)) {
            memcpy(s->logs[s->n].name, word, sizeof(word));
            s->logs[s->n++].end = end;
        }
    }
    free(text);
}

static void write_seen(const char *path, const struct seen *s) {
    char text[(ALIAS_MAX_LEN + 24) * (LINKED_CHAT_LOGS + 1)];
    size_t n = (size_t)snprintf(text, sizeof(text), "machine %s\n", s->machine);
    for (int i = 0; i < s->n && n < sizeof(text); i++)
        n += (size_t)snprintf(text + n, sizeof(text) - n, "%s %lld\n", s->logs[i].name, s->logs[i].end);
    remote_write_whole(path, text, n < sizeof(text) ? n : sizeof(text) - 1);
}

void linked_chat_keep(const struct backmux_store *store, const char *machine, const char *peer_id, const char *line) {
    char name[ALIAS_MAX_LEN + 1], file[LINKED_TOKEN_LEN + 16], lock_path[BACKMUX_PATH_MAX], seen_path[BACKMUX_PATH_MAX],
        log_path[BACKMUX_PATH_MAX], past_path[BACKMUX_PATH_MAX], kind = 0;
    long long at = -1;
    int used = 0;
    if (!linked_valid_token(peer_id) || sscanf(line, "%c %64s %lld %n", &kind, name, &at, &used) != 3 || used <= 0 ||
        at < 0 || (kind != 'c' && kind != 'h') || !backmux_valid_alias(name))
        return;
    snprintf(file, sizeof(file), "chat-%s", peer_id);
    if (linked_path(store, file, ".lock", lock_path, sizeof(lock_path)) != 0 ||
        linked_path(store, file, ".seen", seen_path, sizeof(seen_path)) != 0 ||
        linked_path(store, file, ".log", log_path, sizeof(log_path)) != 0 ||
        linked_path(store, file, ".past", past_path, sizeof(past_path)) != 0)
        return;
    int lock = open(lock_path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (lock < 0) return;
    while (flock(lock, LOCK_EX) != 0 && errno == EINTR) continue;
    struct seen s;
    read_seen(seen_path, &s);
    snprintf(s.machine, sizeof(s.machine), "%s", machine);
    int k = 0;
    while (k < s.n && strcmp(s.logs[k].name, name) != 0) k++;
    if (k == s.n && s.n < LINKED_CHAT_LOGS) {
        memcpy(s.logs[s.n].name, name, sizeof(name));
        s.logs[s.n++].end = 0;
    }
    const char *text = line + used;
    size_t len = strlen(text);
    if (k < s.n && at >= s.logs[k].end) {
        int fd = open(log_path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
        bool ok = fd >= 0 && backmux_write_all(fd, text, len) == 0 && backmux_write_all(fd, "\n", 1) == 0;
        off_t end = ok && kind == 'h' ? lseek(fd, 0, SEEK_END) : -1;
        if (fd >= 0) close(fd);
        if (ok) s.logs[k].end = at + (long long)len + 1;
        char past[32];
        int pn = end > 0 ? snprintf(past, sizeof(past), "%lld\n", (long long)end) : 0;
        if (pn > 0) remote_write_whole(past_path, past, (size_t)pn);
    }
    write_seen(seen_path, &s);
    close(lock);
}
