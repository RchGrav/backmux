/* console/mux_chat.c - the person's chat as the compositor hosts it: its
 * files (owner, conversation log), the inbox, opening it on a pane, and the
 * pane list backmux swap reads. */
#include "mux.h"
#include "backmux/app.h"
#include "link_lists.h"

#include <dirent.h>

/* ---- chat --------------------------------------------------------------
 * Compositor-hosted chat uses the user's chat name and inbox. Opening chat
 * here claims display ownership from other terminals using that identity.
 * The conversation log (chat/<name>.log) preserves history across terminals. */

static int chat_path(const struct mux *m, const char *what, char *out, size_t n) {
    return backmux_chat_path(m->store, m->me, what, out, n);
}

bool mux_write_small(const char *path, const char *text, size_t len) {
    char tmp[BACKMUX_PATH_MAX + 16];
    if (backmux_checked_snprintf(tmp, sizeof(tmp), "%s.%d", path, (int)getpid()) != 0) return false;
    int fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return false;
    bool ok = backmux_write_all(fd, text, len) == 0;
    if (close(fd) != 0) ok = false;
    if (!ok || rename(tmp, path) != 0) {
        unlink(tmp);
        return false;
    }
    return true;
}

size_t mux_read_small(const char *path, char *out, size_t cap) {
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return 0;
    ssize_t n = read(fd, out, cap - 1);
    close(fd);
    if (n < 0) n = 0;
    out[n] = '\0';
    return (size_t)n;
}

/* Whether another terminal opened chat since: chat/<name>.active names it
 * (a terminal's process ID, or "link MACHINE"). A missing file names no
 * one, as while the chat name is renamed: the rename moves the file after
 * the name. */
static bool chat_elsewhere(const struct mux *m) {
    char path[BACKMUX_PATH_MAX], text[64];
    if (chat_path(m, "active", path, sizeof(path)) != 0 || !mux_read_small(path, text, sizeof(text))) return false;
    return atoi(text) != (int)getpid();
}

/* Who a name is: a process (its id, so a rename keeps the conversation) or a
 * sender outside any process (its inbox name). */
struct find_walk {
    const char *name;
    char id[ID_STR_LEN];
};

static int find_cb(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct find_walk *f = ctx;
    if (!r || !r->has_name || strcmp(r->name, f->name) != 0) return 0;
    snprintf(f->id, sizeof(f->id), "%s", id);
    return 1;
}

static bool call_id_of(const struct mux *m, const char *name, char *id, size_t n) {
    struct find_walk f = {.name = name};
    (void)backmux_for_each_record(m->store->record_dir, find_cb, &f);
    snprintf(id, n, "%s", f.id);
    return f.id[0] != '\0';
}

/* The conversation log (store/chat_log.c). */
static void log_line(struct mux *m, bool mine, const char *peer, const char *text, size_t len) {
    backmux_chat_log_line(m->store, m->me, mine, peer, text, len);
}

void mux_on_sent(void *app, const char *label, const char *text, size_t len) {
    log_line(app, true, label, text, len);
}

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

struct peer_entry {
    char name[ALIAS_MAX_LEN + 1];
    char id[ID_STR_LEN];
};

struct peer_map {
    struct peer_entry *v;
    size_t n, cap;
};

static const char *peer_map_find(const struct peer_map *pm, const char *name) {
    for (size_t i = 0; i < pm->n; i++) {
        if (strcmp(pm->v[i].name, name) == 0) return pm->v[i].id;
    }
    return NULL;
}

static int collect_peer_cb(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct peer_map *pm = ctx;
    if (!r || !r->has_name || !r->name[0] || peer_map_find(pm, r->name)) return 0;
    if (pm->n == pm->cap) {
        size_t cap = pm->cap ? pm->cap * 2 : 64;
        struct peer_entry *v = realloc(pm->v, cap * sizeof(*v));
        if (!v) return 1;
        pm->v = v;
        pm->cap = cap;
    }
    snprintf(pm->v[pm->n].name, sizeof(pm->v[pm->n].name), "%s", r->name);
    snprintf(pm->v[pm->n].id, sizeof(pm->v[pm->n].id), "%s", id);
    pm->n++;
    return 0;
}

/* Into chat, oldest first. live: lines a linked machine wrote since this
 * terminal started; a message received there is new here too (section 12,
 * rule 8: one person). */
