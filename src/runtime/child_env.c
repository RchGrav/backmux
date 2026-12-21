#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/platform.h"
#include "backmux/runtime_internal.h"
#include "backmux_ffi.h"

/* runtime/child_env.c - the environment a launched program starts with:
 * the recipe's overrides on the launcher's environment (or on a clean base),
 * TERM for a terminal, and the identity variables BACKMUX_ID, BACKMUX_NAME
 * and BACKMUX_PARENT. Set in the child, between fork and exec. */

extern char **environ;

static int env_entry_key(const char *entry, char key[256]) {
    const char *eq = entry ? strchr(entry, '=') : NULL;
    if (!entry || !*entry || !eq || eq == entry || (size_t)(eq - entry) >= 256) {
        errno = EINVAL;
        return -1;
    }
    memcpy(key, entry, (size_t)(eq - entry));
    key[eq - entry] = '\0';
    return 0;
}

static int clear_process_environment(void) {
#if defined(__GLIBC__)
    return clearenv() == 0 ? 0 : -1;
#else
    char key[256];
    while (environ && environ[0]) {
        if (env_entry_key(environ[0], key) != 0) return -1;
        if (unsetenv(key) != 0) return -1;
    }
    return 0;
#endif
}

/* A program started on a clean base still gets HOME: the account's home folder,
 * looked up before fork. Without it, programs build paths such as
 * ".cache/..." relative to their working folder. */
static char g_account_home[BACKMUX_PATH_MAX];

static void account_home_prepare(void) {
    struct backmux_passwd_entry pw;
    g_account_home[0] = '\0';
    if (backmux_lookup_passwd_by_uid(geteuid(), &pw) == 0 && pw.home[0] == '/')
        snprintf(g_account_home, sizeof(g_account_home), "%s", pw.home);
}

/* Capture the launch relationship before fork, with the account home for a
 * clean base. Apply these values after recipe environment overrides. */
static struct {
    char id[ID_STR_LEN];
    char name[ALIAS_MAX_LEN + 1];
    char parent[ALIAS_MAX_LEN + 1];
    bool set;
    bool tty;
    char browser[BACKMUX_PATH_MAX + 24];
} g_child_identity;

void backmux_child_identity_prepare(const char *id, const char *name, bool tty) {
    memset(&g_child_identity, 0, sizeof(g_child_identity));
    snprintf(g_child_identity.id, sizeof(g_child_identity.id), "%s", id ? id : "");
    snprintf(g_child_identity.name, sizeof(g_child_identity.name), "%s", name ? name : "");
    const char *parent = getenv("BACKMUX_ID");
    if (!parent || !backmux_valid_id(parent)) parent = getenv("BACKMUX_NAME"); /* a launcher with no ID: its name */
    if (parent && strlen(parent) < sizeof(g_child_identity.parent) && strcmp(parent, g_child_identity.name) != 0)
        snprintf(g_child_identity.parent, sizeof(g_child_identity.parent), "%s", parent);
    g_child_identity.set = g_child_identity.id[0] != '\0';
    g_child_identity.tty = tty;
    /* Browser launchers split BROWSER on colons and whitespace. Keep
     * the program path a single literal argument even for shell clients. */
    char exe[BACKMUX_PATH_MAX];
    if (tty && backmux_resolve_self_executable_path(NULL, exe, sizeof(exe)) == 0 &&
        exe[0] == '/' && exe[strspn(exe, "/-._abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789")] == '\0')
        snprintf(g_child_identity.browser, sizeof(g_child_identity.browser), "%s _open-url %%s", exe);
    account_home_prepare();
}

#ifdef BACKMUX_TESTING
/* Test builds keep BACKMUX_TEST_* across a clean base: those variables point
 * the program under test at the same test store as its launcher. */
static char g_test_env[8][512];

static void keep_test_env(void) {
    int n = 0;
    for (char **e = environ; e && *e && n < 8; e++)
        if (!strncmp(*e, "BACKMUX_TEST_", 13) && strlen(*e) < sizeof(g_test_env[0]))
            snprintf(g_test_env[n++], sizeof(g_test_env[0]), "%s", *e);
    if (n < 8) g_test_env[n][0] = '\0';
}

static int restore_test_env(void) {
    char key[256];
    for (int i = 0; i < 8 && g_test_env[i][0]; i++)
        if (env_entry_key(g_test_env[i], key) != 0 || setenv(key, strchr(g_test_env[i], '=') + 1, 1) != 0) return -1;
    return 0;
}
#endif

