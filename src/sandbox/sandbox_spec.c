#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/syscall.h>
#endif
#include <arpa/inet.h>

extern char **environ;

void backmux_sandbox_set_err(char *err, size_t err_cap, const char *fmt, ...) {
    if (!err || err_cap == 0) return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(err, err_cap, fmt, ap);
    va_end(ap);
}

bool backmux_sandbox_is_root(void) {
#ifdef BACKMUX_TESTING
    const char *fake = getenv("BACKMUX_TEST_FAKE_ROOT");
    if (fake && fake[0]) return true;
#endif
    return geteuid() == 0 || getuid() == 0;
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

bool backmux_sandbox_path_is_under(const char *path, const char *prefix) {
    if (!path || !prefix || !prefix[0]) return false;
    size_t plen = strlen(prefix);
    if (plen == 1 && prefix[0] == '/') return path[0] == '/';
    while (plen > 1 && prefix[plen - 1] == '/') plen--;
    return strncmp(path, prefix, plen) == 0 && (path[plen] == '\0' || path[plen] == '/');
}

static void trim_trailing_slashes(const char *src, char *dst, size_t cap) {
    size_t n = snprintf(dst, cap, "%s", src ? src : "");
    if (n >= cap) n = cap - 1;
    while (n > 1 && dst[n - 1] == '/') dst[--n] = '\0';
}

static bool check_one_dangerous(const struct backmux_sandbox_cfg *cfg,
                                const char *norm, const char **reason_out) {
    if (strcmp(norm, "/") == 0) {
        if (reason_out) *reason_out = "cannot expose host root '/'";
        return true;
    }
    if (cfg && cfg->home[0]) {
        char home_norm[BACKMUX_PATH_MAX];
        trim_trailing_slashes(cfg->home, home_norm, sizeof(home_norm));
        if (strcmp(norm, home_norm) == 0) {
            if (reason_out) *reason_out = "cannot expose host HOME directly";
            return true;
        }
    }
    if (cfg) {
        for (int i = 0; i < cfg->hidden_count; i++) {
            if (!cfg->hidden_paths[i][0]) continue;
            if (backmux_sandbox_path_is_under(cfg->hidden_paths[i], norm)) {
                if (reason_out) *reason_out = "path contains Backmux store, config, or vault";
                return true;
            }
            if (backmux_sandbox_path_is_under(norm, cfg->hidden_paths[i])) {
                if (reason_out) *reason_out = "path is inside Backmux store, config, or vault";
                return true;
            }
        }
    }
    return false;
}

bool backmux_sandbox_is_dangerous_host_path(const struct backmux_sandbox_cfg *cfg,
                                            const char *path,
                                            const char **reason_out) {
    if (!path || path[0] != '/') return false;
    char norm[BACKMUX_PATH_MAX];
    trim_trailing_slashes(path, norm, sizeof(norm));
    if (check_one_dangerous(cfg, norm, reason_out)) return true;
    char resolved[PATH_MAX];
    if (realpath(norm, resolved) != NULL) {
        trim_trailing_slashes(resolved, norm, sizeof(norm));
        if (check_one_dangerous(cfg, norm, reason_out)) return true;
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

    if (target[0] != '/' && !(target[0] == '~' && (target[1] == '/' || target[1] == '\0'))) {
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
    if (strcmp(net, "none") == 0 || strcmp(net, "host") == 0 || strcmp(net, "default") == 0) return 0;
    size_t len = strlen(net);
    if (len >= 64) {
        backmux_sandbox_set_err(err, err_cap, "invalid --network name: too long");
        return -1;
    }
    for (size_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)net[i];
        bool alnum = (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9');
        if (i == 0 ? !alnum : !(alnum || c == '-' || c == '_')) {
            backmux_sandbox_set_err(err, err_cap, "invalid --network name '%s'", net);
            return -1;
        }
    }
    return 0;
}

static int parse_u16_port(const char *s, size_t len, uint16_t *out) {
    if (!s || len == 0 || len > 5) return -1;
    unsigned long v = 0;
    for (size_t i = 0; i < len; i++) {
        if (s[i] < '0' || s[i] > '9') return -1;
        v = v * 10 + (unsigned long)(s[i] - '0');
    }
    if (v == 0 || v > 65535) return -1;
    *out = (uint16_t)v;
    return 0;
}

int backmux_sandbox_parse_port(const char *spec, struct backmux_sandbox_port *out,
                               char *err, size_t err_cap) {
    if (!spec || !spec[0]) {
        backmux_sandbox_set_err(err, err_cap, "invalid port mapping: empty (expected [HOSTIP:]HOSTPORT:PORT)");
        return -1;
    }
    char host_ip[64] = "127.0.0.1";
    const char *ports_part = spec;
    const char *last_colon = strrchr(spec, ':');
    if (!last_colon || last_colon == spec || !last_colon[1]) {
        backmux_sandbox_set_err(err, err_cap, "invalid port mapping '%s' (expected [HOSTIP:]HOSTPORT:PORT)", spec);
        return -1;
    }
    uint16_t sandbox_port = 0;
    if (parse_u16_port(last_colon + 1, strlen(last_colon + 1), &sandbox_port) != 0) {
        backmux_sandbox_set_err(err, err_cap, "invalid sandbox port in '%s' (expected 1-65535)", spec);
        return -1;
    }
    const char *prev_colon = NULL;
    for (const char *p = last_colon - 1; p >= spec; p--) {
        if (*p == ':') {
            prev_colon = p;
            break;
        }
    }
    uint16_t host_port = 0;
    if (prev_colon) {
        size_t ip_len = (size_t)(prev_colon - spec);
        const char *ip_start = spec;
        if (ip_len >= 2 && ip_start[0] == '[' && ip_start[ip_len - 1] == ']') {
            ip_start++;
            ip_len -= 2;
        }
        if (ip_len == 0 || ip_len >= sizeof(host_ip)) {
            backmux_sandbox_set_err(err, err_cap, "invalid host IP in port mapping '%s'", spec);
            return -1;
        }
        memcpy(host_ip, ip_start, ip_len);
        host_ip[ip_len] = '\0';
        struct in_addr v4;
        struct in6_addr v6;
        if (inet_pton(AF_INET, host_ip, &v4) != 1 && inet_pton(AF_INET6, host_ip, &v6) != 1) {
            backmux_sandbox_set_err(err, err_cap, "invalid host IP '%s' in port mapping '%s'", host_ip, spec);
            return -1;
        }
        ports_part = prev_colon + 1;
    }
    if (parse_u16_port(ports_part, (size_t)(last_colon - ports_part), &host_port) != 0) {
        backmux_sandbox_set_err(err, err_cap, "invalid host port in '%s' (expected 1-65535)", spec);
        return -1;
    }
    if (out) {
        memset(out, 0, sizeof(*out));
        snprintf(out->host_ip, sizeof(out->host_ip), "%s", host_ip);
        out->host_port = host_port;
        out->sandbox_port = sandbox_port;
    }
    return 0;
}

int backmux_sandbox_validate_cfg(const struct backmux_sandbox_cfg *cfg,
                                 char *err, size_t err_cap) {
    if (!cfg) {
        backmux_sandbox_set_err(err, err_cap, "missing sandbox configuration");
        return -1;
    }
    if (!cfg->enabled) return 0;
    if (backmux_sandbox_is_root()) {
        backmux_sandbox_set_err(err, err_cap, "--sandbox cannot be used as root");
        return -1;
    }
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
    if (cfg->rw_count < 0 || cfg->rw_count > BACKMUX_SANDBOX_MAX_RW ||
        cfg->rw_root_count < 0 || cfg->rw_root_count > BACKMUX_SANDBOX_MAX_RW_ROOTS ||
        cfg->rw_entry_count < 0 || cfg->rw_entry_count > BACKMUX_SANDBOX_MAX_RW_ENTRIES ||
        cfg->rw_tmpfs_entry_count < 0 || cfg->rw_tmpfs_entry_count > BACKMUX_SANDBOX_MAX_TMPFS_ENTS ||
        cfg->ephemeral_file_count < 0 || cfg->ephemeral_file_count > BACKMUX_SANDBOX_MAX_EPH_FILES) {
        backmux_sandbox_set_err(err, err_cap, "too many writable sandbox paths");
        return -1;
    }
    if (cfg->port_count < 0 || cfg->port_count > BACKMUX_SANDBOX_MAX_PORTS) {
        backmux_sandbox_set_err(err, err_cap, "too many published ports (max %d)", BACKMUX_SANDBOX_MAX_PORTS);
        return -1;
    }
    if (backmux_sandbox_validate_network(cfg->network, err, err_cap) != 0) return -1;
    if (cfg->port_count > 0 && strcmp(cfg->network, "host") == 0) {
        backmux_sandbox_set_err(err, err_cap, "-p/--publish cannot be combined with --network host");
        return -1;
    }
    if (cfg->cwd[0]) {
        if (cfg->cwd[0] != '/' || path_has_dotdot(cfg->cwd)) {
            backmux_sandbox_set_err(err, err_cap, "invalid sandbox cwd '%s'", cfg->cwd);
            return -1;
        }
        const char *reason = NULL;
        if (backmux_sandbox_is_dangerous_host_path(cfg, cfg->cwd, &reason)) {
            backmux_sandbox_set_err(err, err_cap, "sandbox cwd '%s' refused: %s", cfg->cwd, reason);
            return -1;
        }
    }
    for (int i = 0; i < cfg->mount_count; i++) {
        const struct backmux_sandbox_mount *m = &cfg->mounts[i];
        if (!m->host[0] || !m->target[0] || m->target[0] != '/' ||
            path_has_dotdot(m->host) || path_has_dotdot(m->target) ||
            strcmp(m->target, "/") == 0) {
            backmux_sandbox_set_err(err, err_cap, "invalid sandbox mount entry #%d", i + 1);
            return -1;
        }
        /* The internal MCP bridge dir (<store>/console/<id>.mcp) holds only mcp.sock. */
        if (m->internal && strcmp(m->target, "/tmp/.backmux-mcp") == 0) continue;
        const char *reason = NULL;
        if (backmux_sandbox_is_dangerous_host_path(cfg, m->host, &reason)) {
            backmux_sandbox_set_err(err, err_cap, "sandbox mount source '%s' refused: %s", m->host, reason);
            return -1;
        }
    }
    for (int i = 0; i < cfg->tmpfs_count; i++) {
        if (backmux_sandbox_validate_tmpfs(cfg->tmpfs[i], err, err_cap) != 0) return -1;
    }
    return 0;
}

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
            if (klen >= 256) {
                continue;
            }
            char key[256];
            memcpy(key, *e, klen);
            key[klen] = '\0';
            if (!env_key_allowed(cfg, key)) {
                (void)unsetenv(key);
                removed = true;
                break;
            }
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
