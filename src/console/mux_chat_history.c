/* console/mux_chat_history.c - loading, merging, and replaying local and
 * linked-machine conversation history into the compositor chat window. */
#include "mux_chat_int.h"
#include "backmux/app.h"
#include "link_lists.h"

#include <dirent.h>

/* ---- the history: this machine's log, and linked machines' --------------
 * The link keeps each linked machine's conversation logs in
 * <store>/links/chat-ID.log (runtime/linked_chat.c), in the same form. Chat
 * shows them all, merged by time (docs/linked-workspaces.md, section 12,
 * rule 5). */

struct hist_line {
    long long at;
    size_t order;
    bool mine, past; /* past: history the link brought when it connected */
    char peer[BACKMUX_AT_MACHINE_MAX];
    char *text;
    size_t len;
};

struct hist {
    struct hist_line *v;
    size_t n, cap;
};

static inline int hex_nibble(unsigned char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

/* The whole lines of path from *off on, up to limit (-1: the end), into h;
 * *off moves past them. The lines before past are history. A linked
 * machine's (machine set) names its peers as that machine does: a process
 * there is name@machine here, and one named with this machine's name there
 * (as) is plain here. */
static void read_history(const struct mux *m, const char *peer_id, const char *path, off_t *off, off_t limit,
                         off_t past, const char *machine, const char *as, struct hist *h) {
    FILE *f = fopen(path, "re");
    if (!f || fseeko(f, *off, SEEK_SET) != 0) {
        if (f) fclose(f);
        return;
    }
    char *line = NULL;
    size_t cap = 0;
    ssize_t got;
    while ((limit < 0 || *off < limit) && (got = getline(&line, &cap, f)) > 0 && line[got - 1] == '\n') {
        off_t line_off = *off;
        struct hist_line l = {.order = h->n, .past = *off < past};
        *off += got;
        if (peer_id && !bm_chat_history_admit_line(m->chat_hist, peer_id, (uint64_t)line_off)) continue;
        char dir = 0, peer[BACKMUX_AT_MACHINE_MAX];
        int at_text = 0;
        if (sscanf(line, "%lld %c %129s %n", &l.at, &dir, peer, &at_text) < 3 || at_text <= 0) continue;
        char *at = strchr(peer, '@');
        if (machine && !at) snprintf(l.peer, sizeof(l.peer), "%.*s@%s", ALIAS_MAX_LEN, peer, machine);
        else snprintf(l.peer, sizeof(l.peer), "%.*s", (int)(machine && as && !strcmp(at + 1, as) ? at - peer : (long)strlen(peer)), peer);
        size_t hl = strcspn(line + at_text, "\n");
        if (h->n == h->cap) {
            struct hist_line *v = realloc(h->v, (h->cap = h->cap ? h->cap * 2 : 64) * sizeof(*v));
            if (!v) break;
            h->v = v;
        }
        if (!(l.text = malloc(hl / 2 + 1))) break;
        for (size_t i = 0; i + 1 < hl; i += 2) {
            int hi = hex_nibble((unsigned char)line[at_text + i]);
            int lo = hex_nibble((unsigned char)line[at_text + i + 1]);
            if (hi < 0 || lo < 0) break;
            l.text[l.len++] = (char)((hi << 4) | lo);
        }
        l.mine = dir == '>';
        h->v[h->n++] = l;
    }
    free(line);
    fclose(f);
}

/* Each linked machine's history file: its store ID, the file, and the
 * machine's name here. */
static void each_history(const struct mux *m, void (*fn)(struct mux *, const char *, const char *, const char *, void *),
                         void *ctx) {
    char dir[BACKMUX_PATH_MAX], self[32] = "", path[BACKMUX_PATH_MAX], *text = NULL;
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/links", m->store->base) != 0) return;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/self", dir) == 0 && backmux_read_owned_file_no_symlink(path, &text) == 0) {
        snprintf(self, sizeof(self), "%.*s", (int)strcspn(text, "\n"), text);
        free(text);
    }
    DIR *d = opendir(dir);
    for (struct dirent *e; d && (e = readdir(d));) {
        char id[24], machine[ALIAS_MAX_LEN + 1] = "";
        size_t n = strlen(e->d_name);
        if (n != 5 + 16 + 4 || strncmp(e->d_name, "chat-", 5) || strcmp(e->d_name + n - 4, ".log")) continue;
        snprintf(id, sizeof(id), "%.16s", e->d_name + 5);
        if (!strcmp(id, self) || backmux_checked_snprintf(path, sizeof(path), "%s/chat-%s.seen", dir, id) != 0) continue;
        if (!link_lists_machine_name(m->store, backmux_console_home(), id, machine, sizeof(machine)) &&
            backmux_read_owned_file_no_symlink(path, &text) == 0) {
            if (sscanf(text, "machine %64s", machine) != 1) machine[0] = '\0';
            free(text);
        }
        if (machine[0] && backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) == 0)
            fn((struct mux *)m, id, path, machine, ctx);
    }
    if (d) closedir(d);
}

