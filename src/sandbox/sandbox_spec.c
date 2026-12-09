#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/syscall.h>
#endif

extern char **environ;

void backmux_sandbox_set_err(char *err, size_t err_cap, const char *fmt, ...) {
    if (!err || err_cap == 0) return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(err, err_cap, fmt, ap);
    va_end(ap);
}

static bool path_has_dotdot(const char *p) {
    if (!p || !*p) return false;
    const char *s = p;
    while (*s) {
        while (*s == '/') s++;
        if (!*s) break;
        const char *end = s;
        while (*end && *end != '/') end++;
        if ((size_t)(end - s) == 2 && s[0] == '.' && s[1] == '.') return true;
        s = end;
    }
    return false;
}

int backmux_sandbox_parse_mount(const char *spec, struct backmux_sandbox_mount *out,
                                char *err, size_t err_cap) {
    if (!spec || !spec[0]) {
        backmux_sandbox_set_err(err, err_cap, "invalid volume mount: empty specification (expected HOST:PATH[:ro])");
        return -1;
    }
    const char *c1 = strchr(spec, ':');
    if (!c1) {
        backmux_sandbox_set_err(err, err_cap, "invalid volume mount '%s' (expected HOST:PATH[:ro])", spec);
        return -1;
    }
    size_t host_len = (size_t)(c1 - spec);
    if (host_len == 0 || host_len >= BACKMUX_PATH_MAX) {
        backmux_sandbox_set_err(err, err_cap, "invalid volume mount '%s': empty or overlong host path", spec);
        return -1;
    }
    const char *rest = c1 + 1;
    const char *c2 = strchr(rest, ':');
    size_t target_len = c2 ? (size_t)(c2 - rest) : strlen(rest);
    if (target_len == 0 || target_len >= BACKMUX_PATH_MAX) {
        backmux_sandbox_set_err(err, err_cap, "invalid volume mount '%s': empty or overlong target path", spec);
        return -1;
    }
    bool ro = false;
    if (c2) {
        const char *mode = c2 + 1;
        if (strchr(mode, ':')) {
            backmux_sandbox_set_err(err, err_cap, "invalid volume mount '%s': too many ':' separators", spec);
            return -1;
        }
        if (strcmp(mode, "ro") == 0) ro = true;
        else if (strcmp(mode, "rw") == 0) ro = false;
        else {
            backmux_sandbox_set_err(err, err_cap, "invalid volume mount mode '%s' (expected ro or rw)", mode);
            return -1;
        }
    }
    char host[BACKMUX_PATH_MAX];
    char target[BACKMUX_PATH_MAX];
    memcpy(host, spec, host_len);
    host[host_len] = '\0';
    memcpy(target, rest, target_len);
    target[target_len] = '\0';

    if (target[0] != '/') {
        backmux_sandbox_set_err(err, err_cap, "invalid volume target '%s': must be an absolute path", target);
        return -1;
    }
    if (path_has_dotdot(target) || path_has_dotdot(host)) {
        backmux_sandbox_set_err(err, err_cap, "invalid volume mount '%s': '..' components are not allowed", spec);
        return -1;
    }
    if (strcmp(target, "/") == 0) {
        backmux_sandbox_set_err(err, err_cap, "invalid volume target '/': cannot mount over root");
        return -1;
    }
    if (out) {
        memset(out, 0, sizeof(*out));
        memcpy(out->host, host, host_len + 1);
        memcpy(out->target, target, target_len + 1);
        out->read_only = ro;
    }
    return 0;
}

int backmux_sandbox_validate_tmpfs(const char *path, char *err, size_t err_cap) {
    if (!path || !path[0]) {
        backmux_sandbox_set_err(err, err_cap, "invalid --tmpfs path: empty");
        return -1;
    }
    if (strlen(path) >= BACKMUX_PATH_MAX) {
        backmux_sandbox_set_err(err, err_cap, "invalid --tmpfs path: too long");
        return -1;
    }
    if (path[0] != '/') {
        backmux_sandbox_set_err(err, err_cap, "invalid --tmpfs path '%s': must be an absolute path", path);
        return -1;
    }
    if (path_has_dotdot(path)) {
        backmux_sandbox_set_err(err, err_cap, "invalid --tmpfs path '%s': '..' components are not allowed", path);
        return -1;
    }
    if (strcmp(path, "/") == 0) {
        backmux_sandbox_set_err(err, err_cap, "invalid --tmpfs path '/': cannot mount tmpfs over root");
        return -1;
    }
    return 0;
}

