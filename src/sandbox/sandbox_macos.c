#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __APPLE__

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <fnmatch.h>
#include <mach-o/dyld.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

struct sbpl_buf {
    char *data;
    size_t len;
    size_t cap;
    bool oom;
};

static void sbpl_append(struct sbpl_buf *b, const char *s) {
    if (b->oom || !s) return;
    size_t n = strlen(s);
    if (b->len + n + 1 > b->cap) {
        size_t ncap = b->cap ? b->cap * 2 : 4096;
        while (ncap < b->len + n + 1) ncap *= 2;
        char *next = realloc(b->data, ncap);
        if (!next) {
            b->oom = true;
            return;
        }
        b->data = next;
        b->cap = ncap;
    }
    memcpy(b->data + b->len, s, n);
    b->len += n;
    b->data[b->len] = '\0';
}

static void sbpl_append_escaped(struct sbpl_buf *b, const char *s) {
    sbpl_append(b, "\"");
    for (; s && *s && !b->oom; s++) {
        if (*s == '"' || *s == '\\') sbpl_append(b, "\\");
        char ch[2] = { *s, '\0' };
        sbpl_append(b, ch);
    }
    sbpl_append(b, "\"");
}

static int validate_macos_support(const struct backmux_sandbox_cfg *cfg,
                                  char *err, size_t err_cap) {
    if (backmux_sandbox_is_root()) {
        errno = EPERM;
        backmux_sandbox_set_err(err, err_cap, "--sandbox cannot be used as root");
        return -1;
    }
    if (cfg->tmpfs_count > 0 || cfg->read_only) {
        errno = ENOTSUP;
        backmux_sandbox_set_err(err, err_cap,
                                "macOS Seatbelt sandbox does not support -v, --tmpfs, or --read-only");
        return -1;
    }
    for (int i = 0; i < cfg->mount_count; i++) {
        if (!cfg->mounts[i].internal) {
            errno = ENOTSUP;
            backmux_sandbox_set_err(err, err_cap,
                                    "macOS Seatbelt sandbox does not support -v, --tmpfs, or --read-only");
            return -1;
        }
    }
    return 0;
}

