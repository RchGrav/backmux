/* runtime/sandbox_setup.c - install or print the Linux AppArmor userns profile. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

static void format_apparmor_profile(char *buf, size_t cap, const char *bin_path) {
    snprintf(buf, cap,
             "abi <abi/4.0>,\n"
             "include <tunables/global>\n"
             "\n"
             "profile backmux %s flags=(unconfined) {\n"
             "  userns,\n"
             "}\n",
             bin_path);
}

#ifdef __linux__
static int write_profile_atomic(const char *dir, const char *profile, char *out_path, size_t out_cap) {
    if (backmux_checked_snprintf(out_path, out_cap, "%s/backmux", dir) != 0) {
        errno = ENAMETOOLONG;
        return -1;
    }
    char tmp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(tmp, sizeof(tmp), "%s/.backmux.tmp.%ld", dir, (long)getpid()) != 0) {
        errno = ENAMETOOLONG;
        return -1;
    }
    int fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0644);
    if (fd < 0) return -1;
    size_t len = strlen(profile);
    size_t off = 0;
    while (off < len) {
        ssize_t n = write(fd, profile + off, len - off);
        if (n < 0) {
            if (errno == EINTR) continue;
            int saved = errno;
            close(fd);
            (void)unlink(tmp);
            errno = saved;
            return -1;
        }
        off += (size_t)n;
    }
    if (fchmod(fd, 0644) != 0 || close(fd) != 0) {
        int saved = errno;
        (void)unlink(tmp);
        errno = saved;
        return -1;
    }
    if (rename(tmp, out_path) != 0) {
        int saved = errno;
        (void)unlink(tmp);
        errno = saved;
        return -1;
    }
    return 0;
}

static int run_apparmor_parser(const char *profile_path) {
    if (access("/sys/kernel/security/apparmor", F_OK) != 0) return 0;
    pid_t pid = fork();
    if (pid < 0) return -1;
    if (pid == 0) {
        execlp("apparmor_parser", "apparmor_parser", "-r", profile_path, (char *)NULL);
        _exit(errno == ENOENT ? 127 : 126);
    }
    int st = 0;
    while (waitpid(pid, &st, 0) < 0 && errno == EINTR) continue;
    if (WIFEXITED(st) && WEXITSTATUS(st) == 0) return 0;
    if (WIFEXITED(st) && WEXITSTATUS(st) == 127) return -2;
    return -1;
}

/* Returns 0 only if `bin_path` is a root-owned regular file and every parent
 * directory up to `/` is root-owned and not group/world writable. */
static int verify_root_owned_path(const char *bin_path, char *bad_path, size_t bad_cap) {
    struct stat st;
    if (lstat(bin_path, &st) != 0 || !S_ISREG(st.st_mode) || st.st_uid != 0 || (st.st_mode & 0022) != 0) {
        snprintf(bad_path, bad_cap, "%s", bin_path);
        return -1;
    }
    char cur[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(cur, sizeof(cur), "%s", bin_path) != 0) {
        snprintf(bad_path, bad_cap, "%s", bin_path);
        return -1;
    }
    for (;;) {
        char *sl = strrchr(cur, '/');
        if (!sl) break;
        if (sl == cur) cur[1] = '\0';
        else *sl = '\0';
        if (lstat(cur, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != 0 || (st.st_mode & 0022) != 0) {
            snprintf(bad_path, bad_cap, "%s", cur);
            return -1;
        }
        if (strcmp(cur, "/") == 0) break;
    }
    return 0;
}
#endif

static int resolve_target_bin(const char *arg_bin, const char *argv0, char *out, size_t cap) {
    char raw[BACKMUX_PATH_MAX];
    if (arg_bin && arg_bin[0]) {
        if (backmux_checked_snprintf(raw, sizeof(raw), "%s", arg_bin) != 0) return -1;
    } else if (backmux_resolve_self_executable_path(argv0, raw, sizeof(raw)) != 0) {
        return -1;
    }
    char resolved[BACKMUX_PATH_MAX];
    if (realpath(raw, resolved) != NULL) {
        return backmux_checked_snprintf(out, cap, "%s", resolved);
    }
    return backmux_checked_snprintf(out, cap, "%s", raw);
}

int backmux_cmd_sandbox_action(const char *argv0, int argc, char **argv) {
    if (argc < 1) return BACKMUX_EXIT_USAGE;
    if (strcmp(argv[0], "-h") == 0 || strcmp(argv[0], "--help") == 0 ||
        strcmp(argv[0], "help") == 0) {
        return BACKMUX_RC_SHOW_HELP;
    }
    if (strcmp(argv[0], "setup") != 0) {
        fprintf(stderr, "backmux: error: unknown sandbox subcommand '%s'\n"
                        "usage: backmux sandbox setup [--print] [--bin <path>]\n",
                argv[0]);
        return BACKMUX_EXIT_USAGE;
    }

    bool print_only = false;
    const char *bin_override = NULL;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--print") == 0) {
            print_only = true;
        } else if (strcmp(argv[i], "--bin") == 0 && i + 1 < argc) {
            bin_override = argv[++i];
        } else if (strcmp(argv[i], "-h") == 0 || strcmp(argv[i], "--help") == 0) {
            return BACKMUX_RC_SHOW_HELP;
        } else {
            fprintf(stderr, "backmux: error: unexpected argument '%s'\n"
                            "usage: backmux sandbox setup [--print] [--bin <path>]\n",
                    argv[i]);
            return BACKMUX_EXIT_USAGE;
        }
    }

    char bin_path[BACKMUX_PATH_MAX];
    if (resolve_target_bin(bin_override, argv0, bin_path, sizeof(bin_path)) != 0) {
        fprintf(stderr, "backmux: error: could not resolve backmux executable path\n");
        return 1;
    }
    if (bin_path[0] != '/' || strpbrk(bin_path, "\r\n\"'{}*?[] \t") != NULL) {
        fprintf(stderr, "backmux: error: backmux path '%s' contains characters unsupported in an AppArmor profile\n",
                bin_path);
        return 1;
    }

    char profile[BACKMUX_PATH_MAX + 256];
    format_apparmor_profile(profile, sizeof(profile), bin_path);
    if (print_only) {
        fputs(profile, stdout);
        return 0;
    }

