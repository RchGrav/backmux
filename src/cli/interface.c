/* cli/interface.c - backmux interface: open the Backmux primary-screen interface. */
#include "backmux/config.h"
#include "backmux/cli.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/runtime.h"
#include "backmux/sandbox.h"
#include "backmux_core.h"
#include <errno.h>
#include <limits.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static const char interface_usage[] =
    "usage: backmux interface [-c | -r [<target>]] [-n <name>] [--model <model>]\n"
    "                         [--permission-mode <mode>] [--add-dir <dir>]...\n"
    "                         [--dangerously-skip-permissions]\n"
    "                         [-p [--output-format text|json]] [<query>]\n";

static void resolve_prefix_label(char out[32]) {
    const char *env = getenv("BACKMUX_PREFIX_KEY");
    if (env && env[0] && strlen(env) < 31) {
        snprintf(out, 32, "%s", env);
        return;
    }
    unsigned char keys[8];
    size_t n = backmux_console_get_detach_keys(keys, sizeof(keys));
    unsigned char k = (n == 2) ? keys[0] : 0;
    if (k == 0) snprintf(out, 32, "Ctrl-Space");
    else if (k >= 1 && k <= 26) snprintf(out, 32, "Ctrl-%c", (char)('A' + k - 1));
    else if (k == 0x1b) snprintf(out, 32, "Esc");
    else if (k >= 0x1c && k <= 0x1f) snprintf(out, 32, "Ctrl-%c", (char)('\\' + (k - 0x1c)));
    else if (k >= 32 && k <= 126) snprintf(out, 32, "%c", (char)k);
    else snprintf(out, 32, "Ctrl-Space");
}

static bool take_opt_val(const char *arg, const char *flag, int *i, int argc, char **argv, const char **out) {
    size_t len = strlen(flag);
    if (!strcmp(arg, flag)) {
        if (*i + 1 >= argc || !argv[*i + 1][0]) {
            fprintf(stderr, "backmux: error: %s requires a value\n", flag);
            return false;
        }
        *out = argv[++(*i)];
        return true;
    }
    if (!strncmp(arg, flag, len) && arg[len] == '=') {
        if (!arg[len + 1]) {
            fprintf(stderr, "backmux: error: %s requires a value\n", flag);
            return false;
        }
        *out = arg + len + 1;
        return true;
    }
    return false;
}

static bool opt_matches(const char *arg, const char *flag) {
    size_t len = strlen(flag);
    return !strcmp(arg, flag) || (!strncmp(arg, flag, len) && arg[len] == '=');
}