int backmux_sandbox_validate_network(const char *net, char *err, size_t err_cap) {
    if (!net || !net[0]) return 0;
    if (strcmp(net, "none") == 0 || strcmp(net, "host") == 0) return 0;
    size_t len = strlen(net);
    if (len >= 64) {
        backmux_sandbox_set_err(err, err_cap, "invalid --network name: too long");
        return -1;
    }
    for (size_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)net[i];
        if (!isalnum(c) && c != '-' && c != '_' && c != '.') {
            backmux_sandbox_set_err(err, err_cap, "invalid --network name '%s'", net);
            return -1;
        }
    }
    /* Named networks and 'default' require the outbound proxy (next step). */
    backmux_sandbox_set_err(err, err_cap,
                            "--network '%s' requires the sandbox network proxy (not yet enabled; use --network none or --network host)",
                            net);
    return -1;
}

int backmux_sandbox_validate_cfg(const struct backmux_sandbox_cfg *cfg,
                                 char *err, size_t err_cap) {
    if (!cfg) {
        backmux_sandbox_set_err(err, err_cap, "missing sandbox configuration");
        return -1;
    }
    if (!cfg->enabled) return 0;
    if (cfg->mount_count < 0 || cfg->mount_count > BACKMUX_SANDBOX_MAX_MOUNTS) {
        backmux_sandbox_set_err(err, err_cap, "too many sandbox volume mounts (max %d)", BACKMUX_SANDBOX_MAX_MOUNTS);
        return -1;
    }
    if (cfg->tmpfs_count < 0 || cfg->tmpfs_count > BACKMUX_SANDBOX_MAX_TMPFS) {
        backmux_sandbox_set_err(err, err_cap, "too many --tmpfs mounts (max %d)", BACKMUX_SANDBOX_MAX_TMPFS);
        return -1;
    }
    if (cfg->hidden_count < 0 || cfg->hidden_count > BACKMUX_SANDBOX_MAX_HIDDEN) {
        backmux_sandbox_set_err(err, err_cap, "too many hidden sandbox paths (max %d)", BACKMUX_SANDBOX_MAX_HIDDEN);
        return -1;
    }
    if (backmux_sandbox_validate_network(cfg->network, err, err_cap) != 0) return -1;
    if (cfg->cwd[0] && (cfg->cwd[0] != '/' || path_has_dotdot(cfg->cwd))) {
        backmux_sandbox_set_err(err, err_cap, "invalid sandbox cwd '%s'", cfg->cwd);
        return -1;
    }
    for (int i = 0; i < cfg->mount_count; i++) {
        const struct backmux_sandbox_mount *m = &cfg->mounts[i];
        if (!m->host[0] || !m->target[0] || m->target[0] != '/' ||
            path_has_dotdot(m->host) || path_has_dotdot(m->target) ||
            strcmp(m->target, "/") == 0) {
            backmux_sandbox_set_err(err, err_cap, "invalid sandbox mount entry #%d", i + 1);
            return -1;
        }
    }
    for (int i = 0; i < cfg->tmpfs_count; i++) {
        if (backmux_sandbox_validate_tmpfs(cfg->tmpfs[i], err, err_cap) != 0) return -1;
    }
    return 0;
}

void backmux_sandbox_filter_env(void) {
    if (!environ) return;
    /* Restart scan after each unsetenv because unsetenv shifts environ[]. */
    for (;;) {
        bool removed = false;
        for (char **e = environ; *e; e++) {
            if (strncmp(*e, "BACKMUX_", 8) == 0) {
                const char *eq = strchr(*e, '=');
                if (!eq || eq == *e) continue;
                size_t klen = (size_t)(eq - *e);
                if (klen >= 256) continue;
                char key[256];
                memcpy(key, *e, klen);
                key[klen] = '\0';
                (void)unsetenv(key);
                removed = true;
                break;
            }
        }
        if (!removed) break;
    }
}

void backmux_sandbox_close_extra_fds(int keep_fd) {
#if defined(__linux__) && defined(SYS_close_range)
    bool closed_via_range = false;
    if (keep_fd > 2) {
        long r1 = (keep_fd > 3) ? syscall(SYS_close_range, 3U, (unsigned int)(keep_fd - 1), 0U) : 0;
        long r2 = syscall(SYS_close_range, (unsigned int)(keep_fd + 1), ~0U, 0U);
        if (r1 == 0 && r2 == 0) closed_via_range = true;
    } else {
        if (syscall(SYS_close_range, 3U, ~0U, 0U) == 0) closed_via_range = true;
    }
    if (closed_via_range) return;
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
            if (!end || *end != '\0' || fd <= 2 || fd == dfd || fd == keep_fd) continue;
            close((int)fd);
        }
        closedir(d);
        return;
    }
    long max_fd = sysconf(_SC_OPEN_MAX);
    if (max_fd < 0 || max_fd > 4096) max_fd = 4096;
    for (int fd = 3; fd < (int)max_fd; fd++) {
        if (fd != keep_fd) close(fd);
    }
}
