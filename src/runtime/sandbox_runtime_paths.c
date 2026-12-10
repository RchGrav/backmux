/* runtime/sandbox_runtime_paths.c - read-only exposure of harness/interpreter
 * folders and PATH-resolved node/npx/uv/uvx runtimes, plus shared npx cache. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/sandbox.h"
#include "backmux/runtime_internal.h"

#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static bool path_under(const char *path, const char *root) {
    if (!path || !root || !root[0]) return false;
    size_t rlen = strlen(root);
    while (rlen > 1 && root[rlen - 1] == '/') rlen--;
    if (strncmp(path, root, rlen) != 0) return false;
    return path[rlen] == '\0' || path[rlen] == '/';
}

static bool is_system_dir_path(const char *path) {
    static const char *const dirs[] = {
        "/usr", "/bin", "/sbin", "/lib", "/lib64", "/lib32", "/libx32", "/opt", "/snap", "/nix"
    };
    for (size_t i = 0; i < sizeof(dirs) / sizeof(dirs[0]); i++) {
        if (path_under(path, dirs[i])) return true;
    }
    return false;
}

static bool is_broad_dir(const struct backmux_sandbox_cfg *sb, const char *dir) {
    static const char *const broad[] = {
        "/", "/tmp", "/var", "/var/tmp", "/home", "/Users", "/root", "/etc", "/run"
    };
    for (size_t i = 0; i < sizeof(broad) / sizeof(broad[0]); i++) {
        if (strcmp(dir, broad[i]) == 0) return true;
    }
    if (sb->home[0] && strcmp(dir, sb->home) == 0) return true;
    char home_res[PATH_MAX];
    if (sb->home[0] && realpath(sb->home, home_res) && strcmp(dir, home_res) == 0) return true;
    return false;
}

static bool conflicts_with_hidden_or_cwd(const struct backmux_sandbox_cfg *sb, const char *path, bool is_dir) {
    if (sb->cwd[0] && path_under(path, sb->cwd)) return true;
    if (is_dir && sb->cwd[0] && path_under(sb->cwd, path)) return true;
    for (int i = 0; i < sb->hidden_count; i++) {
        const char *h = sb->hidden_paths[i];
        if (!h[0]) continue;
        if (path_under(path, h)) return true;
        if (is_dir && path_under(h, path)) return true;
    }
    return false;
}

static bool is_ro_system_mount(const char *path) {
    static const char *const dirs[] = {"/run", "/etc", "/proc", "/dev", "/sys"};
    for (size_t i = 0; i < sizeof(dirs) / sizeof(dirs[0]); i++) {
        if (path_under(path, dirs[i])) return true;
    }
    return false;
}

static bool is_covered_by_toolchain_dir(const struct backmux_sandbox_cfg *sb, const char *path) {
    if (!sb || !sb->home[0] || !path || path[0] != '/') return false;
    static const char *const rels[] = {
        ".cargo/bin", ".rustup", ".nvm", ".fnm", ".local/share/fnm",
        ".local/share/uv", ".volta", ".bun/bin", "go/bin", "go/pkg/mod",
        ".pyenv/shims", ".pyenv/versions", ".local/bin"
    };
    for (size_t i = 0; i < sizeof(rels) / sizeof(rels[0]); i++) {
        char tc[BACKMUX_PATH_MAX];
        struct stat st;
        if (backmux_checked_snprintf(tc, sizeof(tc), "%s/%s", sb->home, rels[i]) != 0) continue;
        if (path_under(path, tc) && lstat(tc, &st) == 0 && S_ISDIR(st.st_mode)) return true;
    }
    return false;
}

static bool is_writable_sandbox_source(const struct backmux_sandbox_cfg *sb, const char *resolved) {
    if (!sb || !resolved || !resolved[0]) return false;
    if (sb->cwd[0] && path_under(resolved, sb->cwd)) return true;
    for (int i = 0; i < sb->rw_count; i++) {
        if (sb->rw_paths[i][0] && path_under(resolved, sb->rw_paths[i])) return true;
    }
    for (int i = 0; i < sb->rw_root_count; i++) {
        if (sb->rw_roots[i][0] && path_under(resolved, sb->rw_roots[i])) return true;
    }
    for (int i = 0; i < sb->rw_entry_count; i++) {
        if (sb->rw_entries[i][0] && path_under(resolved, sb->rw_entries[i])) return true;
    }
    for (int i = 0; i < sb->mount_count; i++) {
        if (!sb->mounts[i].read_only && sb->mounts[i].host[0] &&
            path_under(resolved, sb->mounts[i].host)) {
            return true;
        }
    }
    return false;
}

static void add_ro_mount(struct backmux_sandbox_cfg *sb, const char *target, bool want_dir) {
    if (!sb || !target || target[0] != '/' || sb->mount_count >= BACKMUX_SANDBOX_MAX_MOUNTS) return;
    char resolved[PATH_MAX];
    if (!realpath(target, resolved)) return;
    struct stat st;
    if (stat(resolved, &st) != 0) return;
    if (want_dir ? !S_ISDIR(st.st_mode) : !S_ISREG(st.st_mode)) return;
    if (is_system_dir_path(resolved) && is_system_dir_path(target)) return;
    if (is_ro_system_mount(target)) return;
    if (is_covered_by_toolchain_dir(sb, target)) return;
    if (want_dir && (is_broad_dir(sb, target) || is_broad_dir(sb, resolved))) return;
    if (is_writable_sandbox_source(sb, resolved)) return;
    if (conflicts_with_hidden_or_cwd(sb, target, want_dir) ||
        conflicts_with_hidden_or_cwd(sb, resolved, want_dir)) {
        return;
    }
    for (int i = 0; i < sb->mount_count; i++) {
        if (strcmp(sb->mounts[i].target, target) == 0) return;
        if (sb->mounts[i].read_only && path_under(target, sb->mounts[i].target)) return;
    }
    struct backmux_sandbox_mount m;
    memset(&m, 0, sizeof(m));
    if (backmux_checked_snprintf(m.host, sizeof(m.host), "%s", resolved) != 0 ||
        backmux_checked_snprintf(m.target, sizeof(m.target), "%s", target) != 0) {
        return;
    }
    m.read_only = true;
    m.internal = true;
    sb->mounts[sb->mount_count++] = m;
}

static bool parent_dir_of(const char *path, char *out, size_t out_cap) {
    if (!path || path[0] != '/') return false;
    const char *slash = strrchr(path, '/');
    if (!slash || slash == path) return false;
    size_t len = (size_t)(slash - path);
    if (len >= out_cap) return false;
    memcpy(out, path, len);
    out[len] = '\0';
    return true;
}

static bool path_list_contains(const char *path_val, const char *dir) {
    if (!path_val || !dir || !dir[0]) return false;
    size_t dlen = strlen(dir);
    const char *p = path_val;
    while (*p) {
        const char *colon = strchr(p, ':');
        size_t slen = colon ? (size_t)(colon - p) : strlen(p);
        if (slen == dlen && strncmp(p, dir, dlen) == 0) return true;
        if (!colon) break;
        p = colon + 1;
    }
    return false;
}

static void prepend_sandbox_path(struct backmux_sandbox_cfg *sb, const char *dir) {
    if (!sb || !dir || dir[0] != '/') return;
    if (path_list_contains(sb->extra_path, dir)) return;
    char next[BACKMUX_PATH_MAX];
    int rc = sb->extra_path[0]
        ? backmux_checked_snprintf(next, sizeof(next), "%s:%s", sb->extra_path, dir)
        : backmux_checked_snprintf(next, sizeof(next), "%s", dir);
    if (rc == 0) {
        snprintf(sb->extra_path, sizeof(sb->extra_path), "%s", next);
    }
}

static void maybe_expose_sibling_lib(struct backmux_sandbox_cfg *sb, const char *bin_dir) {
    size_t dlen = strlen(bin_dir);
    if (dlen > 4 && strcmp(bin_dir + dlen - 4, "/bin") == 0) {
        char libdir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(libdir, sizeof(libdir), "%.*s/lib", (int)(dlen - 4), bin_dir) == 0) {
            add_ro_mount(sb, libdir, true);
        }
    }
}

/* Exposes the parent directory of `bin_path` (resolving symlinked parent dirs
 * such as fnm's `/run/user/.../fnm_multishells/.../bin`) read-only, plus
 * sibling `../lib` when `include_sibling_lib` is true. If `bin_path`'s parent
 * lives under `/run`, also prepends the resolved real directory to sandbox PATH. */
