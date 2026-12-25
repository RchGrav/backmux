/* console/mux_image.c - pastes the image on this machine's clipboard into
 * the active pane as the path of a PNG file. Rust reads the clipboard and
 * puts the file on the machine where the pane's program runs
 * (crates/backmux-app/src/clipboard.rs). This file finds that machine. */
#include "mux_links.h"
#include "backmux/app.h"
#include "backmux/platform.h"

static const char empty_paste[] = "\033[200~\033[201~";

static bool allowed(struct mux *m) {
    struct pane *p = m->active;
    return p && p->visible && !p->ended && !p->interface && !p->detach_ms &&
           !m->lead && m->prompt == PROMPT_NONE && m->fl == FL_NONE && !m->help &&
           !mux_pane_menu_is_open(m) && m->pn.keys >= PANEL_NONE && !m->copying.pane &&
           !mux_play_on(m, p) && !mux_scroll_on(m, p) && !(m->chat && chat_has_keyboard(m->chat));
}

/* Windows Terminal reports a clipboard with an image and no text as an empty
 * bracketed paste. Whether it starts an image paste in the active pane; key:
 * the program is Codex on this machine, which takes Ctrl-V instead. */
bool mux_image_event(struct mux *m, bool *key) {
    if (!allowed(m)) return false;
    struct pane *p = m->active;
    struct backmux_screen_modes modes;
    char agent[AGENT_NAME_MAX];
    backmux_screen_modes(p->scr, &modes);
    *key = !p->machine[0] && backmux_agent_in_foreground(-1, p->pid, agent, sizeof(agent)) && !strcmp(agent, "codex");
    return modes.bracketed_paste;
}

/* What the pane shows now: a paste that finishes for another program is
 * dropped. The compositor owns broker sockets, not the PTY master. Query the
 * terminal foreground group via the pane root, including an agent behind a
 * launcher. fg: that group, 0 for a linked machine's process. */
static bool target(struct mux *m, char key[256], char agent[AGENT_NAME_MAX], pid_t *fg) {
    if (!allowed(m) || m->mode != MODE_NONE || m->pn.keys != PANEL_NONE) return false;
    struct pane *p = m->active;
    *fg = 0;
    if (!p->id[0]) return false;
    if (p->machine[0]) {
        snprintf(agent, AGENT_NAME_MAX, "%s", p->agent);
        return snprintf(key, 256, "%s@%s", p->id, p->machine) < 256;
    }
    if (backmux_proc_foreground_group(p->pid, fg) || *fg <= 0) return false;
    pid_t pid = backmux_foreground_agent_pid(*fg, agent, AGENT_NAME_MAX);
    if (!pid) {
        agent[0] = 0;
        pid = *fg;
    }
    uint64_t started, dev, ino;
    char state;
    if (getpgid(pid) != *fg || backmux_read_proc_stat_tokens(pid, &state, &started) ||
        state == 'Z' || backmux_read_proc_exe(pid, &dev, &ino)) return false;
    int n = snprintf(key, 256, "%s:%d:%d:%d:%llu:%llu:%llu:%s", p->id, (int)p->pid, (int)*fg,
                     (int)pid, (unsigned long long)started, (unsigned long long)dev,
                     (unsigned long long)ino, agent);
    return n > 0 && n < 256;
}

struct ssh_hunt {
    pid_t group;
    char buf[8192];
    const char *argv[128];
};

/* Whether pid is ssh in the foreground group: its words go to argv. */
static int ssh_words(pid_t pid, void *ctx) {
    struct ssh_hunt *h = ctx;
    size_t len = 0;
    int argc = 0;
    if (getpgid(pid) != h->group || backmux_proc_cmdline(pid, h->buf, sizeof(h->buf), &len) != 0) return 0;
    for (size_t i = 0; i < len && argc < 127; i += strlen(h->buf + i) + 1) h->argv[argc++] = h->buf + i;
    h->argv[argc] = NULL;
    const char *base = argc ? strrchr(h->argv[0], '/') : NULL;
    return argc && !strcmp(base ? base + 1 : h->argv[0], "ssh");
}