static void rm_tree_at(int dfd, const char *name) {
    int fd = openat(dfd, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) {
        (void)unlinkat(dfd, name, 0);
        return;
    }
    DIR *d = fdopendir(fd);
    if (!d) {
        close(fd);
        return;
    }
    struct dirent *de;
    while ((de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") != 0 && strcmp(de->d_name, "..") != 0) rm_tree_at(dirfd(d), de->d_name);
    }
    closedir(d);
    (void)unlinkat(dfd, name, AT_REMOVEDIR);
}

/* Every sandbox on macOS writes the host's shared /tmp, so an npm cache there
 * would let one agent plant code that another agent runs. Each sandboxed
 * process gets <store>/sandbox/npm.PID.NS instead, writable by it alone; a
 * later sandboxed start removes the folders of processes that have ended. */
static int make_npm_cache(const struct backmux_sandbox_cfg *cfg, char *out, size_t cap) {
    if (!cfg->sandbox_dir[0] || backmux_mkdir_p_mode(cfg->sandbox_dir, 0700) != 0) return -1;
    DIR *d = opendir(cfg->sandbox_dir);
    if (!d) return -1;
    struct dirent *de;
    while ((de = readdir(d)) != NULL) {
        if (strncmp(de->d_name, "npm.", 4) != 0) continue;
        char *end = NULL;
        long pid = strtol(de->d_name + 4, &end, 10);
        if (end == de->d_name + 4 || *end != '.' || pid <= 1 || pid == (long)getpid()) continue;
        if (kill((pid_t)pid, 0) != 0 && errno == ESRCH) rm_tree_at(dirfd(d), de->d_name);
    }
    closedir(d);
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    if (backmux_checked_snprintf(out, cap, "%s/npm.%ld.%lld", cfg->sandbox_dir, (long)getpid(),
                                 (long long)ts.tv_sec * 1000000000LL + (long long)ts.tv_nsec) != 0)
        return -1;
    return mkdir(out, 0700);
}

/* Resolve `path` via realpath (or resolve its parent + basename if `path` does
 * not exist yet) so Seatbelt rules cover both symlinked (/tmp, /var/folders)
 * and canonical (/private/tmp, /private/var/folders) spellings. */
static bool resolve_path_or_parent(const char *path, char *out, size_t cap) {
    if (!path || path[0] != '/') return false;
    char res[PATH_MAX];
    if (realpath(path, res) != NULL) {
        return backmux_checked_snprintf(out, cap, "%s", res) == 0;
    }
    const char *sl = strrchr(path, '/');
    if (!sl || sl == path || !sl[1]) return false;
    char parent[BACKMUX_PATH_MAX];
    size_t plen = (size_t)(sl - path);
    if (plen >= sizeof(parent)) return false;
    memcpy(parent, path, plen);
    parent[plen] = '\0';
    if (realpath(parent, res) == NULL) return false;
    return backmux_checked_snprintf(out, cap, "%s/%s", res, sl + 1) == 0;
}

static void sbpl_append_path_rule(struct sbpl_buf *b, const char *prefix,
                                  const char *path, const char *suffix) {
    sbpl_append(b, prefix);
    sbpl_append_escaped(b, path);
    sbpl_append(b, suffix);
    char res[BACKMUX_PATH_MAX];
    if (resolve_path_or_parent(path, res, sizeof(res)) && strcmp(res, path) != 0) {
        sbpl_append(b, prefix);
        sbpl_append_escaped(b, res);
        sbpl_append(b, suffix);
    }
}

static bool macos_rw_entry_matches(const struct backmux_sandbox_cfg *cfg,
                                   const char *root, const char *name) {
    char full[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", root, name) != 0) return false;
    for (int i = 0; i < cfg->rw_entry_count; i++) {
        if (fnmatch(cfg->rw_entries[i], full, FNM_PATHNAME) == 0) return true;
    }
    return false;
}

static char *build_sbpl_profile(const struct backmux_sandbox_cfg *cfg, const char *cache_root,
                                char *err, size_t err_cap) {
    struct sbpl_buf b = {0};
    sbpl_append(&b, "(version 1)\n(deny default)\n");
    sbpl_append(&b, "(allow process-exec process-fork sysctl-read ipc-posix-shm)\n");
    /* Narrow signal to this sandbox and mach-lookup to essential logging/directory services. */
    sbpl_append(&b, "(allow signal (target same-sandbox))\n"); /* itself and its own children (npm forwards SIGTERM) */
    sbpl_append(&b, "(allow mach-lookup\n"
                    "  (global-name \"com.apple.system.logger\")\n"
                    "  (global-name \"com.apple.system.DirectoryService.libinfo_v1\")\n"
                    "  (global-name \"com.apple.system.opendirectoryd.libinfo\"))\n");
    sbpl_append(&b, "(allow file-read*)\n");

    /* Default HOME read-only; allow writes to cwd, /tmp, rw_paths, and stdio devices. */
    static const char *const rw_devs[] = {"/dev/null", "/dev/zero", "/dev/tty", "/dev/ptmx"};
    for (size_t i = 0; i < sizeof(rw_devs) / sizeof(rw_devs[0]); i++) {
        sbpl_append_path_rule(&b, "(allow file-write* (literal ", rw_devs[i], "))\n");
    }
    sbpl_append(&b, "(allow file-write* (subpath \"/tmp\") (subpath \"/private/tmp\"))\n");
    if (!cfg->stage_dir[0] && cfg->cwd[0]) {
        sbpl_append_path_rule(&b, "(allow file-write* (subpath ", cfg->cwd, "))\n");
    }
    for (int i = 0; i < cfg->rw_count; i++) {
        if (!cfg->rw_paths[i][0]) continue;
        sbpl_append_path_rule(&b, "(allow file-write* (subpath ", cfg->rw_paths[i], "))\n");
    }
    for (int i = 0; i < cfg->rw_root_count; i++) {
        if (!cfg->rw_roots[i][0]) continue;
        sbpl_append_path_rule(&b, "(allow file-write* (subpath ", cfg->rw_roots[i], "))\n");
        /* Match Linux default-deny RO overmounts: deny writes to every existing
         * entry under rw_root outside the explicit rw_entry allow-list. */
        DIR *rd = opendir(cfg->rw_roots[i]);
        if (rd) {
            struct dirent *de;
            while ((de = readdir(rd)) != NULL) {
                if (strcmp(de->d_name, ".") == 0 || strcmp(de->d_name, "..") == 0) continue;
                if (macos_rw_entry_matches(cfg, cfg->rw_roots[i], de->d_name)) continue;
                char ep[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(ep, sizeof(ep), "%s/%s", cfg->rw_roots[i], de->d_name) == 0) {
                    sbpl_append_path_rule(&b, "(deny file-write* (subpath ", ep, "))\n");
                }
            }
            closedir(rd);
        }
    }
    if (cfg->home[0]) {
        /* Shield high-value host credential directories and files under HOME. */
        static const char *const cred_rel[] = {
            ".ssh", ".aws", ".gnupg", ".kube", ".azure",
            ".config/gcloud", ".config/gh", ".config/hub",
            ".netrc", ".git-credentials", ".npmrc", ".pypirc",
            ".docker/config.json", ".cargo/credentials", ".cargo/credentials.toml"
        };
        for (size_t i = 0; i < sizeof(cred_rel) / sizeof(cred_rel[0]); i++) {
            char cp[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(cp, sizeof(cp), "%s/%s", cfg->home, cred_rel[i]) == 0) {
                sbpl_append_path_rule(&b, "(deny file-read* file-write* (subpath ", cp, "))\n");
            }
        }
    }

    /* Hide store, config, and vault paths AFTER all write allows (including
     * /tmp and /private/tmp), emitting both original and canonical spellings
     * so Seatbelt's last-match-wins never reopens a store under /tmp or /var. */
    for (int i = 0; i < cfg->hidden_count; i++) {
        if (!cfg->hidden_paths[i][0]) continue;
        sbpl_append_path_rule(&b, "(deny file-read* file-write* (subpath ", cfg->hidden_paths[i], "))\n");
    }

    /* Internal broker mounts (MCP bridge socket dir, runtime RO paths):
     * after the store deny so only the private MCP bridge socket dir is
     * readable/connectable while the rest of the store stays hidden. */
    for (int i = 0; i < cfg->mount_count; i++) {
        const struct backmux_sandbox_mount *m = &cfg->mounts[i];
        if (!m->internal || !m->host[0]) continue;
        if (strcmp(m->target, "/tmp/.backmux-mcp") == 0) {
            /* Read and connect only, as on Linux, where the folder is mounted read-only. */
            sbpl_append_path_rule(&b, "(allow file-read* (subpath ", m->host, "))\n");
            sbpl_append_path_rule(&b, "(allow network-outbound (remote unix-socket (subpath ", m->host, ")))\n");
        } else {
            sbpl_append_path_rule(&b, "(allow file-read* (subpath ", m->host, "))\n");
            if (m->read_only) {
                sbpl_append_path_rule(&b, "(deny file-write* (subpath ", m->host, "))\n");
            }
        }
    }

    /* After the store's deny, so this one folder in it is writable. npm also
     * reads the metadata of each folder above its cache: the store and its
     * sandbox folder, which stay unlistable. */
    sbpl_append_path_rule(&b, "(allow file-read* file-write* (subpath ", cache_root, "))\n");
    if (cfg->private_self_bin[0]) {
        /* Allow read+exec of ONLY the per-process private backmux copy inside
         * the store so `mcpServers` (`backmux mcp --bridge <sock>`) can run. */
        sbpl_append_path_rule(&b, "(allow file-read* process-exec (literal ", cfg->private_self_bin, "))\n");
    }
    sbpl_append_path_rule(&b, "(allow file-read-metadata (literal ", cfg->sandbox_dir, "))\n");
    char store[BACKMUX_PATH_MAX];
    snprintf(store, sizeof(store), "%s", cfg->sandbox_dir);
    char *slash = strrchr(store, '/');
    if (slash && slash != store) {
        *slash = '\0';
        sbpl_append_path_rule(&b, "(allow file-read-metadata (literal ", store, "))\n");
    }
    const char *workspace = cfg->stage_dir[0] ? cfg->stage_view : cfg->cwd;
    if (cfg->stage_dir[0]) {
        sbpl_append_path_rule(&b, "(allow file-read* file-write* (subpath ", workspace, "))\n");
        sbpl_append_path_rule(&b, "(deny file-write* (subpath ", cfg->cwd, "))\n");
    }
    if (workspace[0]) {
        /* Deny writes to .git itself (blocking mv .git .gitx) and sensitive git metadata. */
        char dotgit[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dotgit, sizeof(dotgit), "%s/.git", workspace) == 0) {
            sbpl_append_path_rule(&b, "(deny file-write* (literal ", dotgit, "))\n");
        }
        static const char *const git_ro[] = {
            "/.git/hooks", "/.git/config", "/.git/config.worktree",
            "/.git/commondir", "/.git/info", "/.git/modules", "/.git/worktrees"
        };
        for (size_t i = 0; i < sizeof(git_ro) / sizeof(git_ro[0]); i++) {
            char gp[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(gp, sizeof(gp), "%s%s", workspace, git_ro[i]) == 0) {
                sbpl_append_path_rule(&b, "(deny file-write* (subpath ", gp, "))\n");
            }
        }
    }
    /* Deny writes to the running backmux binary itself so the sandboxed process
     * cannot replace it before host-side helper spawns. */
    {
        char self_bin[BACKMUX_PATH_MAX];
        uint32_t sz = (uint32_t)sizeof(self_bin);
        if (_NSGetExecutablePath(self_bin, &sz) == 0) {
            sbpl_append(&b, "(deny file-write* (literal ");
            sbpl_append_escaped(&b, self_bin);
            char self_res[PATH_MAX];
            if (realpath(self_bin, self_res) && strcmp(self_res, self_bin) != 0) {
                sbpl_append(&b, ") (literal ");
                sbpl_append_escaped(&b, self_res);
            }
            sbpl_append(&b, "))\n");
        }
    }
    if (strcmp(cfg->network, "host") == 0) {
        sbpl_append(&b, "(allow network*)\n");
    } else if (cfg->proxy_port > 0) {
        char port_rule[160];
        snprintf(port_rule, sizeof(port_rule),
                 "(allow system-socket (socket-domain AF_INET))\n"
                 "(allow network-outbound (remote tcp \"localhost:%u\"))\n",
                 (unsigned)cfg->proxy_port);
        sbpl_append(&b, port_rule);
    }

    if (b.oom || !b.data) {
        free(b.data);
        errno = ENOMEM;
        backmux_sandbox_set_err(err, err_cap, "out of memory building Seatbelt profile");
        return NULL;
    }
    return b.data;
}

static void apply_macos_proxy_env(uint16_t proxy_port) {
    if (proxy_port == 0) return;
    char url[64];
    snprintf(url, sizeof(url), "http://127.0.0.1:%u", (unsigned)proxy_port);
    (void)setenv("HTTP_PROXY", url, 1);
    (void)setenv("HTTPS_PROXY", url, 1);
    (void)setenv("ALL_PROXY", url, 1);
    (void)setenv("http_proxy", url, 1);
    (void)setenv("https_proxy", url, 1);
    (void)setenv("all_proxy", url, 1);
    (void)setenv("NO_PROXY", "localhost,127.0.0.1", 1);
    (void)setenv("no_proxy", "localhost,127.0.0.1", 1);
}

int backmux_sandbox_apply(const struct backmux_sandbox_cfg *cfg,
                          char *err, size_t err_cap) {
    if (!cfg || !cfg->enabled) return 0;
    if (backmux_sandbox_validate_cfg(cfg, err, err_cap) != 0) {
        errno = EINVAL;
        return -1;
    }
    if (validate_macos_support(cfg, err, err_cap) != 0) return -1;
    backmux_sandbox_close_extra_fds(cfg->keep_fd);
    backmux_sandbox_filter_env_cfg(cfg);
    return 0;
}

int backmux_sandbox_exec(const struct backmux_sandbox_cfg *cfg, int keep_fd,
                         const char *exec_path, char *const *argv,
                         char *err, size_t err_cap) {
    if (!cfg || !cfg->enabled) {
        if (exec_path && *exec_path) execv(exec_path, argv);
        else execvp(argv[0], argv);
        return -1;
    }
    if (backmux_sandbox_validate_cfg(cfg, err, err_cap) != 0) {
        errno = EINVAL;
        return -1;
    }
    if (validate_macos_support(cfg, err, err_cap) != 0) return -1;

    char cache_root[BACKMUX_PATH_MAX];
    if (make_npm_cache(cfg, cache_root, sizeof(cache_root)) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create the sandbox cache dir in '%s': %s",
                                cfg->sandbox_dir, strerror(errno));
        return -1;
    }
    char uv_cache[BACKMUX_PATH_MAX], go_cache[BACKMUX_PATH_MAX], pip_cache[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(uv_cache, sizeof(uv_cache), "%s/uv", cache_root) == 0) {
        (void)mkdir(uv_cache, 0700);
    } else {
        uv_cache[0] = '\0';
    }
    if (backmux_checked_snprintf(go_cache, sizeof(go_cache), "%s/go", cache_root) == 0) {
        (void)mkdir(go_cache, 0700);
    } else {
        go_cache[0] = '\0';
    }
    if (backmux_checked_snprintf(pip_cache, sizeof(pip_cache), "%s/pip", cache_root) == 0) {
        (void)mkdir(pip_cache, 0700);
    } else {
        pip_cache[0] = '\0';
    }
    /* Pass profile inline via -p so no temp file is created or leaked. */
    char *profile = build_sbpl_profile(cfg, cache_root, err, err_cap);
    if (!profile) return -1;

    if (cfg->life_fd >= 0) {
        int fl = fcntl(cfg->life_fd, F_GETFD);
        if (fl >= 0) (void)fcntl(cfg->life_fd, F_SETFD, fl & ~FD_CLOEXEC);
        backmux_sandbox_close_extra_fds_keep2(keep_fd, cfg->life_fd);
    } else {
        backmux_sandbox_close_extra_fds(keep_fd);
    }
    backmux_sandbox_filter_env_cfg(cfg);
    apply_macos_proxy_env(cfg->proxy_port);
    (void)setenv("npm_config_cache", cache_root, 1);
    if (uv_cache[0]) (void)setenv("UV_CACHE_DIR", uv_cache, 1);
    if (go_cache[0]) (void)setenv("GOCACHE", go_cache, 1);
    if (pip_cache[0]) (void)setenv("PIP_CACHE_DIR", pip_cache, 1);

    int argc = 0;
    while (argv && argv[argc]) argc++;
    char **sb_argv = calloc((size_t)argc + 5, sizeof(char *));
    if (!sb_argv) {
        free(profile);
        errno = ENOMEM;
        backmux_sandbox_set_err(err, err_cap, "out of memory preparing sandbox-exec");
        return -1;
    }
    int k = 0;
    sb_argv[k++] = "/usr/bin/sandbox-exec";
    sb_argv[k++] = "-p";
    sb_argv[k++] = profile;
    sb_argv[k++] = "--";
    sb_argv[k++] = (char *)(exec_path && *exec_path ? exec_path : argv[0]);
    for (int i = 1; i < argc; i++) sb_argv[k++] = argv[i];
    sb_argv[k] = NULL;

    execv("/usr/bin/sandbox-exec", sb_argv);
    int saved = errno;
    free(sb_argv);
    free(profile);
    errno = saved;
    backmux_sandbox_set_err(err, err_cap, "sandbox-exec failed: %s", strerror(saved));
    return -1;
}

#else
typedef int backmux_sandbox_macos_unused_t;
#endif /* __APPLE__ */
