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
/* Borrow the two strings until return. The caller provides 65 bytes for
 * the resolved inbox name, empty for a process destination. */
int bm_message_destination(const char *user_dir, const char *target, char inbox[65]);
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
    bool truncated, fetched;
};

/* The terminal broker starts with a null handle and frees it after the last
 * delivery. Append consumes fd (a newly opened O_RDWR | O_APPEND file) and
 * borrows a masked row with six leading ID bytes. On success those bytes
 * hold the assigned ID. On failure the result is an errno. */
struct bm_terminal_history;
int bm_terminal_message_append(struct bm_terminal_history **history, int fd, char *row, size_t len);
void bm_terminal_history_free(struct bm_terminal_history *history);

/* Load the ACP receipt index for this read. The caller owns the returned
 * handle until free. All strings are borrowed for the duration of the call.
 * Status names are static. A null status keeps the original queue state. */
struct bm_receipts;
struct bm_receipts *bm_receipts_open(const char *store, const char *broker);
void bm_receipts_free(struct bm_receipts *receipts);
const char *bm_receipt_status(const struct bm_receipts *receipts, const char *id,
                              int64_t timestamp, bool *fetched);
bool bm_receipt_fetch(const struct bm_receipts *receipts, const char *id, int64_t timestamp);
typedef int (*bm_message_emit)(void *, const struct bm_message_row *);
int bm_process_messages(const struct bm_process_snapshot *snapshot, const char *user_dir,
                        const char *want, bm_message_emit emit, void *context);

/* The chat window owns each audience from bm_chat_new until bm_chat_free.
 * Input strings and output buffers are borrowed for one call. Member strings
 * and the channel name remain valid until the next mutation or release.
 * Assign copies a different audience, or clears the selection for NULL. */
struct bm_audience;
struct bm_destination {
    const char *key, *label;
    bool inbox, copy;
};
struct bm_audience *bm_chat_new(void);
void bm_chat_free(struct bm_audience *a);
void bm_chat_assign(struct bm_audience *a, const struct bm_audience *other);
int bm_chat_role(const struct bm_audience *a, bool inbox, const char *key);
bool bm_chat_toggle(struct bm_audience *a, bool inbox, const char *key, const char *label, bool copy);
size_t bm_chat_count(const struct bm_audience *a);
bool bm_chat_has_to(const struct bm_audience *a);
void bm_chat_channel(struct bm_audience *a, const char *name);
const char *bm_chat_name(const struct bm_audience *a);
bool bm_chat_same(const struct bm_audience *a, const struct bm_audience *b);
bool bm_chat_member(const struct bm_audience *a, size_t index, struct bm_destination *out);
void bm_chat_summary(const struct bm_audience *a, char *out, size_t cap);
/* The caller releases the addressed text with free(). */
char *bm_chat_text(const struct bm_audience *a, bool copy, const char *text, size_t len);
bool bm_chat_matches(const struct bm_audience *a, bool inbox, const char *key, const char *text, size_t len);
