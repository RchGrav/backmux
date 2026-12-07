/* console/mux_chat.c - the person's chat as the compositor hosts it: its
 * files (owner, conversation log), the inbox, opening it on a pane, and the
 * pane list backmux swap reads. */
#include "mux.h"
#include "link_lists.h"

#include <dirent.h>
#include <sys/file.h>

/* ---- chat --------------------------------------------------------------
 * Compositor-hosted chat uses the user's chat name and inbox. Opening chat
 * here claims display ownership from other terminals using that identity.
 * The conversation log (chat/<name>.log) preserves history across terminals. */

static int chat_path_of(const struct mux *m, const char *name, const char *what, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", m->store->base) != 0) return -1;
    if (backmux_mkdir_p_mode(dir, 0700) != 0) return -1;
    return backmux_checked_snprintf(out, n, "%s/%s.%s", dir, name, what);
}

static int chat_path(const struct mux *m, const char *what, char *out, size_t n) {
    return chat_path_of(m, m->me, what, out, n);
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

static bool chat_mine(const struct mux *m) {
    char path[BACKMUX_PATH_MAX], text[64];
    if (chat_path(m, "active", path, sizeof(path)) != 0) return true;
    if (!mux_read_small(path, text, sizeof(text))) return false;
    return atoi(text) == (int)getpid();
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

/* The conversation log: every line in and out. "UNIXTIME DIR PEER HEXTEXT",
 * DIR > sent, < received. */
static void log_line(struct mux *m, bool mine, const char *peer, const char *text, size_t len) {
    char path[BACKMUX_PATH_MAX];
    if (chat_path(m, "log", path, sizeof(path)) != 0) return;
    size_t cap = 64 + BACKMUX_AT_MACHINE_MAX + 2 * len;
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
    bool mine;
    char peer[BACKMUX_AT_MACHINE_MAX];
    char *text;
    size_t len;
};

struct hist {
    struct hist_line *v;
    size_t n, cap;
};

/* The whole lines of path from *off on, into h; *off moves past them. A
 * linked machine's (machine set) names its peers as that machine does: a
 * process there is name@machine here, and one named with this machine's
 * name there (as) is plain here. */
static void read_history(const char *path, off_t *off, const char *machine, const char *as, struct hist *h) {
    FILE *f = fopen(path, "re");
    if (!f || fseeko(f, *off, SEEK_SET) != 0) {
        if (f) fclose(f);
        return;
    }
    char *line = NULL;
    size_t cap = 0;
    ssize_t got;
    while ((got = getline(&line, &cap, f)) > 0 && line[got - 1] == '\n') {
        *off += got;
        struct hist_line l = {.order = h->n};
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
            unsigned v = 0;
            if (sscanf(line + at_text + i, "%2x", &v) != 1) break;
            l.text[l.len++] = (char)v;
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

/* The offset read so far in machine id's history. */
static off_t *history_seen(struct mux *m, const char *id) {
    size_t n = sizeof(m->chat_from) / sizeof(m->chat_from[0]);
    for (size_t i = 0; i < n; i++)
        if (!strcmp(m->chat_from[i].id, id)) return &m->chat_from[i].off;
    for (size_t i = 0; i < n; i++)
        if (!m->chat_from[i].id[0]) {
            snprintf(m->chat_from[i].id, sizeof(m->chat_from[i].id), "%s", id);
            m->chat_from[i].off = 0;
            return &m->chat_from[i].off;
        }
    return NULL;
}

static void gather_history(struct mux *m, const char *id, const char *path, const char *machine, void *ctx) {
    char as[ALIAS_MAX_LEN + 1];
    off_t *seen = history_seen(m, id);
    if (seen) read_history(path, seen, machine, link_lists_known_as(m->store, machine, as, sizeof(as)) ? as : NULL, ctx);
}

static int by_time(const void *a, const void *b) {
    const struct hist_line *x = a, *y = b;
    if (x->at != y->at) return x->at < y->at ? -1 : 1;
    return x->order < y->order ? -1 : x->order > y->order;
}

/* Into chat, oldest first. */
static void replay_history(struct mux *m, struct hist *h) {
    if (h->n) qsort(h->v, h->n, sizeof(*h->v), by_time);
    for (size_t i = 0; i < h->n; i++) {
        struct hist_line *l = &h->v[i];
        char id[ID_STR_LEN];
        bool call = call_id_of(m, l->peer, id, sizeof(id));
        if (m->chat) chat_replay(m->chat, l->mine, call ? id : l->peer, l->peer, !call, (time_t)l->at, l->text, l->len);
        free(l->text);
    }
    free(h->v);
    if (h->n) m->dirty = true;
}

/* The history, into the chat window, the first time this terminal shows it. */
static void replay_log(struct mux *m) {
    char path[BACKMUX_PATH_MAX];
    if (m->chat_loaded || chat_path(m, "log", path, sizeof(path)) != 0) return;
    m->chat_loaded = true;
    struct hist h = {0};
    off_t own = 0;
    read_history(path, &own, NULL, NULL, &h);
    each_history(m, gather_history, &h);
    replay_history(m, &h);
}

/* What linked machines' history gained since: into chat. */
static void look_history(struct mux *m) {
    if (!m->chat_loaded) return;
    struct hist h = {0};
    each_history(m, gather_history, &h);
    replay_history(m, &h);
}

static int inbox_cb(time_t at, const char *from, const char *text, size_t len, void *ctx) {
    struct mux *m = ctx;
    (void)at;
    char id[ID_STR_LEN];
    bool call = call_id_of(m, from, id, sizeof(id));
    if (m->chat) chat_inbound(m->chat, call ? id : from, from, !call, text, len);
    m->dirty = true;
    return 0;
}

static int log_cb(time_t at, const char *from, const char *text, size_t len, void *ctx) {
    (void)at;
    log_line(ctx, false, from, text, len);
    return 0;
}

/* Each message of inbox name goes into the conversation log once, by the
 * workspace that reads it first: chat/<name>.logged holds how far into the
 * inbox the log has it, under a lock. With no such file yet, the log starts
 * at `from`, where this workspace starts to show messages. */
static void log_inbox(struct mux *m, const char *name, off_t from) {
    char path[BACKMUX_PATH_MAX], text[32];
    if (chat_path_of(m, name, "logged", path, sizeof(path)) != 0) return;
    int fd = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return;
    if (flock(fd, LOCK_EX) == 0) {
        ssize_t n = pread(fd, text, sizeof(text) - 1, 0);
        off_t logged = from, size = backmux_inbox_size(m->store, name), end = 0;
        if (n > 0) text[n] = '\0', logged = (off_t)strtoll(text, NULL, 10);
        if (logged > size) logged = from < size ? from : size; /* the inbox began again */
        if (size > logged && backmux_inbox_read(m->store, name, logged, &end, log_cb, m) >= 0 && end > logged) {
            int k = snprintf(text, sizeof(text), "%lld\n", (long long)end);
            (void)(ftruncate(fd, 0) == 0 && pwrite(fd, text, (size_t)k, 0) == k); /* else logged again next time */
        }
        (void)flock(fd, LOCK_UN);
    }
    close(fd);
}

/* New messages in inbox name from *off on go into chat; *off moves past
 * them. Reading also keeps the name in use. */
static void read_inbox(struct mux *m, const char *name, off_t *off) {
    off_t end = 0;
    backmux_inbox_touch(m->store, name);
    if (backmux_inbox_size(m->store, name) <= *off) return;
    log_inbox(m, name, *off);
    (void)backmux_inbox_read(m->store, name, *off, &end, inbox_cb, m);
    if (end > *off) {
        *off = end;
        (void)backmux_inbox_mark_seen(m->store, name, end);
    }
}

/* The chat name was renamed (backmux config set chat-name, here or in
 * another terminal): answer to the new one, and keep the old one in memory,
 * still read, until this workspace ends. Why: an agent that was told the old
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

/* The workspace ends: the old chat names it kept go with it. */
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
    size_t n = buf ? mux_read_small(path, buf, DRAFT_MAX) : 0;
    (void)unlink(path);
    char *nl = n ? memchr(buf, '\n', n) : NULL, *tab = nl ? memchr(buf, '\t', (size_t)(nl - buf)) : NULL;
    if (tab) {
        *tab = *nl = '\0';
        if (buf[0]) chat_open_on(m->chat, buf, tab + 1); /* the conversation it was written in */
        size_t text = n - (size_t)(nl + 1 - buf), here = chat_draft(m->chat, NULL, 0, NULL, 0, NULL, 0);
        memmove(buf, nl + 1, text);
        (void)chat_draft(m->chat, buf + text, DRAFT_MAX, NULL, 0, NULL, 0); /* typed here meanwhile: after it */
        chat_set_draft(m->chat, buf, text + (here < DRAFT_MAX ? here : DRAFT_MAX));
        m->dirty = true;
    }
    free(buf);
}

void mux_chat_look(struct mux *m) {
    if (!m->me[0] || m->now < m->next_look) return;
    m->next_look = m->now + MUX_LOOK_MS;
    follow_rename(m);
    read_inbox(m, m->me, &m->inbox_off);
    for (size_t i = 0; i < sizeof(m->was) / sizeof(m->was[0]); i++)
        if (m->was[i].name[0]) read_inbox(m, m->was[i].name, &m->was[i].off);
    look_history(m);
    /* Another terminal opened chat: it moved there, with the draft. */
    bool drafted = m->chat && chat_draft(m->chat, NULL, 0, NULL, 0, NULL, 0) > 0;
    if (m->chat && (chat_visible(m->chat) || drafted) && !chat_mine(m)) {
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
    if (!chat_visible(m->chat) && f && f->id[0] && f->agent[0]) chat_open_on(m->chat, f->id, f->name);
    else if (chat_has_keyboard(m->chat)) chat_put_away(m->chat);
    else chat_toggle(m->chat);
    m->dirty = true;
}

/* chat/mux.<pid>: which panes this terminal shows, for backmux swap from
 * any shell or agent: "view W" (the window the view starts on, 0-based, in
 * its zone), "viewport X Y" (the view's top-left place), then one "PLACE ID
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
    size_t k = (size_t)snprintf(buf, size, "view %d\nviewport %d %d\n", mux_view_window(m), m->vx, m->vy);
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
    /* and where the view shows each: "shown PLACE NAME" (sort, spread and
     * pack move panes on screen, never in the base) */
    for (int r = 0; r < MUX_SLOTS; r++) {
        int i = mux_rank_slot(r);
        if (m->shown[i] && k < size) {
            char at[4];
            mux_place_address(i, at);
            k += (size_t)snprintf(buf + k, size - k, "shown %s %s\n", at, m->shown[i]->name);
        }
    }
    mux_write_small(path, buf, k < size ? k : size - 1);
    free(buf);
}