static void replay_history(struct mux *m, struct hist *h, bool live) {
    struct peer_map pm = {0};
    struct bm_chat_addresses *book = h->n ? bm_chat_addresses_open(m->store->base) : NULL;
    bool use_map = h->n > 1;
    if (use_map) (void)backmux_for_each_record(m->store->record_dir, collect_peer_cb, &pm);
    if (h->n) qsort(h->v, h->n, sizeof(*h->v), by_time);
    for (size_t i = 0; i < h->n; i++) {
        struct hist_line *l = &h->v[i];
        char id[ID_STR_LEN];
        bool call = false;
        if (backmux_valid_id(l->peer)) {
            /* A linked log addressed this machine by process ID. */
            struct backmux_run_record record;
            char path[BACKMUX_PATH_MAX];
            if (!backmux_load_record_by_id(m->store->record_dir, l->peer, &record, path, sizeof(path))) {
                memcpy(id, record.id, sizeof(id));
                if (record.has_name) snprintf(l->peer, sizeof(l->peer), "%s", record.name);
                backmux_free_run_record(&record);
                call = true;
            }
        } else if (use_map) {
            const char *found = peer_map_find(&pm, l->peer);
            if (found) {
                snprintf(id, sizeof(id), "%s", found);
                call = true;
            }
        } else {
            call = call_id_of(m, l->peer, id, sizeof(id));
        }
        char key[130], display[130];
        bool linked = bm_chat_address(book, l->peer, key, display);
        const char *address = linked ? key : call ? id : l->peer;
        const char *label = linked ? display : l->peer;
        if (m->chat && live && !l->mine && !l->past) chat_inbound(m->chat, address, label, !call, l->text, l->len);
        else if (m->chat) chat_replay(m->chat, l->mine, address, label, !call, (time_t)l->at, l->text, l->len);
        free(l->text);
    }
    bm_chat_addresses_close(book);
    free(pm.v);
    free(h->v);
    if (h->n) m->dirty = true;
}

/* The history, into the chat window, the first time this terminal shows it. */
static void replay_log(struct mux *m) {
    char path[BACKMUX_PATH_MAX];
    if (bm_chat_history_is_loaded(m->chat_hist) || chat_path(m, "log", path, sizeof(path)) != 0) return;
    bm_chat_history_mark_loaded(m->chat_hist);
    struct gather g = {.past = true};
    off_t own = 0;
    read_history(m, NULL, path, &own, -1, 0, NULL, NULL, &g.h);
    each_history(m, gather_history, &g);
    replay_history(m, &g.h, false);
}

/* What linked machines' history gained since this terminal first looked:
 * into chat as it comes, from the start. */
static void look_history(struct mux *m) {
    struct gather g = {.past = false};
    each_history(m, gather_history, &g);
    bm_chat_history_mark_looked(m->chat_hist);
    replay_history(m, &g.h, true);
}

struct inbox_batch {
    struct mux *mux;
    struct bm_chat_addresses *book;
};

static int inbox_cb(time_t at, const char *from, const char *text, size_t len, void *ctx) {
    struct inbox_batch *batch = ctx;
    struct mux *m = batch->mux;
    char key[130], display[130];
    if (bm_chat_address(batch->book, from, key, display)) {
        if (m->chat) chat_inbound(m->chat, key, display, true, text, len);
        m->dirty = true;
        return 0;
    }
    (void)at;
    char id[ID_STR_LEN];
    bool call = call_id_of(m, from, id, sizeof(id));
    if (m->chat) chat_inbound(m->chat, call ? id : from, from, !call, text, len);
    m->dirty = true;
    return 0;
}

/* New messages in inbox name from *off on go into chat; *off moves past
 * them. Reading also keeps the name in use. */
static void read_inbox(struct mux *m, const char *name, off_t *off) {
    off_t end = 0;
    backmux_inbox_touch(m->store, name);
    if (backmux_inbox_size(m->store, name) <= *off) return;
    backmux_chat_log_inbox(m->store, name, m->me, *off); /* once, by the first to read it */
    struct inbox_batch batch = {m, bm_chat_addresses_open(m->store->base)};
    (void)backmux_inbox_read(m->store, name, *off, &end, inbox_cb, &batch);
    bm_chat_addresses_close(batch.book);
    if (end > *off) {
        *off = end;
        (void)backmux_inbox_mark_seen(m->store, name, end);
    }
}

/* The chat name was renamed (backmux config set chat-name, here or in
 * another terminal): answer to the new one, and keep the old one in memory,
 * still read, until this terminal ends. Why: an agent that was told the old
 * name can still reply to it. */
