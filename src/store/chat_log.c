#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"

#include <sys/file.h>

/* store/chat_log.c - the person's conversation log, <store>/chat/NAME.log:
 * one line per message in or out, "UNIXTIME DIR PEER HEXTEXT", DIR > sent,
 * < received. A workspace writes the lines it sends and receives
 * (console/mux_chat.c), and the link writes the person's inbox when no
 * workspace runs (runtime/linked_person.c). Each received message is
 * written once, by whoever reads it first: <store>/chat/INBOX.logged holds
 * how far into the inbox the log has reached, under a lock. */

int backmux_chat_path(const struct backmux_store *s, const char *name, const char *what, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    if (!backmux_valid_alias(name) || backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", s->base) != 0 ||
        backmux_mkdir_p_mode(dir, 0700) != 0)
        return -1;
    return backmux_checked_snprintf(out, n, "%s/%s.%s", dir, name, what);
}

void backmux_chat_log_line(const struct backmux_store *s, const char *name, bool mine, const char *peer,
                           const char *text, size_t len) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_chat_path(s, name, "log", path, sizeof(path)) != 0) return;
    size_t cap = 64 + strlen(peer) + 2 * len;
    char *buf = malloc(cap);
    if (!buf) return;
    int k = snprintf(buf, cap, "%lld %c %s ", (long long)time(NULL), mine ? '>' : '<', peer);
    static const char hx[] = "0123456789abcdef";
    for (size_t i = 0; i < len; i++) {
        buf[k++] = hx[(unsigned char)text[i] >> 4];
        buf[k++] = hx[(unsigned char)text[i] & 15];
    }
    buf[k++] = '\n';
    int fd = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd >= 0) {
        (void)backmux_write_all(fd, buf, (size_t)k);
        close(fd);
    }
    free(buf);
}

struct log_walk {
    const struct backmux_store *s;
    const char *into;
};

static int log_cb(time_t at, const char *from, const char *text, size_t len, void *ctx) {
    const struct log_walk *w = ctx;
    (void)at;
    backmux_chat_log_line(w->s, w->into, false, from, text, len);
    return 0;
}

void backmux_chat_log_inbox(const struct backmux_store *s, const char *inbox, const char *into, off_t from) {
    char path[BACKMUX_PATH_MAX], text[32];
    if (backmux_chat_path(s, inbox, "logged", path, sizeof(path)) != 0) return;
    int fd = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return;
    if (flock(fd, LOCK_EX) == 0) {
        ssize_t n = pread(fd, text, sizeof(text) - 1, 0);
        off_t stored = n > 0 ? (text[n] = '\0', (off_t)strtoll(text, NULL, 10)) : -1;
        off_t size = backmux_inbox_size(s, inbox), logged = stored >= 0 ? stored : from, end = 0;
        if (logged > size) logged = from < size ? from : size; /* the inbox began again */
        struct log_walk w = {s, into};
        if (!(size > logged && backmux_inbox_read(s, inbox, logged, &end, log_cb, &w) >= 0 && end > logged)) end = logged;
        if (end != stored) { /* kept from the first look on: a later message is never passed over */
            int k = snprintf(text, sizeof(text), "%lld\n", (long long)end);
            (void)(ftruncate(fd, 0) == 0 && pwrite(fd, text, (size_t)k, 0) == k); /* else logged again next time */
        }
        (void)flock(fd, LOCK_UN);
    }
    close(fd);
}
