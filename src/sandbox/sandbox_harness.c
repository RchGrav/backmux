#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

/* Normalize a command word to its lowercase basename without script extensions. */
static void normalize_prog_name(const char *word, char *out, size_t cap) {
    if (!word || !cap) {
        if (cap) out[0] = '\0';
        return;
    }
    const char *slash = strrchr(word, '/');
    const char *base = slash ? slash + 1 : word;
    size_t k = 0;
    for (size_t i = 0; base[i] && k + 1 < cap; i++) {
        out[k++] = (char)tolower((unsigned char)base[i]);
    }
    out[k] = '\0';
    static const char *const exts[] = {".js", ".mjs", ".cjs", ".ts", ".py", ".exe", ".sh", ".cmd"};
    for (size_t e = 0; e < sizeof(exts) / sizeof(exts[0]); e++) {
        size_t el = strlen(exts[e]);
        if (k > el && strcmp(out + k - el, exts[e]) == 0) {
            out[k - el] = '\0';
            break;
        }
    }
}

static bool is_runner_prog(const char *name) {
    static const char *const runners[] = {"npx", "node", "uvx", "python", "python3", "bun", "deno"};
    for (size_t i = 0; i < sizeof(runners) / sizeof(runners[0]); i++) {
        if (strcmp(name, runners[i]) == 0) return true;
    }
    return false;
}

static bool harness_name_matches(const char *prog, const char *harness) {
    size_t l = strlen(harness);
    return l > 0 && strncmp(prog, harness, l) == 0 &&
           (prog[l] == '\0' || prog[l] == '-' || prog[l] == '_');
}

static bool valid_single_entry(const char *name) {
    return name && name[0] && !strchr(name, '/') &&
           strcmp(name, ".") != 0 && strcmp(name, "..") != 0;
}

static void add_unique_path(char (*arr)[BACKMUX_PATH_MAX], int *count, int max, const char *path) {
    if (!path || !path[0] || *count >= max) return;
    for (int i = 0; i < *count; i++) {
        if (strcmp(arr[i], path) == 0) return;
    }
    if (backmux_checked_snprintf(arr[*count], BACKMUX_PATH_MAX, "%s", path) == 0) {
        (*count)++;
    }
}

static void add_seed_file(struct backmux_sandbox_cfg *cfg, const char *src, const char *dst) {
    if (!cfg || !src || !src[0] || !dst || !dst[0] || cfg->seed_count >= BACKMUX_SANDBOX_MAX_SEEDS) return;
    for (int i = 0; i < cfg->seed_count; i++) {
        if (strcmp(cfg->seed_files[i].dst, dst) == 0) return;
    }
    if (backmux_checked_snprintf(cfg->seed_files[cfg->seed_count].src,
                                 sizeof(cfg->seed_files[0].src), "%s", src) == 0 &&
        backmux_checked_snprintf(cfg->seed_files[cfg->seed_count].dst,
                                 sizeof(cfg->seed_files[0].dst), "%s", dst) == 0) {
        cfg->seed_count++;
    }
}

static int resolve_rw_root_env(struct backmux_sandbox_cfg *cfg,
                               const char *env_key, const char *default_rel,
                               char *out_root, size_t out_cap, bool *from_env,
                               char *err, size_t err_cap) {
    *from_env = false;
    const char *env_val = getenv(env_key);
    if (env_val && env_val[0]) {
        if (env_val[0] != '/') {
            errno = EINVAL;
            backmux_sandbox_set_err(err, err_cap, "sandbox %s '%s' refused: must be an absolute path",
                                    env_key, env_val);
            return -1;
        }
        char norm[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(norm, sizeof(norm), "%s", env_val) != 0) {
            errno = ENAMETOOLONG;
            backmux_sandbox_set_err(err, err_cap, "sandbox %s path too long", env_key);
            return -1;
        }
        size_t n = strlen(norm);
        while (n > 1 && norm[n - 1] == '/') norm[--n] = '\0';
        const char *reason = NULL;
        if (backmux_sandbox_is_dangerous_host_path(cfg, norm, &reason)) {
            errno = EPERM;
            backmux_sandbox_set_err(err, err_cap, "sandbox %s '%s' refused: %s", env_key, norm, reason);
            return -1;
        }
        if (backmux_sandbox_harness_ensure_dir("/", norm + 1, err, err_cap) != 0) return -1;
        if (backmux_checked_snprintf(out_root, out_cap, "%s", norm) != 0) {
            errno = ENAMETOOLONG;
            return -1;
        }
        *from_env = true;
        return 0;
    }
    if (backmux_sandbox_harness_ensure_dir(cfg->home, default_rel, err, err_cap) != 0) return -1;
    if (backmux_checked_snprintf(out_root, out_cap, "%s/%s", cfg->home, default_rel) != 0) {
        errno = ENAMETOOLONG;
        return -1;
    }
    return 0;
}