static void follow_rename(struct mux *m) {
    char key[64], name[ALIAS_MAX_LEN + 1];
    if (!backmux_inbox_renamed(m->store, m->me)) return;
    backmux_inbox_person_key(key, sizeof(key));
    if (backmux_inbox_find(m->store, key, name, sizeof(name)) != 0) return;
    memmove(&m->was[1], &m->was[0], sizeof(m->was) - sizeof(m->was[0])); /* the oldest goes when all are kept */
    snprintf(m->was[0].name, sizeof(m->was[0].name), "%s", m->me);
    m->was[0].off = m->inbox_off;
    for (size_t i = 0; i < sizeof(m->was) / sizeof(m->was[0]); i++)
        if (!strcmp(m->was[i].name, name)) m->was[i].name[0] = '\0'; /* an old name taken back starts afresh */
    snprintf(m->me, sizeof(m->me), "%s", name);
    m->inbox_off = 0;
    if (m->chat) chat_ready(m->chat, m->trows, m->tcols, m->now); /* chat reads the name again (its title) */
    m->dirty = true;
}

/* The terminal ends: the old chat names it kept go with it. */
void mux_chat_release(struct mux *m) {
    for (size_t i = 0; i < sizeof(m->was) / sizeof(m->was[0]); i++)
        if (m->was[i].name[0]) backmux_inbox_release(m->store, m->was[i].name);
}

/* The draft moves with chat (docs/linked-workspaces.md, section 12, rule
 * 6): the terminal that loses chat writes its unsent message to
 * chat/<name>.draft, "CALL_ID<TAB>LABEL" then the text, and the terminal
 * that has chat puts it before what is typed there. */
#define DRAFT_MAX (64 * 1024 + 256)

static void give_draft(struct mux *m) {
    char path[BACKMUX_PATH_MAX], call[BACKMUX_AT_MACHINE_MAX], label[ALIAS_MAX_LEN + ID_STR_LEN + 16];
    size_t len = chat_draft(m->chat, NULL, 0, call, sizeof(call), label, sizeof(label));
    char *buf = len ? malloc(DRAFT_MAX) : NULL;
    if (!buf || chat_path(m, "draft", path, sizeof(path)) != 0) {
        free(buf);
        return;
    }
    int head = snprintf(buf, DRAFT_MAX, "%s\t%s\n", call, label);
    size_t n = chat_draft(m->chat, buf + head, DRAFT_MAX - (size_t)head, NULL, 0, NULL, 0);
    if (n > DRAFT_MAX - (size_t)head) n = DRAFT_MAX - (size_t)head;
    if (mux_write_small(path, buf, (size_t)head + n)) chat_set_draft(m->chat, "", 0);
    free(buf);
}

static void take_draft(struct mux *m) {
    char path[BACKMUX_PATH_MAX];
    if (chat_path(m, "draft", path, sizeof(path)) != 0 || !backmux_path_exists(path)) return;
    char *buf = malloc(2 * DRAFT_MAX);
    if (!buf) {
        (void)unlink(path);
        return;
    }
    size_t n = mux_read_small(path, buf, DRAFT_MAX);
    (void)unlink(path);
    char *nl = n ? memchr(buf, '\n', n) : NULL, *tab = nl ? memchr(buf, '\t', (size_t)(nl - buf)) : NULL;
    if (tab) {
        *tab = *nl = '\0';
        if (buf[0]) {
            struct bm_chat_addresses *book = strchr(buf, '@') ? bm_chat_addresses_open(m->store->base) : NULL;
            char key[130], display[130];
            bool linked = bm_chat_address(book, buf, key, display);
            chat_open_on(m->chat, linked ? key : buf, linked ? display : tab + 1);
            bm_chat_addresses_close(book);
        }
        size_t text = n - (size_t)(nl + 1 - buf), here = chat_draft(m->chat, NULL, 0, NULL, 0, NULL, 0);
        memmove(buf, nl + 1, text);
        (void)chat_draft(m->chat, buf + text, DRAFT_MAX, NULL, 0, NULL, 0); /* typed here meanwhile: after it */
        chat_set_draft(m->chat, buf, text + (here < DRAFT_MAX ? here : DRAFT_MAX));
        m->dirty = true;
    }
    free(buf);
}

void mux_arm_requests(struct mux *m) {
    static const char *const subdirs[3] = {"chat", "inbox", "links"};
    backmux_event_watch_close(&m->requests);
    for (int i = 0; i < 3; i++) {
        char dir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dir, sizeof(dir), "%s/%s", m->store->base, subdirs[i]) == 0) {
            (void)backmux_mkdir_p_mode(dir, 0700);
            (void)backmux_event_watch_add_dir_updates(&m->requests, dir);
        }
    }
