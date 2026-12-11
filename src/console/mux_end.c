/* console/mux_end.c - ending a pane's process from the terminal: the
 * prefix then k, or a click on the x at the right end of its name bar
 * (docs/map-spec.md, section 13). Also used when an attach takes the place
 * of a shell waiting at its prompt (mux_take.c).
 *
 * A shell waiting at its prompt ends at once: it holds no work. Anything
 * else asks first, in its name box: "End NAME? y/n". y, or a second click
 * on the x, ends it; any other key or click keeps it. Why ask: a
 * stray click on a small x would otherwise end running work, such as an
 * agent's session. Ending is backmux end (a hang-up, then SIGKILL after
 * five seconds); the process record stays. */
#include "mux.h"
#include "mux_links.h"
#include "mux_fx.h"
#include <sys/wait.h>

static int count_child(pid_t child, void *ctx) {
    (void)child;
    (*(int *)ctx)++;
    return 0;
}

bool mux_pane_idle_shell(struct mux *m, struct pane *p) {
    mux_pane_identify(m, p);
    if (p->pid <= 0) return false;
    char **argv = NULL, state = 0;
    int argc = 0, kids = 0;
    pid_t fg = 0, pgid = 0, sid = 0;
    if (backmux_proc_argv(p->pid, &argv, &argc) != 0) return false;
    bool shell = backmux_argv_is_hosting_shell(argc, argv);
    backmux_free_argv_alloc(argv, argc);
    return shell && backmux_proc_foreground_group(p->pid, &fg) == 0 &&
           backmux_proc_read_ids(p->pid, &pgid, &sid, &state) == 0 && fg == pgid &&
           backmux_proc_for_each_child(p->pid, count_child, &kids) == 0 && kids == 0;
}

/* The connection is closed, not sent the detach keys: those would reach an
 * attach running inside the pane's process first. */
void mux_pane_let_go(struct mux *m, struct pane *p) {
    mux_fx_on_pane_gone(m, p->id);
    mux_base_remove(m, p);
    mux_pane_forget(m, p);
    mux_pane_free(p);
}

/* backmux VERB ID (end or kill), apart from the terminal: end can wait
 * five seconds for the process to go, and the screen must not wait with
 * it. Forked twice, so no child is left to reap. */
static void run_apart(const char *verb, const char *id) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) return;
    pid_t mid = fork();
    if (mid < 0) return;
    if (mid > 0) {
        while (waitpid(mid, NULL, 0) < 0 && errno == EINTR) {}
        return;
    }
    if (fork() != 0) _exit(0);
    (void)setsid();
    int devnull = open("/dev/null", O_RDWR);
    if (devnull >= 0) {
        (void)dup2(devnull, STDIN_FILENO);
        (void)dup2(devnull, STDOUT_FILENO);
        (void)dup2(devnull, STDERR_FILENO);
    }
    char *argv[] = {"backmux", (char *)verb, (char *)id, NULL};
    execv(self, argv);
    _exit(127);
}

void mux_end_pane(struct mux *m, struct pane *p) {
    char id[ID_STR_LEN + ALIAS_MAX_LEN + 2];
    mux_links_target(p, id, sizeof(id)); /* another machine's is ended there */
    mux_pane_let_go(m, p);
    if (id[0]) run_apart("end", id);
}

/* The windows panel menu's Kill: the pane leaves, and backmux kill sends
 * SIGKILL at once (mux_pane_menu.c). */
void mux_kill_pane(struct mux *m, struct pane *p) {
    char id[ID_STR_LEN + ALIAS_MAX_LEN + 2], name[ALIAS_MAX_LEN + 1];
    mux_links_target(p, id, sizeof(id)); /* another machine's is killed there */
    snprintf(name, sizeof(name), "%s", p->name);
    mux_fx_on_close(m, p);
    mux_pane_let_go(m, p);
    if (id[0]) run_apart("kill", id);
    mux_settle(m); /* the next pane on screen becomes active */
    mux_notice(m, "killed %s", name);
}

void mux_end_ask(struct mux *m, struct pane *p) {
    if (!p || mux_base_slot(m, p) < 0) return;
    if (!p->id[0]) {
        mux_notice(m, "this pane has no process record to end");
        return;
    }
    if (mux_pane_idle_shell(m, p)) {
        char name[ALIAS_MAX_LEN + 1];
        snprintf(name, sizeof(name), "%s", p->name);
        mux_fx_on_close(m, p);
        mux_end_pane(m, p);
        mux_settle(m); /* the next pane on screen becomes active */
        mux_notice(m, "ended %s", name);
        return;
    }
    m->prompt = PROMPT_END;
    m->prompt_pane = p;
    m->dirty = true;
}

/* The answer to "End NAME? y/n" (mux_prompt_key, and a click on the x). */
void mux_end_answer(struct mux *m, bool yes) {
    struct pane *p = m->prompt_pane;
    m->prompt = PROMPT_NONE;
    m->prompt_pane = NULL;
    m->dirty = true;
    if (!yes || !p || mux_base_slot(m, p) < 0) {
        mux_notice(m, "not ended");
        return;
    }
    char name[ALIAS_MAX_LEN + 1];
    snprintf(name, sizeof(name), "%s", p->name);
    mux_fx_on_close(m, p);
    mux_end_pane(m, p);
    mux_settle(m);
    mux_notice(m, "ended %s", name);
}
