/* console/mux_chat.c - the person's chat as the compositor hosts it: its
 * files (owner, conversation log), the inbox, opening it on a pane, and the
 * pane list backmux swap reads. */
#include "mux_chat_int.h"
#include "backmux/app.h"

/* ---- chat --------------------------------------------------------------
 * Compositor-hosted chat uses the user's chat name and inbox. Opening chat
 * here claims display ownership from other terminals using that identity.
 * The conversation log (chat/<name>.log) preserves history across terminals. */

int mux_chat_path(const struct mux *m, const char *what, char *out, size_t n) {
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
    if (mux_chat_path(m, "active", path, sizeof(path)) != 0 || !mux_read_small(path, text, sizeof(text))) return false;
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

bool mux_chat_call_id_of(const struct mux *m, const char *name, char *id, size_t n) {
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

struct inbox_batch {
    struct mux *mux;
    struct bm_chat_addresses *book;
};

static int inbox_cb(time_t at, const char *from, const char *text, size_t len, void *ctx) {
    struct inbox_batch *batch = ctx;
    struct mux *m = batch->mux;
    char key[BM_CHAT_ADDRESS_CAP], display[BM_CHAT_ADDRESS_CAP];
    if (bm_chat_address(batch->book, from, key, display)) {
        if (m->chat) chat_inbound(m->chat, key, display, true, text, len);
        m->dirty = true;
        return 0;
    }
    (void)at;
    char id[ID_STR_LEN];
    bool call = mux_chat_call_id_of(m, from, id, sizeof(id));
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
    char path[BACKMUX_PATH_MAX], call[BACKMUX_AT_MACHINE_MAX], label[BACKMUX_AT_MACHINE_MAX + 32];
    size_t len = chat_draft(m->chat, NULL, 0, call, sizeof(call), label, sizeof(label));
    char *buf = len ? malloc(DRAFT_MAX) : NULL;
    if (!buf || mux_chat_path(m, "draft", path, sizeof(path)) != 0) {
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
    if (mux_chat_path(m, "draft", path, sizeof(path)) != 0 || !backmux_path_exists(path)) return;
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
            char key[BM_CHAT_ADDRESS_CAP], display[BM_CHAT_ADDRESS_CAP];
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
    mux_chat_look_history(m);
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
    if (mux_chat_path(m, "active", path, sizeof(path)) == 0) {
        int k = snprintf(text, sizeof(text), "%d\n", (int)getpid());
        mux_write_small(path, text, (size_t)k);
    }
    mux_chat_replay_log(m);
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

/* Chat owns its slide and drag state. Use the same placement as the other
 * windows, measured from the saved position even mid-slide. */
void mux_chat_avoid(struct mux *m, struct pane *p, bool always) {
    struct chat *c = m->chat;
    if (!c || !chat_visible(c) || !p || !p->visible) return;
    if (m->floats && bm_float_is_pinned(m->floats, BM_FLOAT_CHAT)) return;
    if (!always && chat_has_keyboard(c)) return;
    int top = mux_info_on(m) ? p->brow : p->row;
    struct bm_float_area home;
    chat_home_rect(c, &home.x, &home.y, &home.w, &home.h);
    struct bm_float_area pos = bm_float_place(home, (struct bm_float_area){0},
        (struct bm_float_area){p->col, top, p->cols, p->row + p->rows - top}, m->tcols, m->arows);
    if (pos.x == home.x && pos.y == home.y) chat_come_back(c, m->now);
    else chat_step_aside(c, pos.x, pos.y, pos.w, pos.h, m->now);
    m->dirty = true;
}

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
