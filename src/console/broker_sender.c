/* console/broker_sender.c - name the sender of a message the console
 * delivers, and wake the console when a sender's record appears. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/console_internal.h"
#include "backmux/platform.h"
#include "backmux/store.h"

struct name_lookup {
    const char *name;
    char id[ID_STR_LEN];
    int matches;
};

static int match_record_name(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct name_lookup *nl = ctx;
    if (!r) return 0; /* a corrupt record */
    if (r->has_name && !strcmp(r->name, nl->name)) {
        snprintf(nl->id, sizeof(nl->id), "%s", id);
        nl->matches++;
    }
    return 0;
}

/* Who is speaking: the sender's process (its BACKMUX_ID, or a name), named as
 * its record names it now - so a renamed process is shown, and answered, by its
 * new name. Not a proof: anything that can reach this console runs as the
 * console's user (the socket admits no one else), and could as well type
 * any text with backmux send. Why no more than that: the session and
 * ancestry check this replaced guarded only against the user's own
 * processes, cost every agent a longer header and a verify step, and read
 * as "safe" when it meant only "from". 1 found, -1 no record (yet: a process
 * that messages the moment it starts can beat its own record write), 0 not
 * one process. */
int backmux_broker_resolve_sender(const char *record_dir, const char *claim, char *label, size_t n,
                                  char id[ID_STR_LEN]) {
    label[0] = '\0';
    id[0] = '\0';
    if (!record_dir) return 0;
    if (backmux_resolve_record_id(record_dir, claim, id, ID_STR_LEN) != 0) {
        struct name_lookup nl = {.name = claim};
        (void)backmux_for_each_record(record_dir, match_record_name, &nl);
        if (nl.matches != 1) return nl.matches == 0 ? -1 : 0;
        memcpy(id, nl.id, ID_STR_LEN);
    }
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(record_dir, id, &r, path, sizeof(path)) != 0) return -1;
    char display[ID_DISPLAY_HEX_LEN + 1];
    backmux_run_id_display(r.id, display);
    snprintf(label, n, "%s", r.has_name && r.name[0] ? r.name : display);
    backmux_free_run_record(&r);
    return 1;
}

/* While a message waits for its sender's record: the descriptor that becomes
 * readable when a record in RECORD_DIR is written or removed (inotify on
 * Linux, a kqueue on macOS), armed on the first call; -1 if none can be set. */
int backmux_broker_sender_watch_fd(struct backmux_event_watch *w, const char *record_dir) {
    if (!w->watching_path && (!record_dir || !backmux_event_watch_add_dir(w, record_dir))) return -1;
    return w->watch_fd;
}