/* A linked machine's history: what it gained since this terminal looked
 * (struct gather's past false), or what it had before (past). */
struct gather {
    struct hist h;
    bool past;
};

static void gather_history(struct mux *m, const char *id, const char *path, const char *machine, void *ctx) {
    struct gather *g = ctx;
    char as[ALIAS_MAX_LEN + 1];
    const char *known = link_lists_known_as(m->store, machine, as, sizeof(as)) ? as : NULL;
    char past_path[BACKMUX_PATH_MAX], text[32];
    struct stat st;
    uint64_t start = 0, fsize = stat(path, &st) == 0 && st.st_size > 0 ? (uint64_t)st.st_size : 0;
    int64_t limit = -1;
    if (!bm_chat_history_begin_peer(m->chat_hist, id, fsize, g->past, &start, &limit)) return;
    off_t from = (off_t)start, past = 0;
    /* chat-ID.past: where the history the link brought ends (runtime/linked_chat.c) */
    if (backmux_checked_snprintf(past_path, sizeof(past_path), "%.*s.past", (int)strlen(path) - 4, path) == 0 &&
        mux_read_small(past_path, text, sizeof(text)))
        past = (off_t)strtoll(text, NULL, 10);
    read_history(m, id, path, &from, (off_t)limit, g->past ? 0 : past, machine, known, &g->h);
    if (!g->past) bm_chat_history_set_live_offset(m->chat_hist, id, (uint64_t)from);
}

static int by_time(const void *a, const void *b) {
    const struct hist_line *x = a, *y = b;
    if (x->at != y->at) return x->at < y->at ? -1 : 1;
    return x->order < y->order ? -1 : x->order > y->order;
}

/* Resolve a history peer label into (address, label, is_call) using both
 * `bm_chat_address` (linked/peer canonicalization) and the O(1) `BmChatCache`. */
static void resolve_history_peer(const struct mux *m, struct bm_chat_addresses *book,
                                 const char *raw_peer, char *id_buf, size_t id_cap,
                                 char *peer_buf, size_t peer_cap,
                                 char *key_buf, char *disp_buf,
                                 const char **address_out, const char **label_out, bool *call_out) {
    snprintf(peer_buf, peer_cap, "%s", raw_peer);
    bool call = false;
    if (backmux_valid_id(peer_buf)) {
        /* A linked log addressed this machine by process ID. */
        struct backmux_run_record record;
        char path[BACKMUX_PATH_MAX];
        if (!backmux_load_record_by_id(m->store->record_dir, peer_buf, &record, path, sizeof(path))) {
            snprintf(id_buf, id_cap, "%s", record.id);
            if (record.has_name) snprintf(peer_buf, peer_cap, "%s", record.name);
            backmux_free_run_record(&record);
            call = true;
        }
    } else {
        call = mux_chat_call_id_of(m, peer_buf, id_buf, id_cap);
    }
    bool linked = bm_chat_address(book, peer_buf, key_buf, disp_buf);
    *address_out = linked ? key_buf : call ? id_buf : peer_buf;
    *label_out = linked ? disp_buf : peer_buf;
    *call_out = call;
}