#ifdef __APPLE__
    char msgs[BACKMUX_PATH_MAX];
    if (m->me[0] && backmux_inbox_msgs_path(m->store, m->me, msgs, sizeof(msgs)) == 0)
        (void)backmux_event_watch_add_file(&m->requests, -1, msgs);
    for (size_t i = 0; i < sizeof(m->was) / sizeof(m->was[0]); i++) {
        if (m->was[i].name[0] && backmux_inbox_msgs_path(m->store, m->was[i].name, msgs, sizeof(msgs)) == 0)
            (void)backmux_event_watch_add_file(&m->requests, -1, msgs);
    }
#endif
}

void mux_chat_look(struct mux *m) {
    if (!m->me[0] || (!m->chat_dirty && m->now < m->next_look)) return;
    m->next_look = m->now + (!m->requests.watching_path ? MUX_LOOK_MS
                            : (m->was[0].name[0] ? 5000 : (int64_t)BACKMUX_INBOX_TTL_S * 500));
    follow_rename(m);
    read_inbox(m, m->me, &m->inbox_off);
    for (size_t i = 0; i < sizeof(m->was) / sizeof(m->was[0]); i++)
        if (m->was[i].name[0]) read_inbox(m, m->was[i].name, &m->was[i].off);
    look_history(m);
    /* Another terminal opened chat: it moved there, with the draft. */
    bool drafted = m->chat && chat_draft(m->chat, NULL, 0, NULL, 0, NULL, 0) > 0;
    if (m->chat && (chat_visible(m->chat) || drafted) && chat_elsewhere(m)) {
        if (drafted) give_draft(m);
        if (chat_visible(m->chat)) chat_put_away(m->chat);
        m->dirty = true;
    } else if (m->chat && chat_visible(m->chat)) {
        take_draft(m);
    }
}

void mux_chat_to_app(void *app, const unsigned char *bytes, size_t n) {
    mux_to_pane(app, bytes, n);
}

void mux_chat_pointer(void *app, int b, int x, int y, bool release) {
    mux_handle_mouse(app, b, x, y, release);
}

/* Open chat for the active pane, focus a visible chat window, or hide it
 * when it already has keyboard focus. Claim this identity's chat display. */
void mux_chat_key_pressed(struct mux *m) {
    if (!m->chat) {
        mux_notice(m, "chat unavailable: could not initialize this terminal's chat identity");
        return;
    }
    char path[BACKMUX_PATH_MAX], text[32];
    if (chat_path(m, "active", path, sizeof(path)) == 0) {
        int k = snprintf(text, sizeof(text), "%d\n", (int)getpid());
        mux_write_small(path, text, (size_t)k);
    }
    replay_log(m);
    m->fl = FL_NONE; /* the pane list and the Record Manager are up alone */
    m->pn.keys = PANEL_NONE, m->pn.chat_top = true; /* chat comes up over the map panels */
    struct pane *f = m->active;
    /* on the agent in focus, if it is one; chat talks only to agents */
    if (m->floats && bm_float_is_shelved(m->floats, BM_FLOAT_CHAT)) {
        bm_float_unshelve(m->floats, BM_FLOAT_CHAT, m->now);
        if (!chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    } else if (!chat_visible(m->chat) && f && f->id[0] && f->agent[0]) chat_open_on(m->chat, f->id, f->name);
    else if (chat_has_keyboard(m->chat)) chat_put_away(m->chat);
    else chat_toggle(m->chat);
    if (chat_has_keyboard(m->chat)) chat_come_back(m->chat, m->now); /* the keyboard back in chat: the window too */
    if (m->floats && chat_visible(m->chat)) {
        int cx = 0, cy = 0, cw = 0, ch = 0;
        chat_rect(m->chat, &cx, &cy, &cw, &ch);
        bm_float_open(m->floats, BM_FLOAT_CHAT, (int16_t)cx, (int16_t)cy,
                      (uint16_t)cw, (uint16_t)ch, 28, 6);
    }
    m->dirty = true;
}

/* chat/mux.<pid>: which panes this terminal shows, for backmux swap from
 * any shell or agent: "view W" (the window the view starts on, 0-based, in
 * its zone), "viewport X Y" (the view's top-left place), "viewsize N" (N by
 * N quads), then one "PLACE ID
 * NAME" per pane, its address in the base ("32C"), then one "shown PLACE
 * NAME" per pane as the view shows it. */
void mux_advertise(struct mux *m) {
    if (!m->advertise) return;
    m->advertise = false;
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", m->store->base) != 0 || backmux_mkdir_p_mode(dir, 0700) != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%s/mux.%d", dir, (int)getpid()) != 0)
        return;
    /* a line for each pane where it lives and one where it is shown */
    size_t size = (size_t)mux_pane_total(m) * 2 * (ID_STR_LEN + 2 * ALIAS_MAX_LEN + 24) + 64;
    char *buf = malloc(size);
    if (!buf) return;
    size_t k = (size_t)snprintf(buf, size, "view %d\nviewport %d %d\nviewsize %d %d\n", mux_view_window(m), m->vx, m->vy,
                                mux_view_w(m), mux_view_h(m));
    for (int r = 0; r < MUX_SLOTS; r++) { /* in the reading order of addresses */
        int i = mux_rank_slot(r);
        if (m->base[i] && k < size) {
            char at[4];
            mux_place_address(i, at);
            /* "here": connected in this terminal; the machine's map holds
             * panes other terminals show as well */
            k += (size_t)snprintf(buf + k, size - k, "%s %s %s%s\n", at, m->base[i]->id[0] ? m->base[i]->id : "-",
                                  m->base[i]->name, m->base[i]->rfd >= 0 ? " here" : "");
        }
    }
    mux_write_small(path, buf, k < size ? k : size - 1);
    free(buf);
}

