/* Process discovery stays with the platform. Rust identifies harnesses from
 * the same arguments for chat, terminal recordings and project history. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/console.h"

#define AGENTS_REREAD_MS 3000
static char g_extra[BACKMUX_CONFIG_VALUE_MAX];
static char g_home[BACKMUX_PATH_MAX]; /* whose config to read the list from again */
static bool g_home_set;
static int64_t g_read_at;

static int64_t now_ms(void);

void backmux_agents_set_extra(const char *list) {
    snprintf(g_extra, sizeof(g_extra), "%s", list ? list : "");
}

const char *backmux_console_home(void) {
    if (g_home_set) return g_home[0] ? g_home : NULL;
    static char fallback[BACKMUX_PATH_MAX];
    return backmux_home_dir(fallback, sizeof(fallback));
}

void backmux_agents_set_home(const char *home) {
    snprintf(g_home, sizeof(g_home), "%s", home ? home : "");
    g_home_set = true;
    g_read_at = 0;
}

/* The list again every few seconds: --agent in another terminal adds a
 * harness that a chat already open should list without a restart. */
static void reread_extra(void) {
    if (!g_home[0]) return;
    int64_t now = now_ms();
    if (g_read_at && now - g_read_at < AGENTS_REREAD_MS) return;
    g_read_at = now;
    char list[BACKMUX_CONFIG_VALUE_MAX];
    if (backmux_settings_get(g_home, "agents", list, sizeof(list)) != 0) list[0] = '\0';
    backmux_agents_set_extra(list);
}

static bool match(const char *const *argv, int argc, int mode, char *out, size_t n) {
    reread_extra();
    return bm_agent_match(backmux_console_home(), g_extra, argv, argc, mode, out, n);
}

bool backmux_agent_name(const char *word, char *out, size_t n) {
    return match(&word, 1, BM_AGENT_LABEL, out, n);
}

bool backmux_agent_input_name(const char *word) {
    return match(&word, 1, BM_AGENT_INPUT, NULL, 0);
}

bool backmux_agent_of_argv(char *const *argv, int argc, char *out, size_t n) {
    return match((const char *const *)argv, argc, BM_AGENT_LABEL, out, n);
}

bool backmux_agent_word(char *const *argv, int argc, char *out, size_t n) {
    return match((const char *const *)argv, argc, BM_AGENT_PROGRAM, out, n);
}

static bool pid_runs_agent(pid_t pid, char *out, size_t n, int mode) {
    char buf[8192];
    size_t len = 0;
    if (pid <= 0 || backmux_proc_cmdline(pid, buf, sizeof(buf), &len) != 0) return false;
    char *argv[64];
    int argc = 0;
    for (size_t i = 0; i < len && argc < 63;) {
        argv[argc++] = buf + i;
        i += strlen(buf + i) + 1;
    }
    argv[argc] = NULL;
    return match((const char *const *)argv, argc, mode, out, n);
}

struct child_hunt {
    char *out;
    size_t n;
    bool found;
};

static int child_cb(pid_t child, void *ctx) {
    struct child_hunt *h = ctx;
    h->found = pid_runs_agent(child, h->out, h->n, BM_AGENT_LABEL);
    return h->found;
}

static bool children_run_agent(pid_t pid, char *out, size_t n) {
    struct child_hunt h = {out, n, false};
    (void)backmux_proc_for_each_child(pid, child_cb, &h);
    return h.found;
}

/* A few seconds of memory per process: chat's list and the bar ask about
 * every process each second, and a harness does not come and go faster. */
#define AGENT_CACHE 64
#define AGENT_CACHE_MS 2000
static struct {
    pid_t pid;
    int64_t at;
    bool agent;
    char name[AGENT_NAME_MAX];
} g_cache[AGENT_CACHE];

static int64_t now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

bool backmux_agent_of_process(pid_t pid, char *out, size_t n) {
    if (pid <= 0) return false;
    int64_t now = now_ms();
    int slot = (int)((unsigned)pid % AGENT_CACHE);
    if (g_cache[slot].pid == pid && now - g_cache[slot].at < AGENT_CACHE_MS) {
        if (g_cache[slot].agent && out) snprintf(out, n, "%s", g_cache[slot].name);
        return g_cache[slot].agent;
    }
    char name[AGENT_NAME_MAX] = "";
    /* the program itself; what its terminal runs in the foreground now (a
     * shell's job); and a child of either (sh -c 'claude' keeps sh's group) */
    bool agent = pid_runs_agent(pid, name, sizeof(name), BM_AGENT_LABEL);
    pid_t fg = 0;
    if (!agent && backmux_proc_foreground_group(pid, &fg) == 0 && fg != pid)
        agent = pid_runs_agent(fg, name, sizeof(name), BM_AGENT_LABEL) || children_run_agent(fg, name, sizeof(name));
    if (!agent) agent = children_run_agent(pid, name, sizeof(name));
    g_cache[slot].pid = pid;
    g_cache[slot].at = now;
    g_cache[slot].agent = agent;
    snprintf(g_cache[slot].name, sizeof(g_cache[slot].name), "%s", name);
    if (agent && out) snprintf(out, n, "%s", name);
    return agent;
}

bool backmux_agent_of_record(const struct backmux_run_record *r, char *out, size_t n) {
    if (!r) return false;
    if (backmux_record_is_acp_broker(r)) {
        const char *label = "ACP";
        for (int i = 3; i + 1 < r->recipe.argc; i++) {
            if (!strcmp(r->recipe.argv[i], "--")) break;
            if (!strcmp(r->recipe.argv[i], "--agent") && backmux_valid_alias(r->recipe.argv[i + 1])) {
                label = r->recipe.argv[i + 1];
                break;
            }
        }
        if (out) snprintf(out, n, "%s", label);
        return true;
    }
    if (backmux_agent_of_argv(r->recipe.argv, r->recipe.argc, out, n)) return true;
    return r->pid > 0 && !r->has_exit_code && backmux_agent_of_process(r->pid, out, n);
}

struct fg_child_hunt {
    int mode;
    pid_t fg_pgrp;
    char *out;
    size_t n;
    bool found;
};

static int fg_child_cb(pid_t child, void *ctx) {
    struct fg_child_hunt *h = ctx;
    if (getpgid(child) != h->fg_pgrp) return 0;
    h->found = pid_runs_agent(child, h->out, h->n, h->mode);
    return h->found;
}

/* Uncached check of whether a known agent harness currently holds the PTY's
 * foreground process group (tcgetpgrp). Never matches backgrounded or stopped
 * children in another process group. */
static bool foreground(int pty_fd, pid_t root_pid, char *out, size_t n, int mode) {
    pid_t fg = -1;
    if (pty_fd >= 0) {
        fg = tcgetpgrp(pty_fd);
    } else if (root_pid > 0) {
        if (backmux_proc_foreground_group(root_pid, &fg) != 0) fg = -1;
    }
    if (fg <= 0) fg = root_pid;
    if (fg <= 0) return false;
    if (pid_runs_agent(fg, out, n, mode)) return true;
    struct fg_child_hunt h = {mode, fg, out, n, false};
    (void)backmux_proc_for_each_child(fg, fg_child_cb, &h);
    return h.found;
}


bool backmux_agent_in_foreground(int pty_fd, pid_t root_pid, char *out, size_t n) {
    return foreground(pty_fd, root_pid, out, n, BM_AGENT_LABEL);
}

bool backmux_agent_accepts_input(int pty_fd, pid_t root_pid) {
    return foreground(pty_fd, root_pid, NULL, 0, BM_AGENT_INPUT);
}
