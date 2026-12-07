/* Build the effective terminal launch from the last observation. A hosting
 * shell may also need initialization and workload input after it starts. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"

struct sbuf {
    char *s;
    size_t n, cap;
    bool failed;
};

static void put(struct sbuf *b, const char *s, size_t n) {
    if (b->failed) return;
    if (b->n + n + 1 > b->cap) {
        size_t cap = b->cap ? b->cap : 256;
        while (cap < b->n + n + 1) cap *= 2;
        char *p = realloc(b->s, cap);
        if (!p) {
            b->failed = true;
            return;
        }
        b->s = p;
        b->cap = cap;
    }
    memcpy(b->s + b->n, s, n);
    b->n += n;
    b->s[b->n] = '\0';
}

static void puts_(struct sbuf *b, const char *s) { put(b, s, strlen(s)); }

/* One word, single-quoted for the shell it is typed into: POSIX shells
 * end the quote to add a quote ('\''); fish escapes quote and backslash. */
static void put_word(struct sbuf *b, const char *w, bool fish) {
    puts_(b, "'");
    for (const char *p = w; *p; p++) {
        if (*p == '\'') puts_(b, fish ? "\\'" : "'\\''");
        else if (fish && *p == '\\') puts_(b, "\\\\");
        else put(b, p, 1);
    }
    puts_(b, "'");
}

static bool has_control_char(int argc, char **argv) {
    for (int i = 0; i < argc; i++)
        for (const unsigned char *p = (const unsigned char *)argv[i]; p && *p; p++)
            if (*p < 0x20 || *p == 0x7f) return true;
    return false;
}

static const char *program_name(const char *argv0) {
    const char *b = strrchr(argv0, '/');
    b = b ? b + 1 : argv0;
    return *b == '-' ? b + 1 : b;
}

void backmux_restore_free(struct backmux_restore *p) {
    free(p->input);
    p->input = NULL;
}

int backmux_restore_plan(const struct backmux_run_record *r, bool workload, struct backmux_restore *p) {
    memset(p, 0, sizeof(*p));
    /* A process on a remote machine starts again as it was launched: what
     * its terminal ran, and where, was never observed here. */
    if (!r->recipe.mode_tty || !r->has_term || r->recipe.has_host) return 0;
    const struct backmux_term_state *t = &r->term;
    const char *cwd = r->recipe.explicit_working && r->recipe.has_working ? r->recipe.working : t->cwd;
    struct stat st;
    if (cwd[0] && stat(cwd, &st) == 0 && S_ISDIR(st.st_mode))
        snprintf(p->dir, sizeof(p->dir), "%s", cwd);
    else if (cwd[0])
        snprintf(p->note, sizeof(p->note), "its directory %s is gone; it starts where it was launched", cwd);
    if (r->recipe.explicit_command || t->argc < 1 || !t->argv || !t->argv[0]) return 0;
    p->argc = t->argc;
    p->argv = t->argv;
    p->exec_path = t->exe[0] ? t->exe : t->argv[0];
    /* Keep a verified invocation symlink, such as a virtual environment's Python. */
    char canonical[BACKMUX_PATH_MAX];
    if (t->exe[0] && t->argv[0][0] == '/' &&
        backmux_resolve_binary_path(t->argv[0], canonical, sizeof(canonical)) == 0 && !strcmp(canonical, t->exe))
        p->exec_path = t->argv[0];
    if (!t->hosting_shell) return 0;
    const char *shell = program_name(t->argv[0]);
    bool fish = !strcmp(shell, "fish");
    bool csh = !strcmp(shell, "csh") || !strcmp(shell, "tcsh");
    bool source = r->recipe.has_env_source;
    bool work = workload && !strcmp(t->foreground, "workload") && t->workload_argc > 0;
    if (workload && !strcmp(t->foreground, "pipeline"))
        snprintf(p->note, sizeof(p->note), "the pipeline it ran was not started again: one command line cannot rebuild it");
    if (work && has_control_char(t->workload_argc, t->workload_argv)) {
        snprintf(p->note, sizeof(p->note), "its workload was not started again: an argument holds a control character");
        work = false;
    }
    if ((source || work) && csh) {
        snprintf(p->note, sizeof(p->note), "csh is not typed into: its environment source and workload were not run");
        return 0;
    }
    if (!source && !work) return 0;
    struct sbuf b = {0};
    if (source) {
        puts_(&b, fish ? " if source " : " if . ");
        put_word(&b, r->recipe.env_source, fish);
        puts_(&b, fish ? "; " : "; then ");
    }
    if (work || source) {
        puts_(&b, " ");
        const char *here = p->dir[0] ? p->dir : t->cwd;
        if (work && t->workload_cwd[0] && strcmp(t->workload_cwd, here) != 0) {
            puts_(&b, "sh -c 'cd \"$1\" && shift && exec \"$@\"' sh ");
            put_word(&b, t->workload_cwd, fish);
            puts_(&b, " ");
        }
        if (!work) puts_(&b, "true");
        for (int i = 0; work && i < t->workload_argc; i++) {
            put_word(&b, t->workload_argv[i] ? t->workload_argv[i] : "", fish);
            if (i + 1 < t->workload_argc) puts_(&b, " ");
        }
        if (source) {
            puts_(&b, "; else printf '%s\\n' ");
            put_word(&b, "Backmux could not source the environment initialization file.", fish);
            puts_(&b, fish ? " >&2; end" : " >&2; fi");
        }
        puts_(&b, "\r");
    }
    if (b.failed) {
        free(b.s);
        return -1;
    }
    p->input = b.s;
    return 0;
}
