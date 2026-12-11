#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/syscall.h>
#endif

extern char **environ;

static bool env_key_allowed(const struct backmux_sandbox_cfg *cfg, const char *key) {
    /* Control variables never enter a sandbox. */
    if (strncmp(key, "BACKMUX_", 8) == 0) return false;
    static const char *const base_allow[] = {
        "PATH", "HOME", "USER", "LOGNAME", "SHELL", "TERM", "COLORTERM", "LANG", "TZ"
    };
    for (size_t i = 0; i < sizeof(base_allow) / sizeof(base_allow[0]); i++) {
        if (strcmp(key, base_allow[i]) == 0) return true;
    }
    if (strncmp(key, "LC_", 3) == 0) return true;
    if (cfg) {
        for (int i = 0; i < cfg->allow_env_count; i++) {
            if (cfg->allow_env[i][0] && strcmp(key, cfg->allow_env[i]) == 0) return true;
        }
    }
    return false;
}

void backmux_sandbox_filter_env_cfg(const struct backmux_sandbox_cfg *cfg) {
    if (!environ) return;
    /* Strict allow-list: drop every variable not explicitly permitted. */
    for (;;) {
        bool removed = false;
        for (char **e = environ; *e; e++) {
            const char *eq = strchr(*e, '=');
            if (!eq || eq == *e) continue;
            size_t klen = (size_t)(eq - *e);
            char stack_key[256];
            char *key = (klen < sizeof(stack_key)) ? stack_key : malloc(klen + 1);
            if (!key) continue;
            memcpy(key, *e, klen);
            key[klen] = '\0';
            bool allowed = (klen < sizeof(stack_key)) && env_key_allowed(cfg, key);
            if (!allowed) {
                (void)unsetenv(key);
                removed = true;
            }
            if (key != stack_key) free(key);
            if (removed) break;
        }
        if (!removed) break;
    }
    if (cfg) {
        for (int i = 0; i < cfg->set_env_count; i++) {
            if (cfg->set_env[i].key[0]) {
                /* overwrite=0: explicit -e KEY=VAL from the user takes precedence. */
                (void)setenv(cfg->set_env[i].key, cfg->set_env[i].val, 0);
            }
        }
        /* Prepend runtime PATH dirs without clobbering an explicit -e PATH=. */
        if (cfg->extra_path[0]) {
            const char *cur = getenv("PATH");
            size_t need = strlen(cfg->extra_path) + (cur && cur[0] ? strlen(cur) + 2 : 1);
            char *merged = malloc(need);
            if (merged) {
                if (cur && cur[0]) snprintf(merged, need, "%s:%s", cfg->extra_path, cur);
                else snprintf(merged, need, "%s", cfg->extra_path);
                (void)setenv("PATH", merged, 1);
                free(merged);
            }
        }
        /* Filter out $HOME/... PATH entries that are not mounted in the sandbox root. */
        const char *cur_path = getenv("PATH");
        if (cur_path && cur_path[0] && cfg->home[0]) {
            size_t cap = strlen(cur_path) + 1;
            char *out = malloc(cap);
            if (out) {
                size_t olen = 0;
                const char *p = cur_path;
                while (*p) {
                    const char *colon = strchr(p, ':');
                    size_t len = colon ? (size_t)(colon - p) : strlen(p);
                    bool keep = true;
                    if (len > 0 && len < BACKMUX_PATH_MAX) {
                        char ent[BACKMUX_PATH_MAX];
                        memcpy(ent, p, len);
                        ent[len] = '\0';
                        if (backmux_sandbox_path_is_under(ent, cfg->home) && access(ent, F_OK) != 0) {
                            keep = false;
                        }
                    } else if (len == 0) {
                        keep = false;
                    }
                    if (keep && olen + len + 2 <= cap) {
                        if (olen > 0) out[olen++] = ':';
                        memcpy(out + olen, p, len);
                        olen += len;
                    }
                    if (!colon) break;
                    p = colon + 1;
                }
                out[olen] = '\0';
                (void)setenv("PATH", out, 1);
                free(out);
            }
        }
    }
}

void backmux_sandbox_filter_env(void) {
    backmux_sandbox_filter_env_cfg(NULL);
}

void backmux_sandbox_close_extra_fds_keep2(int keep1, int keep2) {
    if (keep1 <= 2) keep1 = -1;
    if (keep2 <= 2 || keep2 == keep1) keep2 = -1;
    if (keep1 < 0 && keep2 > 2) { keep1 = keep2; keep2 = -1; }
    if (keep1 > 2 && keep2 > 2 && keep1 > keep2) { int t = keep1; keep1 = keep2; keep2 = t; }
#if defined(__linux__) && defined(SYS_close_range)
    long r1 = 0, r2 = 0, r3 = 0;
    if (keep1 < 0) {
        r1 = syscall(SYS_close_range, 3U, ~0U, 0U);
    } else if (keep2 < 0) {
        r1 = (keep1 > 3) ? syscall(SYS_close_range, 3U, (unsigned int)(keep1 - 1), 0U) : 0;
        r2 = syscall(SYS_close_range, (unsigned int)(keep1 + 1), ~0U, 0U);
    } else {
        r1 = (keep1 > 3) ? syscall(SYS_close_range, 3U, (unsigned int)(keep1 - 1), 0U) : 0;
        r2 = (keep2 > keep1 + 1) ? syscall(SYS_close_range, (unsigned int)(keep1 + 1), (unsigned int)(keep2 - 1), 0U) : 0;
        r3 = syscall(SYS_close_range, (unsigned int)(keep2 + 1), ~0U, 0U);
    }
    if (r1 == 0 && r2 == 0 && r3 == 0) return;
#endif
    DIR *d = opendir("/proc/self/fd");
#ifdef __APPLE__
    if (!d) d = opendir("/dev/fd");
#endif
    if (d) {
        int dfd = dirfd(d);
        struct dirent *ent;
        while ((ent = readdir(d)) != NULL) {
            if (ent->d_name[0] == '.') continue;
            char *end = NULL;
            long fd = strtol(ent->d_name, &end, 10);
            if (!end || *end != '\0' || fd <= 2 || fd == dfd || fd == keep1 || fd == keep2) continue;
            close((int)fd);
        }
        closedir(d);
        return;
    }
    long max_fd = sysconf(_SC_OPEN_MAX);
    if (max_fd < 0 || max_fd > 4096) max_fd = 4096;
    for (int fd = 3; fd < (int)max_fd; fd++) if (fd != keep1 && fd != keep2) close(fd);
}

void backmux_sandbox_close_extra_fds(int keep_fd) { backmux_sandbox_close_extra_fds_keep2(keep_fd, -1); }