/* The window off pane p - if it covers it, or always - at the size chat
 * starts at, to the corner of the screen nearest it that is clear of p: top
 * right, where chat starts, with one pane; the other side with two side by
 * side. Why corners of the screen and that size: a window that grew, shrank
 * or stopped mid-screen with the pane it went to read as broken. */
void mux_chat_avoid(struct mux *m, struct pane *p, bool always) {
    struct chat *c = m->chat;
    if (!c || !chat_visible(c) || !p || !p->visible) return;
    if (m->floats && bm_float_is_pinned(m->floats, BM_FLOAT_CHAT)) return;
    int cx, cy, cw, ch, top = mux_info_on(m) ? p->brow : p->row;
    chat_rect(c, &cx, &cy, &cw, &ch);
    if (!always && (cx >= p->col + p->cols || cx + cw <= p->col || cy >= p->row + p->rows || cy + ch <= top)) return;
    int x, y, w, h;
    chat_start_place(c, &x, &y, &w, &h); /* the top right corner */
    int right = x, left = 1, high = y, low = m->arows - h - 1 > y ? m->arows - h - 1 : y;
    const int corner[4][2] = {{right, high}, {left, high}, {right, low}, {left, low}};
    long best = -1;
    for (int i = 0; i < 4; i++) {
        int kx = corner[i][0], ky = corner[i][1];
        if (!(kx >= p->col + p->cols || kx + w <= p->col || ky >= p->row + p->rows || ky + h <= top)) continue;
        long d = (long)(kx - cx) * (kx - cx) + (long)(ky - cy) * (ky - cy);
        if (best < 0 || d < best) best = d, x = kx, y = ky;
    }
    /* Keep the interface readable even when a split is narrower than chat.
     * Hiding chat keeps the draft. The prefix followed by c reopens it. */
    if (best < 0 && p->interface) chat_put_away(c);
    else chat_step_aside(c, x, y, w, h, m->now);
    m->dirty = true;
}

/* A click in a pane is the person leaving chat for it: the window goes to
 * the size chat starts at, out of that pane's way (mux_chat_avoid), and
 * stays open. The focus moving to a pane the window covers moves it too
 * (mux_set_focus). A click on the window brings it back to the place and
 * size the person gave it. Both moves slide (chat_window.c), so
 * the person sees where it went. */
void mux_chat_click(struct mux *m, int row, int col) {
    struct chat *c = m->chat;
    if (!c || !chat_visible(c)) return;
    if (chat_covers(c, row, col)) {
        chat_come_back(c, m->now);
        m->dirty = true;
        return;
    }
    mux_chat_avoid(m, mux_pane_at(m, row, col), true);
}

bool mux_chat_quick_keys(struct mux *m) {
    return m->chat && chat_visible(m->chat) && !chat_has_keyboard(m->chat) &&
           m->active && m->active->visible && m->active->prompt_empty &&
           mux_pane_idle_shell(m, m->active);
}