/* Into chat, oldest first. live: lines a linked machine wrote since this
 * terminal started; a message received there is new here too (section 12,
 * rule 8: one person). */
static void replay_history(struct mux *m, struct hist *h, bool live) {
    struct bm_chat_addresses *book = h->n ? bm_chat_addresses_open(m->store->base) : NULL;
    if (h->n) qsort(h->v, h->n, sizeof(*h->v), by_time);
    for (size_t i = 0; i < h->n; i++) {
        struct hist_line *l = &h->v[i];
        char id[ID_STR_LEN], peer_buf[BM_CHAT_ADDRESS_CAP];
        char key[BM_CHAT_ADDRESS_CAP], display[BM_CHAT_ADDRESS_CAP];
        const char *address = NULL, *label = NULL;
        bool call = false;
        resolve_history_peer(m, book, l->peer, id, sizeof(id), peer_buf, sizeof(peer_buf),
                             key, display, &address, &label, &call);
        if (m->chat && live && !l->mine && !l->past) chat_inbound(m->chat, address, label, !call, l->text, l->len);
        else if (m->chat) chat_replay(m->chat, l->mine, address, label, !call, (time_t)l->at, l->text, l->len);
        free(l->text);
    }
    bm_chat_addresses_close(book);
    free(h->v);
    if (h->n) m->dirty = true;
}

static void drain_async_history(void *app) {
    struct mux *m = app;
    if (!m || !m->chat || !m->chat_hist) return;
    struct bm_chat_history_line line;
    struct bm_chat_addresses *book = NULL;
    bool any = false;
    while (bm_chat_history_take_line(m->chat_hist, &line)) {
        if (!book) book = bm_chat_addresses_open(m->store->base);
        char id[ID_STR_LEN], peer_buf[BM_CHAT_ADDRESS_CAP];
        char key[BM_CHAT_ADDRESS_CAP], display[BM_CHAT_ADDRESS_CAP];
        const char *address = NULL, *label = NULL;
        bool call = false;
        resolve_history_peer(m, book, line.peer, id, sizeof(id), peer_buf, sizeof(peer_buf),
                             key, display, &address, &label, &call);
        chat_replay(m->chat, line.mine, address, label, !call,
                    (time_t)line.at, line.text, line.text_len);
        any = true;
    }
    bm_chat_addresses_close(book);
    if (any) m->dirty = true;
}

static void stage_linked_history(struct mux *m, const char *id, const char *path, const char *machine, void *ctx) {
    (void)ctx;
    char as[ALIAS_MAX_LEN + 1];
    const char *known = link_lists_known_as(m->store, machine, as, sizeof(as)) ? as : NULL;
    struct stat st;
    uint64_t start = 0, fsize = stat(path, &st) == 0 && st.st_size > 0 ? (uint64_t)st.st_size : 0;
    int64_t limit = -1;
    if (!bm_chat_history_begin_peer(m->chat_hist, id, fsize, true, &start, &limit)) return;
    bm_chat_history_stage_source(m->chat_hist, id, path, limit, machine, known);
}

/* Load the tail-first bounded page of conversation history asynchronously
 * via background worker + wake pipe instead of blocking Ctrl-Space c. */
void mux_chat_replay_log(struct mux *m) {
    char path[BACKMUX_PATH_MAX];
    if (m->chat && m->chat_hist) chat_bind_history(m->chat, m->chat_hist, drain_async_history);
    if (bm_chat_history_is_loaded(m->chat_hist) || mux_chat_path(m, "log", path, sizeof(path)) != 0) return;
    bm_chat_history_mark_loaded(m->chat_hist);
    bm_chat_history_stage_source(m->chat_hist, NULL, path, -1, NULL, NULL);
    each_history(m, stage_linked_history, NULL);
    (void)bm_chat_history_start_async(m->chat_hist);
}

/* What linked machines' history gained since this terminal first looked:
 * into chat as it comes, from the start. */
void mux_chat_look_history(struct mux *m) {
    struct gather g = {.past = false};
    each_history(m, gather_history, &g);
    bm_chat_history_mark_looked(m->chat_hist);
    replay_history(m, &g.h, true);
}