static void add_set_env(struct backmux_sandbox_cfg *cfg, const char *key, const char *val) {
    if (!cfg || !key || !key[0] || !val) return;
    if (cfg->allow_env_count < BACKMUX_SANDBOX_MAX_ALLOW_ENV) {
        bool have = false;
        for (int i = 0; i < cfg->allow_env_count; i++) {
            if (strcmp(cfg->allow_env[i], key) == 0) { have = true; break; }
        }
        if (!have && strlen(key) < sizeof(cfg->allow_env[0])) {
            snprintf(cfg->allow_env[cfg->allow_env_count++], sizeof(cfg->allow_env[0]), "%s", key);
        }
    }
    if (cfg->set_env_count >= BACKMUX_SANDBOX_MAX_SET_ENV) return;
    for (int i = 0; i < cfg->set_env_count; i++) {
        if (strcmp(cfg->set_env[i].key, key) == 0) return;
    }
    if (strlen(key) < sizeof(cfg->set_env[0].key) && strlen(val) < sizeof(cfg->set_env[0].val)) {
        snprintf(cfg->set_env[cfg->set_env_count].key, sizeof(cfg->set_env[0].key), "%s", key);
        snprintf(cfg->set_env[cfg->set_env_count].val, sizeof(cfg->set_env[0].val), "%s", val);
        cfg->set_env_count++;
    }
}

