#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/console_internal.h"
#include "backmux/runtime.h"
#include "remote_internal.h"

#include <dirent.h>

/* runtime/linked_person.c - linked machines are one person
 * (docs/linked-workspaces.md, section 12, rule 8): one chat name, and one
 * chat window, which moves to the workspace that opens it, on any of them.
 *
 * Outside a list, each side of a link sends:
 *   person NAME          its person's chat name, when the link starts and
 *                        when it changes; kept in <store>/links/M.person
 *   chat taken           a workspace there opened chat
 *   draft WHERE NAME HEX the unsent text chat had there, to the machine chat
 *                        moved to. WHERE says the conversation: "away", a
 *                        process NAME on the sending machine; "here", a
 *                        process NAME on the receiving one; "none" (NAME -)
 *
 * The name: the machine that linked (`backmux remote link`) takes the other
 * machine's chat name, unless it has the chat name of another machine it
 * links already. After that, a rename on either machine is followed on the
 * other, when the two had the same name. A name taken here by a process or
 * another chat name is not followed.
 *
 * The window: chat/NAME.active holds the process ID of the workspace that
 * shows chat (console/mux_chat.c). "chat taken" writes "link M" there, M
 * the machine that took it, so every workspace here puts chat away and
 * writes its unsent text to chat/NAME.draft, which the link sends on to M.
 * A machine that took it from one machine tells its other links too.
 *
 * Messages: the link makes the person's chat name here as a workspace does,
 * when there is none, and keeps it in use while linked, so a message to the
 * person can be sent here. It writes the person's inbox into the
 * conversation log once (store/chat_log.c), as a workspace does, so the
 * message reaches the other machine's chat (linked_chat.c) when no
 * workspace runs here. */

static int read_line_of(const char *path, char *out, size_t n) {
    char *text = NULL;
    out[0] = '\0';
    if (backmux_read_owned_file_no_symlink(path, &text) != 0) return -1;
    snprintf(out, n, "%.*s", (int)strcspn(text, "\n"), text);
    free(text);
    return 0;
}

/* ---- sending ------------------------------------------------------------- */

/* The draft given up here, as a "draft" line into out; the file goes. */
static size_t send_draft(const struct backmux_store *store, const char *keep_as, const char *me, char *out, size_t cap) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (backmux_chat_path(store, me, "draft", path, sizeof(path)) != 0 ||
        backmux_read_owned_file_no_symlink(path, &text) != 0)
        return 0;
    char *nl = strchr(text, '\n'), *tab = nl ? memchr(text, '\t', (size_t)(nl - text)) : NULL;
    size_t used = 0;
    if (tab) {
        *tab = *nl = '\0';
        const char *key = text, *label = tab + 1, *at = strchr(key, '@'), *where = "none", *name = "-";
        char who[ALIAS_MAX_LEN + 1];
        if (backmux_valid_id(key) && backmux_valid_alias(label)) where = "away", name = label;
        else if (at && !strcmp(at + 1, keep_as) && (size_t)(at - key) <= ALIAS_MAX_LEN) {
            snprintf(who, sizeof(who), "%.*s", (int)(at - key), key);
            where = "here", name = who;
        }
        size_t len = strlen(nl + 1);
        int head = snprintf(out, cap, "draft %s %s ", where, name);
        if (head > 0 && (size_t)head + 2 * len + 2 <= cap) {
            backmux_hex_encode((const unsigned char *)nl + 1, len, out + head, cap - (size_t)head);
            used = (size_t)head + 2 * len;
            out[used++] = '\n';
            (void)unlink(path);
        }
    }
    free(text);
    return used;
}

size_t linked_person_collect(const struct backmux_store *store, const char *home, const char *keep_as,
                             struct linked_person *p, char *out, size_t cap) {
    char me[ALIAS_MAX_LEN + 1], own[ALIAS_MAX_LEN + 1], path[BACKMUX_PATH_MAX], active[64] = "", mark[ALIAS_MAX_LEN + 8];
    size_t used = 0;
    if (backmux_settings_get(home, "chat-name", own, sizeof(own)) != 0) own[0] = '\0';
    if (backmux_person_chat_name(store, own, me, sizeof(me)) != 0) return 0; /* as a workspace makes it */
    if (strcmp(me, p->me)) {
        int k = snprintf(out, cap, "person %s\n", me);
        if (k > 0 && (size_t)k < cap) used = (size_t)k, snprintf(p->me, sizeof(p->me), "%s", me);
    }
    backmux_inbox_touch(store, me);
    backmux_chat_log_inbox(store, me, me, backmux_inbox_size(store, me));
    if (backmux_chat_path(store, me, "active", path, sizeof(path)) == 0) (void)read_line_of(path, active, sizeof(active));
    snprintf(mark, sizeof(mark), "link %s", keep_as);
    /* chat opened here, or taken by another machine linked here: not there */
    if (p->looked && active[0] && strcmp(active, p->active) && strcmp(active, mark) && used + 12 < cap)
        used += (size_t)snprintf(out + used, cap - used, "chat taken\n");
    snprintf(p->active, sizeof(p->active), "%s", active);
    p->looked = true;
    if (!strcmp(active, mark)) used += send_draft(store, keep_as, me, out + used, cap - used);
    return used;
}

/* ---- receiving ------------------------------------------------------------ */

