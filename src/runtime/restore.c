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

/* What is typed into the shell when it starts (p->input): the environment
 * source, then wc words of wv, the program and its arguments, run in wcwd
 * when that is not here. what: how a note names the program. */
static int type_into(struct backmux_restore *p, const char *shell, const char *source, int wc, char **wv, const char *wcwd,
                     const char *here, const char *what) {
    bool fish = !strcmp(shell, "fish");
    bool csh = !strcmp(shell, "csh") || !strcmp(shell, "tcsh");
    bool pwsh = !strcmp(shell, "pwsh") || !strcmp(shell, "powershell");
    if (wc && has_control_char(wc, wv)) {
        snprintf(p->note, sizeof(p->note), "%s: an argument holds a control character", what);
        wc = 0;
    }
    if ((source || wc) && csh) {
        snprintf(p->note, sizeof(p->note), "csh is not typed into: its environment source and workload were not run");
        return 0;
    }
    if (source && pwsh) {
        snprintf(p->note, sizeof(p->note), "PowerShell does not read the environment source; it was not run");
        source = NULL;
    }
    if (!source && !wc) return 0;
    struct sbuf b = {0};
    if (pwsh) { /* & 'program' 'argument': a quote doubled within one */
        puts_(&b, "&");
        for (int i = 0; i < wc; i++) {
            puts_(&b, " '");
            for (const char *c = wv[i] ? wv[i] : ""; *c; c++) {
                put(&b, c, 1);
                if (*c == '\'') puts_(&b, "'");
            }
            puts_(&b, "'");
        }
        puts_(&b, "\r");
    } else {
        if (source) {
            puts_(&b, fish ? " if source " : " if . ");
            put_word(&b, source, fish);
            puts_(&b, fish ? "; " : "; then ");
        }
        puts_(&b, " ");
        if (wc && wcwd && wcwd[0] && strcmp(wcwd, here) != 0) {
            puts_(&b, "sh -c 'cd \"$1\" && shift && exec \"$@\"' sh ");
            put_word(&b, wcwd, fish);
            puts_(&b, " ");
        }
        if (!wc) puts_(&b, "true");
        for (int i = 0; i < wc; i++) {
            put_word(&b, wv[i] ? wv[i] : "", fish);
            if (i + 1 < wc) puts_(&b, " ");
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

/* Shell on (backmux set NAME shell=SHELL): the shell starts, and the
 * program, unless it is that shell alone, is typed into it with its
 * arguments, so its pane stays at the shell's prompt when it ends. */
static int shell_plan(const struct backmux_run_record *r, struct backmux_restore *p) {
    p->shell_argv[0] = (char *)r->recipe.shell, p->shell_argv[1] = NULL;
    p->argc = 1, p->argv = p->shell_argv, p->exec_path = r->recipe.shell;
    const char *program = r->recipe.has_executable ? r->recipe.executable : r->recipe.argv[0];
    bool alone = r->recipe.argc == 1 && !strcmp(program_name(program), program_name(r->recipe.shell));
    return type_into(p, program_name(r->recipe.shell), r->recipe.has_env_source ? r->recipe.env_source : NULL,
                     alone ? 0 : r->recipe.argc, r->recipe.argv, NULL, "", "its program was not typed into the shell");
}

int backmux_restore_plan(const struct backmux_run_record *r, bool workload, struct backmux_restore *p) {
    memset(p, 0, sizeof(*p));
    /* A process on a remote machine starts again as it was launched: what
     * its terminal ran, and where, was never observed here. */
    if (!r->recipe.mode_tty || r->recipe.has_host) return 0;
    if (!r->has_term) return r->recipe.has_shell && r->recipe.argc > 0 ? shell_plan(r, p) : 0;
    const struct backmux_term_state *t = &r->term;
    const char *cwd = r->recipe.explicit_working && r->recipe.has_working ? r->recipe.working : t->cwd;
    struct stat st;
    if (cwd[0] && stat(cwd, &st) == 0 && S_ISDIR(st.st_mode))
        snprintf(p->dir, sizeof(p->dir), "%s", cwd);
    else if (cwd[0])
        snprintf(p->note, sizeof(p->note), "its directory %s is gone; it starts where it was launched", cwd);
    if (r->recipe.has_shell && r->recipe.argc > 0) return shell_plan(r, p);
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
    bool work = workload && !strcmp(t->foreground, "workload") && t->workload_argc > 0;
    if (workload && !strcmp(t->foreground, "pipeline"))
        snprintf(p->note, sizeof(p->note), "the pipeline it ran was not started again: one command line cannot rebuild it");
    return type_into(p, program_name(t->argv[0]), r->recipe.has_env_source ? r->recipe.env_source : NULL,
                     work ? t->workload_argc : 0, t->workload_argv, t->workload_cwd, p->dir[0] ? p->dir : t->cwd,
                     "its workload was not started again");
}