int backmux_sandbox_apply_harness_paths(struct backmux_sandbox_cfg *cfg,
                                        int argc, char *const *argv,
                                        char *err, size_t err_cap) {
    if (!cfg || !cfg->enabled || !cfg->home[0] || argc <= 0 || !argv || !argv[0]) return 0;

    const char *relay_id = NULL;
    if (argc >= 5 && argv[1] && strcmp(argv[1], "_bmux_relay") == 0) {
        relay_id = argv[3];
        argv += 4;
        argc -= 4;
    }

    char candidates[3][128];
    int nc = 0;
    if (relay_id && relay_id[0]) {
        normalize_prog_name(relay_id, candidates[nc], sizeof(candidates[0]));
        if (candidates[nc][0]) nc++;
    }
    normalize_prog_name(argv[0], candidates[nc], sizeof(candidates[0]));
    int base_idx = nc;
    if (candidates[nc][0]) nc++;
    if (nc > base_idx && nc < 3 && is_runner_prog(candidates[base_idx])) {
        for (int i = 1; i < argc; i++) {
            if (!argv[i] || !argv[i][0] || argv[i][0] == '-') continue;
            normalize_prog_name(argv[i], candidates[nc], sizeof(candidates[0]));
            if (candidates[nc][0]) nc++;
            break;
        }
    }
    if (nc == 0) return 0;

    bool active = false;
    char active_rw_root[BACKMUX_PATH_MAX] = "";
    bool active_rw_from_env = false;
    for (size_t i = 0; backmux_harness_paths_lines[i]; i++) {
        char buf[512];
        snprintf(buf, sizeof(buf), "%s", backmux_harness_paths_lines[i]);
        char *hash = strchr(buf, '#');
        if (hash) *hash = '\0';
        char *p = buf;
        while (*p && isspace((unsigned char)*p)) p++;
        size_t len = strlen(p);
        while (len > 0 && isspace((unsigned char)p[len - 1])) p[--len] = '\0';
        if (len == 0) continue;

        if (p[0] == '[' && p[len - 1] == ']') {
            active = false;
            active_rw_root[0] = '\0';
            active_rw_from_env = false;
            if (strncmp(p, "[harness:", 9) == 0 && len > 10) {
                char section[64];
                size_t slen = len - 10;
                if (slen < sizeof(section)) {
                    memcpy(section, p + 9, slen);
                    section[slen] = '\0';
                    for (int c = 0; c < nc; c++) {
                        if (harness_name_matches(candidates[c], section)) {
                            active = true;
                            break;
                        }
                    }
                }
            }
            continue;
        }
        if (!active) continue;

        if (strncmp(p, "tmpfs_root ~/", 13) == 0 && p[13]) {
            const char *rel = p + 13;
            if (backmux_sandbox_harness_ensure_dir(cfg->home, rel, err, err_cap) != 0) return -1;
            char full[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", cfg->home, rel) == 0) {
                add_unique_path(cfg->tmpfs_roots, &cfg->tmpfs_root_count, BACKMUX_SANDBOX_MAX_TMPFS_ROOTS, full);
            }
        } else if (strncmp(p, "rw_root ~/", 10) == 0 && p[10]) {
            const char *rel = p + 10;
            if (backmux_sandbox_harness_ensure_dir(cfg->home, rel, err, err_cap) != 0) return -1;
            if (backmux_checked_snprintf(active_rw_root, sizeof(active_rw_root), "%s/%s", cfg->home, rel) == 0) {
                active_rw_from_env = false;
                add_unique_path(cfg->rw_roots, &cfg->rw_root_count, BACKMUX_SANDBOX_MAX_RW_ROOTS, active_rw_root);
            }
        } else if (strncmp(p, "rw_root_env ", 12) == 0 && p[12]) {
            char *sp = strchr(p + 12, ' ');
            if (sp && sp > p + 12 && strncmp(sp + 1, "~/", 2) == 0 && sp[3]) {
                *sp = '\0';
                const char *env_key = p + 12;
                const char *rel = sp + 3;
                if (resolve_rw_root_env(cfg, env_key, rel, active_rw_root, sizeof(active_rw_root),
                                        &active_rw_from_env, err, err_cap) != 0) {
                    return -1;
                }
                add_unique_path(cfg->rw_roots, &cfg->rw_root_count, BACKMUX_SANDBOX_MAX_RW_ROOTS, active_rw_root);
                if (active_rw_from_env) add_set_env(cfg, env_key, active_rw_root);
            }
        } else if (strncmp(p, "rw_entry ", 9) == 0 && active_rw_root[0] && valid_single_entry(p + 9)) {
            char full[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", active_rw_root, p + 9) == 0) {
                add_unique_path(cfg->rw_entries, &cfg->rw_entry_count, BACKMUX_SANDBOX_MAX_RW_ENTRIES, full);
            }
        } else if (strncmp(p, "ro_placeholder_dir ", 19) == 0 && active_rw_root[0] && valid_single_entry(p + 19)) {
            if (backmux_sandbox_harness_ensure_placeholder(active_rw_root, p + 19, 0, err, err_cap) != 0) return -1;
        } else if (strncmp(p, "ro_placeholder_file ", 20) == 0 && active_rw_root[0] && valid_single_entry(p + 20)) {
            if (backmux_sandbox_harness_ensure_placeholder(active_rw_root, p + 20, 1, err, err_cap) != 0) return -1;
        } else if (strncmp(p, "ro_placeholder_json ", 20) == 0 && active_rw_root[0] && valid_single_entry(p + 20)) {
            if (backmux_sandbox_harness_ensure_placeholder(active_rw_root, p + 20, 2, err, err_cap) != 0) return -1;
        } else if (strncmp(p, "tmpfs_entry ", 12) == 0 && active_rw_root[0] && valid_single_entry(p + 12)) {
            if (backmux_sandbox_harness_ensure_dir(active_rw_root, p + 12, err, err_cap) != 0) return -1;
            char full[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", active_rw_root, p + 12) == 0) {
                add_unique_path(cfg->rw_tmpfs_entries, &cfg->rw_tmpfs_entry_count,
                                BACKMUX_SANDBOX_MAX_TMPFS_ENTS, full);
            }
        } else if (strncmp(p, "ephemeral_file ", 15) == 0 && active_rw_root[0] && valid_single_entry(p + 15)) {
            int ex = backmux_sandbox_harness_check_file(active_rw_root, p + 15, err, err_cap);
            if (ex < 0) return -1;
            if (ex == 1) {
                char full[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", active_rw_root, p + 15) == 0) {
                    add_unique_path(cfg->ephemeral_files, &cfg->ephemeral_file_count,
                                    BACKMUX_SANDBOX_MAX_EPH_FILES, full);
                }
            }
        } else if (strncmp(p, "seed_env_file ", 14) == 0 && active_rw_root[0] &&
                   active_rw_from_env && valid_single_entry(p + 14)) {
            int ex = backmux_sandbox_harness_check_file(active_rw_root, p + 14, err, err_cap);
            if (ex < 0) return -1;
            if (ex == 1) {
                char full[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", active_rw_root, p + 14) == 0) {
                    add_seed_file(cfg, full, full);
                }
            }
        } else if (strncmp(p, "dir ~/", 6) == 0 && p[6]) {
            const char *rel = p + 6;
            if (backmux_sandbox_harness_ensure_dir(cfg->home, rel, err, err_cap) != 0) return -1;
            char full[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", cfg->home, rel) == 0) {
                add_unique_path(cfg->rw_paths, &cfg->rw_count, BACKMUX_SANDBOX_MAX_RW, full);
            }
        } else if (strncmp(p, "ro_dir ~/", 9) == 0 && p[9]) {
            const char *rel = p + 9;
            if (backmux_sandbox_harness_ensure_dir(cfg->home, rel, err, err_cap) != 0) return -1;
            char full[BACKMUX_PATH_MAX];
            if (cfg->mount_count < BACKMUX_SANDBOX_MAX_MOUNTS &&
                backmux_checked_snprintf(full, sizeof(full), "%s/%s", cfg->home, rel) == 0) {
                bool have = false;
                for (int i = 0; i < cfg->mount_count; i++) {
                    if (strcmp(cfg->mounts[i].target, full) == 0) { have = true; break; }
                }
                if (!have) {
                    struct backmux_sandbox_mount m;
                    memset(&m, 0, sizeof(m));
                    snprintf(m.host, sizeof(m.host), "%s", full);
                    snprintf(m.target, sizeof(m.target), "%s", full);
                    m.read_only = true;
                    m.internal = true;
                    cfg->mounts[cfg->mount_count++] = m;
                }
            }
        } else if (strncmp(p, "file ~/", 7) == 0 && p[7]) {
            const char *rel = p + 7;
            if (backmux_sandbox_harness_ensure_file(cfg->home, rel, err, err_cap) != 0) return -1;
            char full[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", cfg->home, rel) == 0) {
                add_unique_path(cfg->rw_paths, &cfg->rw_count, BACKMUX_SANDBOX_MAX_RW, full);
            }
        } else if (strncmp(p, "existing_file ~/", 16) == 0 && p[16]) {
            const char *rel = p + 16;
            int ex = backmux_sandbox_harness_check_file(cfg->home, rel, err, err_cap);
            if (ex < 0) return -1;
            if (ex == 1) {
                char full[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", cfg->home, rel) == 0) {
                    add_unique_path(cfg->rw_paths, &cfg->rw_count, BACKMUX_SANDBOX_MAX_RW, full);
                }
            }
        } else if (strncmp(p, "ephemeral ~/", 12) == 0 && p[12]) {
            char full[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", cfg->home, p + 12) == 0) {
                add_unique_path(cfg->ephemeral_paths, &cfg->ephemeral_count, BACKMUX_SANDBOX_MAX_EPHEMERAL, full);
            }
        } else if (strncmp(p, "seed_file ~/", 12) == 0 && p[12]) {
            char *sp = strchr(p + 12, ' ');
            if (sp && strncmp(sp + 1, "~/", 2) == 0 && sp[3]) {
                *sp = '\0';
                char src[BACKMUX_PATH_MAX], dst[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(src, sizeof(src), "%s/%s", cfg->home, p + 12) == 0 &&
                    backmux_checked_snprintf(dst, sizeof(dst), "%s/%s", cfg->home, sp + 3) == 0) {
                    add_seed_file(cfg, src, dst);
                }
            }
        } else if (strncmp(p, "env ", 4) == 0) {
            char *eq = strchr(p + 4, '=');
            if (!eq || eq == p + 4) continue;
            *eq = '\0';
            const char *key = p + 4;
            const char *raw_val = eq + 1;
            char val[BACKMUX_PATH_MAX];
            if (strncmp(raw_val, "~/", 2) == 0) {
                if (backmux_checked_snprintf(val, sizeof(val), "%s/%s", cfg->home, raw_val + 2) != 0) continue;
            } else {
                if (backmux_checked_snprintf(val, sizeof(val), "%s", raw_val) != 0) continue;
            }
            add_set_env(cfg, key, val);
        }
    }
    return 0;
}
