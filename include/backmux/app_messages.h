#pragma once

/* Included by app.h. The CLI lends argv for the duration of this call. */
int bm_msg_many(int argc, const char *const *argv);

/* Sender verification uses the host process and its session claim. Strings
 * are borrowed until return. The caller owns the copied route and must
 * release a successful wire buffer with free(). */
struct bm_message_route {
    char id[65], label[130], console_from[130], operator_name[65], inbox[65];
    bool is_operator, reply, made;
};
int bm_message_prepare(const char *user_dir, const char *session, const char *target,
                       struct bm_message_route *route);
int bm_message_inbox(const char *user_dir, const char *inbox, const char *from,
                     const char *text, size_t length);
/* Read this outside sender's inbox. A negative wake_fd lists retained
 * messages once. Otherwise monitor unread messages until wake_fd is readable.
 * A null sender announces the inbox. False rejects the current row and stops
 * before marking it read. The callback receives unmasked text. Mask it before display.
 * All pointers and the fd are borrowed through return.
 * Row strings expire when emit returns. */
enum bm_inbox_status {
    BM_INBOX_OK, BM_INBOX_MISSING, BM_INBOX_MANAGED, BM_INBOX_EXPIRED,
    BM_INBOX_READ_FAILED, BM_INBOX_MARK_FAILED, BM_INBOX_STOPPED
};
typedef bool (*bm_inbox_emit)(void *context, const char *name, int64_t timestamp, const char *sender,
                              const char *text, const char *rendered);
int bm_inbox_read(const char *directory, int wake_fd, bm_inbox_emit emit, void *context);

int bm_message_wire(const char *from, bool op, bool safe, bool submit, const char *text,
                    size_t length, char **out, size_t *size);

/* All inputs are borrowed until return. Row pointers expire when emit returns.
 * Text contains a masked preview unless want selects a full message. A null
 * row checks cancellation during a filtered scan. Return an errno to stop. */
struct bm_message_row {
    const char *id, *sender, *status, *text, *rendered;
    size_t length, rendered_length;
    int64_t timestamp;
    bool truncated;
};
typedef int (*bm_message_emit)(void *, const struct bm_message_row *);
int bm_process_messages(const struct bm_process_snapshot *snapshot, const char *user_dir,
                        const char *want, bm_message_emit emit, void *context);