static struct bm_image *start_on(const char *key, const char *home, const char *machine) {
    struct backmux_remote r;
    char **words = NULL;
    int n = 0;
    struct bm_image *job = NULL;
    if (backmux_remote_find(home, machine, &r) == 0 && backmux_split_words(r.command, &words, &n) == 0 && n)
        job = bm_image_start(key, BM_IMAGE_SHELL, (const char *const *)words);
    backmux_free_argv_alloc(words, n);
    return job;
}

static struct bm_image *start(struct mux *m, const char *key, pid_t fg) {
    struct pane *p = m->active;
    struct mux_image_job *job = &m->image_job;
    const char *home = backmux_console_home();
    struct backmux_remote known;
    if (p->machine[0]) {
        snprintf(job->where, sizeof(job->where), "%s", p->machine);
        if (home && backmux_remote_find(home, p->machine, &known) == 0) return start_on(key, home, p->machine);
        /* a machine that links this one: no command here reaches it */
        char self[BACKMUX_PATH_MAX];
        if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return NULL;
        const char *const argv[] = {self, "remote", "_files", p->machine, p->id, NULL};
        return bm_image_start(key, BM_IMAGE_LINK, argv);
    }
    struct backmux_run_record r;
    if (backmux_load_record_by_id(m->store->record_dir, p->id, &r, NULL, 0) == 0) {
        bool there = r.recipe.has_host;
        if (there) snprintf(job->where, sizeof(job->where), "%s", r.recipe.host);
        backmux_free_run_record(&r);
        if (there) return home ? start_on(key, home, job->where) : NULL;
    }
    struct ssh_hunt h = {.group = fg};
    if (ssh_words(fg, &h) || backmux_proc_for_each_child(fg, ssh_words, &h) == 1) {
        snprintf(job->where, sizeof(job->where), "the ssh host");
        return bm_image_start(key, BM_IMAGE_SSH, h.argv);
    }
    job->here = true;
    return bm_image_start(key, BM_IMAGE_HERE, NULL);
}

void mux_image_start(struct mux *m, bool event) {
    char key[256], agent[AGENT_NAME_MAX];
    pid_t fg;
    if (m->image) {
        mux_notice(m, "Image paste already in progress");
        return;
    }
    m->image_job = (struct mux_image_job){.event = event};
    if (!target(m, key, agent, &fg)) mux_notice(m, "Image paste needs a program on screen");
    else if (!(m->image = start(m, key, fg))) mux_notice(m, "Cannot start image paste");
    else if (!m->image_job.here) mux_notice(m, "Copying the clipboard image to %s", m->image_job.where);
}

void mux_image_done(struct mux *m, bool cancel) {
    if (!m->image) return;
    char key[256], agent[AGENT_NAME_MAX], path[256];
    pid_t fg;
    const struct mux_image_job *job = &m->image_job;
    bool active = !cancel && target(m, key, agent, &fg);
    int result = bm_image_finish(m->image, active ? key : NULL, path, sizeof(path));
    m->image = NULL;
    if (!active) return;
    if (result == BM_IMAGE_NONE) {
        mux_notice(m, "No image on the clipboard");
        /* the program here can still answer the paste itself */
        if (job->event && job->here) (void)mux_pane_send(m->active, empty_paste, sizeof(empty_paste) - 1);
        return;
    }
    if (result != BM_IMAGE_READY) {
        if (result == BM_IMAGE_CANCELLED) mux_notice(m, "Image paste cancelled: another program is running");
        else if (job->here) mux_notice(m, "Cannot save the clipboard image");
        else mux_notice(m, "Cannot copy the clipboard image to %s", job->where);
        return;
    }
    struct backmux_screen_modes modes;
    backmux_screen_modes(m->active->scr, &modes);
    char text[288];
    int len = snprintf(text, sizeof(text), "%s%s%s%s", modes.bracketed_paste ? "\033[200~" : "",
                       !strcmp(agent, "gemini") ? "@" : "", path, modes.bracketed_paste ? "\033[201~" : "");
    if (mux_pane_send(m->active, text, (size_t)len)) mux_notice(m, "Cannot paste image path");
    else m->active->prompt_empty = false;
}
