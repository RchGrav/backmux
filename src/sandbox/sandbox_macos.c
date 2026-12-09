#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __APPLE__

static void emit_sbpl_escaped(FILE *f, const char *s) {
    fputc('"', f);
    for (; s && *s; s++) {
        if (*s == '"' || *s == '\\') fputc('\\', f);
        fputc(*s, f);
    }
    fputc('"', f);
}

static int write_sbpl_profile(const struct backmux_sandbox_cfg *cfg,
                              char *path_out, size_t path_cap,
                              char *err, size_t err_cap) {
    char tmpl[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(tmpl, sizeof(tmpl), "/tmp/backmux-sb-XXXXXX") != 0) {
        backmux_sandbox_set_err(err, err_cap, "sandbox profile path too long");
        return -1;
    }
    int fd = mkstemp(tmpl);
    if (fd < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create sandbox profile: %s", strerror(errno));
        return -1;
    }
    FILE *f = fdopen(fd, "w");
    if (!f) {
        close(fd);
        unlink(tmpl);
        backmux_sandbox_set_err(err, err_cap, "failed to open sandbox profile: %s", strerror(errno));
        return -1;
    }

    fputs("(version 1)\n(deny default)\n", f);
    fputs("(allow process-exec process-fork signal sysctl-read mach-lookup ipc-posix-shm)\n", f);
    fputs("(allow file-read*)\n", f);

    /* Hide store, config, and vault paths. */
    for (int i = 0; i < cfg->hidden_count; i++) {
        if (!cfg->hidden_paths[i][0]) continue;
        fputs("(deny file-read* file-write* (subpath ", f);
        emit_sbpl_escaped(f, cfg->hidden_paths[i]);
        fputs("))\n", f);
    }

    if (cfg->read_only) {
        static const char *const rw_devs[] = {"/dev/null", "/dev/zero", "/dev/tty", "/dev/ptmx"};
        for (size_t i = 0; i < sizeof(rw_devs) / sizeof(rw_devs[0]); i++) {
            fputs("(allow file-write* (literal ", f);
            emit_sbpl_escaped(f, rw_devs[i]);
            fputs("))\n", f);
        }
        fputs("(allow file-write* (subpath \"/tmp\") (subpath \"/private/tmp\"))\n", f);
        if (cfg->cwd[0]) {
            fputs("(allow file-write* (subpath ", f);
            emit_sbpl_escaped(f, cfg->cwd);
            fputs("))\n", f);
        }
        for (int i = 0; i < cfg->mount_count; i++) {
            if (!cfg->mounts[i].read_only) {
                fputs("(allow file-write* (subpath ", f);
                emit_sbpl_escaped(f, cfg->mounts[i].target);
                fputs("))\n", f);
            }
        }
        for (int i = 0; i < cfg->tmpfs_count; i++) {
            fputs("(allow file-write* (subpath ", f);
            emit_sbpl_escaped(f, cfg->tmpfs[i]);
            fputs("))\n", f);
        }
    } else {
        fputs("(allow file-write*)\n", f);
        for (int i = 0; i < cfg->hidden_count; i++) {
            if (!cfg->hidden_paths[i][0]) continue;
            fputs("(deny file-write* (subpath ", f);
            emit_sbpl_escaped(f, cfg->hidden_paths[i]);
            fputs("))\n", f);
        }
        for (int i = 0; i < cfg->mount_count; i++) {
            if (cfg->mounts[i].read_only) {
                fputs("(deny file-write* (subpath ", f);
                emit_sbpl_escaped(f, cfg->mounts[i].target);
                fputs("))\n", f);
            }
        }
    }

    if (strcmp(cfg->network, "host") == 0) {
        fputs("(allow network*)\n", f);
    }

    if (fclose(f) != 0) {
        unlink(tmpl);
        backmux_sandbox_set_err(err, err_cap, "failed to write sandbox profile: %s", strerror(errno));
        return -1;
    }
    snprintf(path_out, path_cap, "%s", tmpl);
    return 0;
}

int backmux_sandbox_apply(const struct backmux_sandbox_cfg *cfg,
                          char *err, size_t err_cap) {
    if (!cfg || !cfg->enabled) return 0;
    if (backmux_sandbox_validate_cfg(cfg, err, err_cap) != 0) {
        errno = EINVAL;
        return -1;
    }
    backmux_sandbox_close_extra_fds(cfg->keep_fd);
    backmux_sandbox_filter_env();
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
    char profile[BACKMUX_PATH_MAX];
    if (write_sbpl_profile(cfg, profile, sizeof(profile), err, err_cap) != 0) return -1;

    backmux_sandbox_close_extra_fds(keep_fd);
    backmux_sandbox_filter_env();

    int argc = 0;
    while (argv && argv[argc]) argc++;
    char **sb_argv = calloc((size_t)argc + 5, sizeof(char *));
    if (!sb_argv) {
        unlink(profile);
        errno = ENOMEM;
        backmux_sandbox_set_err(err, err_cap, "out of memory preparing sandbox-exec");
        return -1;
    }
    int k = 0;
    sb_argv[k++] = "/usr/bin/sandbox-exec";
    sb_argv[k++] = "-f";
    sb_argv[k++] = profile;
    sb_argv[k++] = "--";
    sb_argv[k++] = (char *)(exec_path && *exec_path ? exec_path : argv[0]);
    for (int i = 1; i < argc; i++) sb_argv[k++] = argv[i];
    sb_argv[k] = NULL;

    execv("/usr/bin/sandbox-exec", sb_argv);
    int saved = errno;
    free(sb_argv);
    unlink(profile);
    errno = saved;
    backmux_sandbox_set_err(err, err_cap, "sandbox-exec failed: %s", strerror(saved));
    return -1;
}

#else
typedef int backmux_sandbox_macos_unused_t;
#endif /* __APPLE__ */