#ifndef __linux__
    printf("AppArmor user-namespace setup applies only on Linux.\n");
    return 0;
#else
    char bad_path[BACKMUX_PATH_MAX] = "";
    if (verify_root_owned_path(bin_path, bad_path, sizeof(bad_path)) != 0) {
        char root_bin[BACKMUX_PATH_MAX] = "";
        const char *path_env = getenv("PATH");
        if (path_env && path_env[0]) {
            const char *p = path_env;
            while (*p) {
                const char *colon = strchr(p, ':');
                size_t len = colon ? (size_t)(colon - p) : strlen(p);
                if (len > 0 && len < BACKMUX_PATH_MAX - 16) {
                    char cand[BACKMUX_PATH_MAX], dummy[BACKMUX_PATH_MAX] = "";
                    if (backmux_checked_snprintf(cand, sizeof(cand), "%.*s/backmux", (int)len, p) == 0 &&
                        verify_root_owned_path(cand, dummy, sizeof(dummy)) == 0) {
                        snprintf(root_bin, sizeof(root_bin), "%s", cand);
                        break;
                    }
                }
                if (!colon) break;
                p = colon + 1;
            }
        }
        if (!root_bin[0]) {
            static const char *const root_cands[] = {"/usr/local/bin/backmux", "/usr/bin/backmux"};
            for (size_t i = 0; i < sizeof(root_cands) / sizeof(root_cands[0]); i++) {
                char dummy[BACKMUX_PATH_MAX] = "";
                if (verify_root_owned_path(root_cands[i], dummy, sizeof(dummy)) == 0) {
                    snprintf(root_bin, sizeof(root_bin), "%s", root_cands[i]);
                    break;
                }
            }
        }
        if (root_bin[0]) {
            fprintf(stderr,
                    "backmux: error: refusing to install an AppArmor userns profile for '%s' "
                    "because '%s' is writable by a non-root user (or missing).\n"
                    "Remove any ~/.local/bin/backmux copy and run:\n  sudo %s sandbox setup\n",
                    bin_path, bad_path, root_bin);
        } else {
            fprintf(stderr,
                    "backmux: error: refusing to install an AppArmor userns profile for '%s' "
                    "because '%s' is writable by a non-root user (or missing).\n"
                    "Install backmux to a root-owned folder (for example 'sudo make install PREFIX=/usr/local'), "
                    "remove any ~/.local/bin/backmux copy, and run:\n  sudo /usr/local/bin/backmux sandbox setup\n",
                    bin_path, bad_path);
        }
        return 1;
    }
    const char *aa_dir = "/etc/apparmor.d";
    bool test_dir = false;
#ifdef BACKMUX_TESTING
    const char *env_dir = getenv("BACKMUX_TEST_APPARMOR_DIR");
    if (env_dir && env_dir[0]) {
        aa_dir = env_dir;
        test_dir = true;
    }
#endif
    if (!test_dir && geteuid() != 0) {
        fprintf(stderr,
                "backmux: installing %s/backmux requires root privileges.\n"
                "Run:\n  sudo %s sandbox setup\n",
                aa_dir, bin_path);
        return 1;
    }
    struct stat st;
    if (stat(aa_dir, &st) != 0 || !S_ISDIR(st.st_mode)) {
        fprintf(stderr, "backmux: error: %s does not exist (AppArmor is not installed)\n", aa_dir);
        return 1;
    }
    char out_path[BACKMUX_PATH_MAX];
    if (write_profile_atomic(aa_dir, profile, out_path, sizeof(out_path)) != 0) {
        fprintf(stderr, "backmux: error: failed to write %s/backmux: %s\n", aa_dir, strerror(errno));
        return 1;
    }
    if (!test_dir) {
        int prc = run_apparmor_parser(out_path);
        if (prc == -2) {
            fprintf(stderr, "backmux: error: wrote %s, but apparmor_parser was not found; profile not loaded\n",
                    out_path);
            return 1;
        }
        if (prc != 0) {
            fprintf(stderr, "backmux: error: wrote %s, but apparmor_parser -r failed; profile not loaded\n",
                    out_path);
            return 1;
        }
    }
    printf("Installed AppArmor profile %s for %s\n", out_path, bin_path);
    return 0;
#endif
}

bool backmux_bridge_id_allowed(const char *id) {
    const char *env = getenv("BACKMUX_BRIDGE_ALLOWED_IDS");
    if (!env) return true;
    if (!id || !id[0]) return false;
    size_t id_len = strlen(id);
    const char *p = env;
    while (*p) {
        const char *comma = strchr(p, ',');
        size_t len = comma ? (size_t)(comma - p) : strlen(p);
        if (len == id_len && strncmp(p, id, id_len) == 0) return true;
        if (!comma) break;
        p = comma + 1;
    }
    return false;
}