/* Set the PTY's terminal type before applying recipe environment overrides.
 * Multiplexer variables can make a program open panes in the parent terminal. */
static int apply_default_term(void) {
    if (!g_child_identity.tty) return 0;
    static const char *const launcher_terminal[] = {
        "TMUX", "TMUX_PANE",           /* tmux (and byobu on tmux) */
        "STY", "WINDOW",               /* GNU screen */
        "TERM_PROGRAM", "TERM_PROGRAM_VERSION",
    };
    for (size_t i = 0; i < sizeof(launcher_terminal) / sizeof(launcher_terminal[0]); i++)
        if (unsetenv(launcher_terminal[i]) != 0) return -1;
    if (g_child_identity.browser[0] && !getenv("BACKMUX_OAUTH_NO_BROWSER") &&
        setenv("BROWSER", g_child_identity.browser, 0) != 0) return -1;
    return setenv("TERM", "xterm-256color", 1);
}

static int apply_child_identity(void) {
    /* Never leak operator role or masked dotenv pointer to child processes. */
    if (unsetenv("BACKMUX_ROLE") != 0 ||
        unsetenv("BACKMUX_MCP_TERMINAL_PID") != 0 ||
        unsetenv("BACKMUX_DOTENV_PATH") != 0) {
        return -1;
    }
    if (!g_child_identity.set) return 0;
    if (setenv("BACKMUX_ID", g_child_identity.id, 1) != 0) return -1;
    if (g_child_identity.name[0] ? setenv("BACKMUX_NAME", g_child_identity.name, 1) != 0
                                 : unsetenv("BACKMUX_NAME") != 0)
        return -1;
    if (g_child_identity.parent[0] ? setenv("BACKMUX_PARENT", g_child_identity.parent, 1) != 0
                                   : unsetenv("BACKMUX_PARENT") != 0)
        return -1;
    return 0;
}

/* Resolved secrets prepared before fork, applied in the child right before
 * exec, and zeroed immediately in both parent and child. */
#define CHILD_SECRETS_MAX 64
static struct {
    char key[256];
    char *value; /* owned by crate `backmux`; freed via bm_secret_free */
} g_child_secrets[CHILD_SECRETS_MAX];
static int g_child_secret_count;

void backmux_child_secrets_clear(void) {
    for (int i = 0; i < g_child_secret_count; i++) {
        if (g_child_secrets[i].value) bm_secret_free(g_child_secrets[i].value);
        memset(g_child_secrets[i].key, 0, sizeof(g_child_secrets[i].key));
        g_child_secrets[i].value = NULL;
    }
    g_child_secret_count = 0;
}

void backmux_child_secrets_free_masker(struct bm_masker *masker) {
    if (masker) bm_masker_free(masker);
}

static const char *env_list_get(int envc, char *const *env, const char *key) {
    size_t klen = strlen(key);
    for (int i = envc - 1; i >= 0; i--) {
        if (!env || !env[i]) {
            continue;
        }
        if (strncmp(env[i], key, klen) == 0 && env[i][klen] == '=') {
            return env[i] + klen + 1;
        }
    }
    return getenv(key);
}

static bool is_shell_host_wrapper(char *const *launch_argv) {
    /* Match ONLY the exact immutable shell-host wrapper from LauncherPanel / AgentsPanel. */
    static const char *const shell_script = "\"$@\"; exec \"${SHELL:-/bin/sh}\" -i";
    return launch_argv && launch_argv[0] &&
           strcmp(launch_argv[0], "/bin/sh") == 0 &&
           launch_argv[1] && strcmp(launch_argv[1], "-c") == 0 &&
           launch_argv[2] && strcmp(launch_argv[2], shell_script) == 0 &&
           launch_argv[3] && strcmp(launch_argv[3], "--") == 0 &&
           launch_argv[4] && launch_argv[4][0];
}

static bool is_env_assignment(const char *tok) {
    if (!tok || !tok[0] || tok[0] == '=') {
        return false;
    }
    return strchr(tok, '=') != NULL;
}

static const char *shell_env_token_get(char *const *launch_argv, const char *key) {
    if (!is_shell_host_wrapper(launch_argv) || strcmp(launch_argv[4], "env") != 0) {
        return NULL;
    }
    size_t klen = strlen(key);
    const char *found = NULL;
    for (int i = 5; launch_argv[i] && is_env_assignment(launch_argv[i]); i++) {
        if (strncmp(launch_argv[i], key, klen) == 0 && launch_argv[i][klen] == '=') {
            found = launch_argv[i] + klen + 1;
        }
    }
    return found;
}