/* Whether name is the chat name of a machine linked here, other than skip. */
static bool a_links_name(const struct backmux_store *store, const char *skip, const char *name) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], theirs[ALIAS_MAX_LEN + 1];
    bool found = false;
    if (!name[0] || backmux_checked_snprintf(dir, sizeof(dir), "%s/links", store->base) != 0) return false;
    DIR *d = opendir(dir);
    for (struct dirent *e; d && !found && (e = readdir(d));) {
        size_t n = strlen(e->d_name);
        if (n <= 7 || strcmp(e->d_name + n - 7, ".person") || (n - 7 == strlen(skip) && !strncmp(e->d_name, skip, n - 7)))
            continue;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) == 0 &&
            read_line_of(path, theirs, sizeof(theirs)) == 0)
            found = !strcmp(theirs, name);
    }
    if (d) closedir(d);
    return found;
}

static void person(const struct backmux_store *store, const char *home, const char *keep_as, bool joins,
                   const char *name) {
    char path[BACKMUX_PATH_MAX], prev[ALIAS_MAX_LEN + 1] = "", own[ALIAS_MAX_LEN + 1] = "", was[ALIAS_MAX_LEN + 1];
    if (!backmux_valid_alias(name) || linked_path(store, keep_as, ".person", path, sizeof(path)) != 0) return;
    bool had = read_line_of(path, prev, sizeof(prev)) == 0;
    char line[ALIAS_MAX_LEN + 2];
    int k = snprintf(line, sizeof(line), "%s\n", name);
    remote_write_whole(path, line, (size_t)k);
    if (backmux_operator_name_peek(store, true, own, sizeof(own)) != 0 &&
        backmux_settings_get(home, "chat-name", own, sizeof(own)) != 0)
        own[0] = '\0'; /* no chat name yet: the setting is the one it gets */
    if (!strcmp(own, name)) return;
    bool follow = had ? !strcmp(own, prev) : joins && !a_links_name(store, keep_as, own);
    if (!follow || backmux_person_chat_rename(store, name, was, sizeof(was)) < 0) return; /* taken here */
    (void)backmux_settings_put(home, "chat-name", name);
}

static void taken(const struct backmux_store *store, const char *keep_as) {
    char me[ALIAS_MAX_LEN + 1], path[BACKMUX_PATH_MAX], line[ALIAS_MAX_LEN + 8];
    if (backmux_operator_name_peek(store, true, me, sizeof(me)) != 0 ||
        backmux_chat_path(store, me, "active", path, sizeof(path)) != 0)
        return;
    int k = snprintf(line, sizeof(line), "link %s\n", keep_as);
    remote_write_whole(path, line, (size_t)k);
}

struct by_name {
    const char *name;
    char id[ID_STR_LEN];
};

static int by_name_cb(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct by_name *b = ctx;
    if (!r || !r->has_name || strcmp(r->name, b->name)) return 0;
    snprintf(b->id, sizeof(b->id), "%s", id);
    return 1;
}

/* A draft that chat had on keep_as: chat/NAME.draft here, in the form a
 * workspace writes it ("KEY<TAB>LABEL", then the text), after any text
 * already there. */
static void draft(const struct backmux_store *store, const char *keep_as, const char *rest) {
    char where[8], name[ALIAS_MAX_LEN + 1], me[ALIAS_MAX_LEN + 1], path[BACKMUX_PATH_MAX];
    int at = 0;
    if (sscanf(rest, "%7s %64s %n", where, name, &at) != 2 || at <= 0) return;
    char *text = strdup(rest + at), *had = NULL;
    ssize_t len = text ? backmux_console_hex_decode(text) : -1;
    if (len < 0 || backmux_operator_name_peek(store, true, me, sizeof(me)) != 0 ||
        backmux_chat_path(store, me, "draft", path, sizeof(path)) != 0) {
        free(text);
        return;
    }
    size_t cap = 2 * ALIAS_MAX_LEN + 8 + (size_t)len;
    char *out = NULL;
    if (backmux_read_owned_file_no_symlink(path, &had) == 0) cap += strlen(had);
    out = malloc(cap + 1);
    size_t n = 0;
    if (out && had) {
        n = (size_t)snprintf(out, cap + 1, "%s", had);
    } else if (out) {
        struct by_name b = {.name = name};
        if (!strcmp(where, "away") && backmux_valid_alias(name))
            n = (size_t)snprintf(out, cap + 1, "%s@%s\t%s@%s\n", name, keep_as, name, keep_as);
        else if (!strcmp(where, "here") && backmux_valid_alias(name) &&
                 backmux_for_each_record(store->record_dir, by_name_cb, &b) > 0 && b.id[0])
            n = (size_t)snprintf(out, cap + 1, "%s\t%s\n", b.id, name);
        else
            n = (size_t)snprintf(out, cap + 1, "\t\n");
    }
    if (out && n + (size_t)len <= cap) {
        memcpy(out + n, text, (size_t)len);
        remote_write_whole(path, out, n + (size_t)len);
    }
    free(out), free(had), free(text);
}

bool linked_person_line(const struct backmux_store *store, const char *home, const char *keep_as, bool joins,
                        const char *line) {
    if (!strncmp(line, "person ", 7)) person(store, home, keep_as, joins, line + 7);
    else if (!strcmp(line, "chat taken")) taken(store, keep_as);
    else if (!strncmp(line, "draft ", 6)) draft(store, keep_as, line + 6);
    else return false;
    return true;
}