static void expose_program_dir_ro(struct backmux_sandbox_cfg *sb, const char *bin_path, bool include_sibling_lib) {
    if (!sb || !bin_path || bin_path[0] != '/') return;
    char dir[BACKMUX_PATH_MAX];
    if (parent_dir_of(bin_path, dir, sizeof(dir))) {
        char dir_res[PATH_MAX];
        bool has_dir_res = realpath(dir, dir_res) != NULL;
        if (is_ro_system_mount(dir)) {
            if (has_dir_res && !is_ro_system_mount(dir_res)) {
                add_ro_mount(sb, dir_res, true);
                if (include_sibling_lib) maybe_expose_sibling_lib(sb, dir_res);
                prepend_sandbox_path(sb, dir_res);
            }
        } else {
            int before = sb->mount_count;
            add_ro_mount(sb, dir, true);
            if (sb->mount_count == before && is_broad_dir(sb, dir)) {
                add_ro_mount(sb, bin_path, false);
            }
            if (include_sibling_lib) maybe_expose_sibling_lib(sb, dir);
            if (has_dir_res && strcmp(dir_res, dir) != 0 && !is_ro_system_mount(dir_res)) {
                add_ro_mount(sb, dir_res, true);
                if (include_sibling_lib) maybe_expose_sibling_lib(sb, dir_res);
            }
        }
    }
    char resolved[PATH_MAX];
    if (realpath(bin_path, resolved) && strcmp(resolved, bin_path) != 0) {
        char rdir[BACKMUX_PATH_MAX];
        if (parent_dir_of(resolved, rdir, sizeof(rdir)) && !is_ro_system_mount(rdir)) {
            add_ro_mount(sb, rdir, true);
            if (include_sibling_lib) maybe_expose_sibling_lib(sb, rdir);
        }
    }
}

