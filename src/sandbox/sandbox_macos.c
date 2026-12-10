#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __APPLE__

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

static char *build_sbpl_profile(const struct backmux_sandbox_cfg *cfg,
                                char *err, size_t err_cap) {
    struct sbpl_buf b = {0};
    sbpl_append(&b, "(version 1)\n(deny default)\n");
    sbpl_append(&b, "(allow process-exec process-fork sysctl-read ipc-posix-shm)\n");
    /* Narrow signal and mach-lookup to self and essential logging/directory services. */
    sbpl_append(&b, "(allow signal (target self))\n");
    sbpl_append(&b, "(allow mach-lookup\n"
                    "  (global-name \"com.apple.system.logger\")\n"
                    "  (global-name \"com.apple.system.DirectoryService.libinfo_v1\")\n"
                    "  (global-name \"com.apple.system.opendirectoryd.libinfo\"))\n");
    sbpl_append(&b, "(allow file-read*)\n");

    /* Hide store, config, and vault paths. */
    for (int i = 0; i < cfg->hidden_count; i++) {
        if (!cfg->hidden_paths[i][0]) continue;
        sbpl_append(&b, "(deny file-read* file-write* (subpath ");
        sbpl_append_escaped(&b, cfg->hidden_paths[i]);
        sbpl_append(&b, "))\n");
    }

    /* Internal broker mounts (MCP bridge socket dir, runtime RO paths):
     * Seatbelt evaluates last-match-wins, so allowing the private MCP bridge
     * dir here exposes only that socket dir while the rest of the store stays
     * hidden. */
    for (int i = 0; i < cfg->mount_count; i++) {
        const struct backmux_sandbox_mount *m = &cfg->mounts[i];
        if (!m->internal || !m->host[0]) continue;
        if (strcmp(m->target, "/tmp/.backmux-mcp") == 0) {
            sbpl_append(&b, "(allow file-read* file-write* (subpath ");
            sbpl_append_escaped(&b, m->host);
            sbpl_append(&b, "))\n(allow network-outbound (remote unix-socket (subpath ");
            sbpl_append_escaped(&b, m->host);
            sbpl_append(&b, ")))\n");
        } else {
            sbpl_append(&b, "(allow file-read* (subpath ");
            sbpl_append_escaped(&b, m->host);
            sbpl_append(&b, "))\n");
        }
    }

    /* Default HOME read-only; allow writes to cwd, /tmp, rw_paths, and stdio devices. */
    static const char *const rw_devs[] = {"/dev/null", "/dev/zero", "/dev/tty", "/dev/ptmx"};
    for (size_t i = 0; i < sizeof(rw_devs) / sizeof(rw_devs[0]); i++) {
        sbpl_append(&b, "(allow file-write* (literal ");
        sbpl_append_escaped(&b, rw_devs[i]);
        sbpl_append(&b, "))\n");
    }
    sbpl_append(&b, "(allow file-write* (subpath \"/tmp\") (subpath \"/private/tmp\"))\n");
    if (cfg->cwd[0] && (!cfg->home[0] || strcmp(cfg->cwd, cfg->home) != 0)) {
        sbpl_append(&b, "(allow file-write* (subpath ");
        sbpl_append_escaped(&b, cfg->cwd);
        sbpl_append(&b, "))\n");
    }
    for (int i = 0; i < cfg->rw_count; i++) {
        if (!cfg->rw_paths[i][0]) continue;
        sbpl_append(&b, "(allow file-write* (subpath ");
        sbpl_append_escaped(&b, cfg->rw_paths[i]);
        sbpl_append(&b, "))\n");
    }
    for (int i = 0; i < cfg->rw_root_count; i++) {
        if (!cfg->rw_roots[i][0]) continue;
        sbpl_append(&b, "(allow file-write* (subpath ");
        sbpl_append_escaped(&b, cfg->rw_roots[i]);
        sbpl_append(&b, "))\n");
    }
    if (strcmp(cfg->network, "host") == 0) {
        sbpl_append(&b, "(allow network*)\n");
    }

    if (b.oom || !b.data) {
        free(b.data);
        errno = ENOMEM;
        backmux_sandbox_set_err(err, err_cap, "out of memory building Seatbelt profile");
        return NULL;
    }
    return b.data;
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

    /* Pass profile inline via -p so no temp file is created or leaked. */
    char *profile = build_sbpl_profile(cfg, err, err_cap);
    if (!profile) return -1;

    backmux_sandbox_close_extra_fds(keep_fd);
    backmux_sandbox_filter_env_cfg(cfg);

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