int backmux_cli_interface(const char *version, const struct backmux_store *store, int argc, char **argv) {
    bool skip_permissions = false;
    bool continue_recent = false;
    bool resume_picker = false;
    bool print_mode = false;
    const char *resume_target = NULL;
    const char *session_name = NULL;
    const char *initial_query = NULL;
    const char *model = NULL;
    const char *permission_mode = NULL;
    const char *output_format = NULL;
    char add_dir_bufs[BACKMUX_SANDBOX_MAX_MOUNTS][PATH_MAX];
    const char *add_dirs[BACKMUX_SANDBOX_MAX_MOUNTS];
    size_t add_dir_count = 0;

    bool opts_done = false;
    for (int i = 0; i < argc; i++) {
        const char *arg = argv[i];
        if (!opts_done && (!strcmp(arg, "-h") || !strcmp(arg, "--help"))) {
            return BACKMUX_RC_SHOW_HELP;
        }
        if (!opts_done && !strcmp(arg, "--")) {
            opts_done = true;
            continue;
        }
        if (!opts_done && arg[0] == '-' && arg[1] != '\0') {
            if (!strcmp(arg, "--dangerously-skip-permissions")) {
                skip_permissions = true;
                continue;
            }
            if (!strcmp(arg, "-c") || !strcmp(arg, "--continue")) {
                continue_recent = true;
                continue;
            }
            if (!strcmp(arg, "-p") || !strcmp(arg, "--print")) {
                print_mode = true;
                continue;
            }
            if (!strncmp(arg, "--print=", 8)) {
                print_mode = true;
                if (!arg[8]) {
                    fprintf(stderr, "backmux: error: --print requires a query\n");
                    return BACKMUX_EXIT_USAGE;
                }
                initial_query = arg + 8;
                continue;
            }
            if (!strcmp(arg, "-r") || !strcmp(arg, "--resume")) {
                if (i + 1 < argc && argv[i + 1][0] != '-' && argv[i + 1][0] != '\0') {
                    resume_target = argv[++i];
                    resume_picker = false;
                } else {
                    resume_picker = true;
                    resume_target = NULL;
                }
                continue;
            }
            if (!strncmp(arg, "--resume=", 9)) {
                if (!arg[9]) {
                    resume_picker = true;
                    resume_target = NULL;
                } else {
                    resume_target = arg + 9;
                    resume_picker = false;
                }
                continue;
            }
            if (opt_matches(arg, "-n") || opt_matches(arg, "--name")) {
                const char *flag = opt_matches(arg, "-n") ? "-n" : "--name";
                if (!take_opt_val(arg, flag, &i, argc, argv, &session_name)) return BACKMUX_EXIT_USAGE;
                continue;
            }
            if (opt_matches(arg, "--model")) {
                if (!take_opt_val(arg, "--model", &i, argc, argv, &model)) return BACKMUX_EXIT_USAGE;
                continue;
            }
            if (opt_matches(arg, "--permission-mode")) {
                if (!take_opt_val(arg, "--permission-mode", &i, argc, argv, &permission_mode)) return BACKMUX_EXIT_USAGE;
                continue;
            }
            if (opt_matches(arg, "--output-format")) {
                if (!take_opt_val(arg, "--output-format", &i, argc, argv, &output_format)) return BACKMUX_EXIT_USAGE;
                if (strcmp(output_format, "text") != 0 && strcmp(output_format, "json") != 0) {
                    fprintf(stderr, "backmux: error: --output-format must be 'text' or 'json'\n");
                    return BACKMUX_EXIT_USAGE;
                }
                continue;
            }
            if (opt_matches(arg, "--add-dir")) {
                const char *dir = NULL;
                if (!take_opt_val(arg, "--add-dir", &i, argc, argv, &dir)) return BACKMUX_EXIT_USAGE;
                if (add_dir_count >= BACKMUX_SANDBOX_MAX_MOUNTS) {
                    fprintf(stderr, "backmux: error: too many --add-dir entries\n");
                    return BACKMUX_EXIT_USAGE;
                }
                struct stat st;
                if (stat(dir, &st) != 0) {
                    fprintf(stderr, "backmux: error: --add-dir path '%s': %s\n", dir, strerror(errno));
                    return BACKMUX_EXIT_USAGE;
                }
                if (!S_ISDIR(st.st_mode)) {
                    fprintf(stderr, "backmux: error: --add-dir path '%s' is not a directory\n", dir);
                    return BACKMUX_EXIT_USAGE;
                }
                if (!realpath(dir, add_dir_bufs[add_dir_count])) {
                    fprintf(stderr, "backmux: error: --add-dir path '%s': %s\n", dir, strerror(errno));
                    return BACKMUX_EXIT_USAGE;
                }
                add_dirs[add_dir_count] = add_dir_bufs[add_dir_count];
                add_dir_count++;
                continue;
            }
            fprintf(stderr, "backmux: error: unknown option '%s'\n", arg);
            fputs(interface_usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        if (initial_query != NULL) {
            fprintf(stderr, "backmux: error: unexpected argument '%s'\n", arg);
            fputs(interface_usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        initial_query = arg;
    }

    if (continue_recent && (resume_picker || resume_target)) {
        fprintf(stderr, "backmux: error: cannot combine -c/--continue with -r/--resume\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (output_format && !print_mode) {
        fprintf(stderr, "backmux: error: --output-format requires -p/--print\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (print_mode && resume_picker) {
        fprintf(stderr, "backmux: error: -p/--print cannot open the interactive resume picker; pass -r <target> or -c\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (print_mode && (!initial_query || !initial_query[0])) {
        fprintf(stderr, "backmux: error: -p/--print requires a query\n");
        return BACKMUX_EXIT_USAGE;
    }

    char cwd[BACKMUX_PATH_MAX];
    const char *cwd_ptr = getcwd(cwd, sizeof(cwd));
    if (!cwd_ptr) cwd_ptr = ".";

    char prefix_label[32] = "Ctrl-Space";
    resolve_prefix_label(prefix_label);

    char self[BACKMUX_PATH_MAX] = "";
    (void)backmux_resolve_self_executable_path("backmux", self, sizeof(self));
    struct backmux_acp_sandbox_ctx sb_ctx = {
        .store = store,
        .backmux_bin = self[0] ? self : NULL,
        .new_pgrp = true,
        .add_dirs = add_dir_count > 0 ? add_dirs : NULL,
        .add_dir_count = (int)add_dir_count,
    };

    bm_interface_cfg_t cfg = {
        .version = version,
        .cwd = cwd_ptr,
        .store_dir = store && store->base[0] ? store->base : NULL,
        .skip_permissions = skip_permissions ? 1 : 0,
        .prefix_label = prefix_label,
        .sandbox_spawn = (store && store->base[0]) ? backmux_acp_sandbox_spawn : NULL,
        .sandbox_ctx = (store && store->base[0]) ? &sb_ctx : NULL,
        .continue_recent = continue_recent ? 1 : 0,
        .resume_picker = resume_picker ? 1 : 0,
        .resume_target = resume_target,
        .session_name = session_name,
        .initial_query = initial_query,
        .model = model,
        .permission_mode = permission_mode,
        .add_dirs = add_dir_count > 0 ? add_dirs : NULL,
        .add_dir_count = add_dir_count,
        .print_mode = print_mode ? 1 : 0,
        .output_format = output_format,
    };
    char err[512] = {0};
    int rc = bm_interface_run(&cfg, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "interface failed");
        return 1;
    }
    return 0;
}