static bool ends_with(const char *s, const char *suffix) {
    size_t sl = strlen(s), su = strlen(suffix);
    return sl >= su && strcmp(s + sl - su, suffix) == 0;
}

/* Reads `#!` from `script_path` and exposes the interpreter's directory RO,
 * resolving `#!/usr/bin/env [-S] <interp>` on PATH. */
static void expose_shebang_interpreter_ro(struct backmux_sandbox_cfg *sb, const char *script_path) {
    int fd = open(script_path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return;
    char buf[256];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (n < 3 || buf[0] != '#' || buf[1] != '!') return;
    buf[n] = '\0';
    char *nl = strchr(buf, '\n');
    if (nl) *nl = '\0';
    char *cr = strchr(buf, '\r');
    if (cr) *cr = '\0';

    char *p = buf + 2;
    while (*p && isspace((unsigned char)*p)) p++;
    if (!*p) return;
    char *tok1 = p;
    while (*p && !isspace((unsigned char)*p)) p++;
    if (*p) *p++ = '\0';

    if (tok1[0] == '/') {
        expose_program_dir_ro(sb, tok1, false);
    }
    if (strcmp(tok1, "/usr/bin/env") == 0 || strcmp(tok1, "/bin/env") == 0 || ends_with(tok1, "/env")) {
        while (*p) {
            while (*p && isspace((unsigned char)*p)) p++;
            if (!*p) break;
            char *arg = p;
            while (*p && !isspace((unsigned char)*p)) p++;
            if (*p) *p++ = '\0';
            if (arg[0] == '-') continue; /* skip env flags like -S */
            if (strchr(arg, '=')) continue; /* skip VAR=VAL env assignments */
            char found[BACKMUX_PATH_MAX];
            if (backmux_find_binary_path(arg, found, sizeof(found)) == 0) {
                expose_program_dir_ro(sb, found, true);
            }
            break;
        }
    }
}

/* Give each sandboxed process its own isolated writable npm cache inside the
 * sandbox's private HOME (or private /tmp under --read-only / macOS), NEVER
 * sharing the host's ~/.npm/_npx or ~/.cache/npm read-write. */
static void configure_isolated_npm_cache(struct backmux_sandbox_cfg *sb) {
    if (!sb) return;
    char cache_dir[BACKMUX_PATH_MAX];
#ifdef __APPLE__
    snprintf(cache_dir, sizeof(cache_dir), "/tmp/.backmux-npm-cache");
#else
    if (sb->read_only || !sb->home[0]) {
        snprintf(cache_dir, sizeof(cache_dir), "/tmp/.backmux-npm-cache");
    } else if (backmux_checked_snprintf(cache_dir, sizeof(cache_dir), "%s/.cache/backmux-npm", sb->home) != 0) {
        snprintf(cache_dir, sizeof(cache_dir), "/tmp/.backmux-npm-cache");
    }
#endif
    static const char key[] = "npm_config_cache";
    if (sb->allow_env_count < BACKMUX_SANDBOX_MAX_ALLOW_ENV) {
        bool have = false;
        for (int i = 0; i < sb->allow_env_count; i++) {
            if (strcmp(sb->allow_env[i], key) == 0) {
                have = true;
                break;
            }
        }
        if (!have) {
            snprintf(sb->allow_env[sb->allow_env_count++], sizeof(sb->allow_env[0]), "%s", key);
        }
    }
    for (int i = 0; i < sb->set_env_count; i++) {
        if (strcmp(sb->set_env[i].key, key) == 0) return;
    }
    if (sb->set_env_count < BACKMUX_SANDBOX_MAX_SET_ENV) {
        snprintf(sb->set_env[sb->set_env_count].key, sizeof(sb->set_env[0].key), "%s", key);
        snprintf(sb->set_env[sb->set_env_count].val, sizeof(sb->set_env[0].val), "%s", cache_dir);
        sb->set_env_count++;
    }
}

void backmux_sandbox_expose_runtime_paths(struct backmux_sandbox_cfg *sb, int argc, char *const *argv) {
    if (!sb) return;
    if (argc > 0 && argv && argv[0] && argv[0][0]) {
        char exec_path[BACKMUX_PATH_MAX];
        if (backmux_find_binary_path(argv[0], exec_path, sizeof(exec_path)) == 0) {
            expose_program_dir_ro(sb, exec_path, true);
            expose_shebang_interpreter_ro(sb, exec_path);
        }
    }
    static const char *const tools[] = {"node", "npx", "uv", "uvx"};
    for (size_t i = 0; i < sizeof(tools) / sizeof(tools[0]); i++) {
        char found[BACKMUX_PATH_MAX];
        if (backmux_find_binary_path(tools[i], found, sizeof(found)) == 0) {
            expose_program_dir_ro(sb, found, true);
        }
    }
    configure_isolated_npm_cache(sb);
}