static void strip_shell_env_token(int argc, char **launch_argv, const char *key) {
    if (!is_shell_host_wrapper(launch_argv) || strcmp(launch_argv[4], "env") != 0) {
        return;
    }
    size_t klen = strlen(key);
    int i = 5;
    while (i < argc && launch_argv[i] && is_env_assignment(launch_argv[i])) {
        if (strncmp(launch_argv[i], key, klen) == 0 && launch_argv[i][klen] == '=') {
            free(launch_argv[i]);
            int j = i;
            while (j < argc - 1) {
                launch_argv[j] = launch_argv[j + 1];
                j++;
            }
            launch_argv[argc - 1] = NULL;
            continue;
        }
        i++;
    }
}

static const char *resolve_launch_program(char *const *launch_argv) {
    if (!launch_argv || !launch_argv[0]) {
        return NULL;
    }
    if (is_shell_host_wrapper(launch_argv)) {
        int i = 4;
        if (strcmp(launch_argv[i], "env") == 0) {
            i++;
            while (launch_argv[i] && is_env_assignment(launch_argv[i])) {
                i++;
            }
        }
        return (launch_argv[i] && launch_argv[i][0]) ? launch_argv[i] : NULL;
    }
    return launch_argv[0];
}

int backmux_child_secrets_prepare(const struct backmux_invocation *inv, const struct backmux_store *store,
                                  int secretc, char **secrets, int envc, char *const *env,
                                  int argc, char **launch_argv, struct bm_masker **out_masker) {
    backmux_child_secrets_clear();
    if (out_masker) {
        *out_masker = NULL;
    }
    const char *rid = env_list_get(envc, env, "BACKMUX_REGISTRY_ID");
    if (!rid || !*rid) {
        rid = shell_env_token_get(launch_argv, "BACKMUX_REGISTRY_ID");
    }
    const char *dotenv_path = env_list_get(envc, env, "BACKMUX_DOTENV_PATH");
    if (!dotenv_path || !*dotenv_path) {
        dotenv_path = shell_env_token_get(launch_argv, "BACKMUX_DOTENV_PATH");
    }
    /* Copy dotenv_path before stripping its token from launch_argv so the child never sees it. */
    char dotenv_buf[BACKMUX_PATH_MAX] = {0};
    if (dotenv_path && *dotenv_path) {
        snprintf(dotenv_buf, sizeof(dotenv_buf), "%s", dotenv_path);
    }
    strip_shell_env_token(argc, launch_argv, "BACKMUX_DOTENV_PATH");
    const char *launch_program = resolve_launch_program(launch_argv);
    bool have_dotenv = rid && *rid && dotenv_buf[0] && launch_program && *launch_program;
    if ((secretc <= 0 || !secrets) && !have_dotenv) {
        return 0;
    }
    if (secretc > CHILD_SECRETS_MAX) {
        fprintf(stderr, "backmux: error: too many --secret entries (max %d)\n", CHILD_SECRETS_MAX);
        return -1;
    }
    struct backmux_store personal;
    if (store && store->kind == STORE_SYSTEM_MANAGED && inv && inv->euid_root) {
        store = backmux_init_personal_store(inv, &personal) == 0 ? &personal : NULL;
    }
    char vpath[BACKMUX_PATH_MAX], err[256] = {0};
    if (!store || !store->base[0] || backmux_checked_snprintf(vpath, sizeof(vpath), "%s/vault", store->base) != 0) {
        if (secretc <= 0) {
            return 0;
        }
        fprintf(stderr, "backmux: error: cannot resolve vault path\n");
        return -1;
    }
    bm_vault_t *v = bm_vault_open(vpath, err, sizeof(err));
    if (!v) {
        if (secretc <= 0) {
            return 0;
        }
        fprintf(stderr, "backmux: error: %s\n", err[0] ? err : "failed to open vault");
        return -1;
    }
    const char *names[CHILD_SECRETS_MAX];
    const char *values[CHILD_SECRETS_MAX];
    char *owned_names[CHILD_SECRETS_MAX] = {0};
    int owned_count = 0;
    for (int i = 0; i < secretc; i++) {
        const char *spec = secrets[i];
        char key[256];
        if (env_entry_key(spec, key) != 0) {
            fprintf(stderr, "backmux: error: invalid --secret '%s' (expected ENV=NAME)\n", spec ? spec : "");
            bm_vault_close(v);
            backmux_child_secrets_clear();
            return -1;
        }
        const char *name = strchr(spec, '=') + 1;
        char *val = NULL;
        if (bm_vault_get(v, name, &val, err, sizeof(err)) != BM_OK || !val) {
            fprintf(stderr, "backmux: error: secret '%s': %s\n", name, err[0] ? err : "not found");
            bm_vault_close(v);
            backmux_child_secrets_clear();
            return -1;
        }
        snprintf(g_child_secrets[g_child_secret_count].key, sizeof(g_child_secrets[0].key), "%s", key);
        g_child_secrets[g_child_secret_count].value = val;
        names[g_child_secret_count] = name;
        values[g_child_secret_count] = val;
        g_child_secret_count++;
    }
    if (have_dotenv) {
        int dfd = open(dotenv_buf, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
        struct stat dst;
        FILE *df = NULL;
        if (dfd >= 0) {
            if (fstat(dfd, &dst) == 0 && S_ISREG(dst.st_mode)) {
                df = fdopen(dfd, "r");
            }
            if (!df) {
                close(dfd);
            }
        }
        if (df) {
            char line[1024];
            uint32_t self_pid = (uint32_t)getpid();
            while (fgets(line, sizeof(line), df) && g_child_secret_count < CHILD_SECRETS_MAX) {
                char *ek = NULL;
                char *vn = NULL;
                char *vv = NULL;
                if (bm_vault_uncover_dotenv_line(v, line, rid, launch_program, self_pid, self_pid,
                                                 &ek, &vn, &vv, err, sizeof(err)) == BM_OK && ek && vn && vv) {
                    snprintf(g_child_secrets[g_child_secret_count].key, sizeof(g_child_secrets[0].key), "%s", ek);
                    g_child_secrets[g_child_secret_count].value = vv;
                    names[g_child_secret_count] = vn;
                    values[g_child_secret_count] = vv;
                    owned_names[owned_count++] = vn;
                    g_child_secret_count++;
                    bm_secret_free(ek);
                } else {
                    if (ek) {
                        bm_secret_free(ek);
                    }
                    if (vn) {
                        bm_secret_free(vn);
                    }
                    if (vv) {
                        bm_secret_free(vv);
                    }
                }
            }
            fclose(df);
        }
    }
    if (out_masker && g_child_secret_count > 0) {
        bm_masker_t *masker = bm_masker_new_from_pairs(names, values, (size_t)g_child_secret_count, err, sizeof(err));
        if (!masker) {
            fprintf(stderr, "backmux: error: failed to build secret masker: %s\n",
                    err[0] ? err : "unknown error");
            for (int j = 0; j < owned_count; j++) {
                bm_secret_free(owned_names[j]);
            }
            bm_vault_close(v);
            backmux_child_secrets_clear();
            return -1;
        }
        *out_masker = masker;
    }
    for (int j = 0; j < owned_count; j++) {
        bm_secret_free(owned_names[j]);
    }
    bm_vault_close(v);
    return 0;
}

int backmux_apply_child_env(int envc, char **env, bool clean_base, const char *child_home) {
    if (clean_base) {
#ifdef BACKMUX_TESTING
        keep_test_env();
#endif
        if (clear_process_environment() != 0) return -1;
        if (setenv("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", 1) != 0) return -1;
#ifdef BACKMUX_TESTING
        if (restore_test_env() != 0) return -1;
#endif
        if (!child_home && g_account_home[0]) child_home = g_account_home;
    }
    if (child_home && setenv("HOME", child_home, 1) != 0) return -1;
    if (apply_default_term() != 0) return -1;
    for (int i = 0; i < envc; i++) {
        const char *entry = env ? env[i] : NULL;
        char key[256];
        if (env_entry_key(entry, key) != 0) return -1;
        if (setenv(key, strchr(entry, '=') + 1, 1) != 0) return -1;
    }
    for (int i = 0; i < g_child_secret_count; i++) {
        if (setenv(g_child_secrets[i].key, g_child_secrets[i].value, 1) != 0) {
            backmux_child_secrets_clear();
            return -1;
        }
    }
    backmux_child_secrets_clear();
    return apply_child_identity();
}
