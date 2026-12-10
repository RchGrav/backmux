#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/network.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"

#include <ctype.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* runtime/network_cmd.c - backmux network ls|create|inspect|rm.
 * Manages sandbox network allow lists under ~/.config/backmux/networks/. */

static const char network_usage[] =
    "usage: backmux network ls\n"
    "       backmux network create <name> --allow <host>... [--from <network>]\n"
    "       backmux network inspect <name>\n"
    "       backmux network rm <name>\n"
    "       backmux network connect <network> <target>\n"
    "       backmux network disconnect <target>\n";

static const char *network_home(const struct backmux_invocation *inv) {
    if (inv && inv->euid_root && inv->have_sudo_user && inv->invoking_home[0]) return inv->invoking_home;
    return getenv("HOME");
}

static int refuse_sudo_write(const struct backmux_invocation *inv, const char *verb) {
    if (inv && inv->euid_root && inv->have_sudo_user) {
        fprintf(stderr, "backmux: error: networks belong to %s; run backmux network %s without sudo to change them\n",
                inv->invoking_user, verb);
        return 2;
    }
    return 0;
}

static size_t count_unique_hosts(const struct backmux_net_list *list) {
    size_t unique = 0;
    for (size_t i = 0; i < list->count; i++) {
        bool dup = false;
        for (size_t j = 0; j < i; j++) {
            if (strcmp(list->rules[i].host, list->rules[j].host) == 0) {
                dup = true;
                break;
            }
        }
        if (!dup) unique++;
    }
    return unique;
}

static int cmd_ls(const char *home, int argc) {
    if (argc != 1) {
        fputs(network_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    char **user_names = NULL;
    size_t user_count = 0;
    if (backmux_network_list_user(home, &user_names, &user_count) != 0) {
        fprintf(stderr, "backmux: error: cannot list networks: %s\n", strerror(errno));
        return 1;
    }

    int name_w = 12;
    for (size_t i = 0; i < user_count; i++) {
        int l = (int)strlen(user_names[i]);
        if (l > name_w) name_w = l;
    }

    printf("%-*s  %-10s  %s\n", name_w, "NAME", "TYPE", "HOSTS");
    printf("%-*s  %-10s  %s\n", name_w, "none", "built-in", "no network access");
    printf("%-*s  %-10s  %s\n", name_w, "host", "built-in", "unrestricted host network");

    struct backmux_net_list def_list = {0};
    char err[256] = "";
    if (backmux_network_load(home, "default", &def_list, err, sizeof(err)) == 0) {
        size_t n = count_unique_hosts(&def_list);
        printf("%-*s  %-10s  %zu %s\n", name_w, "default", "built-in", n, n == 1 ? "host" : "hosts");
        backmux_net_list_free(&def_list);
    } else {
        printf("%-*s  %-10s  error (%s)\n", name_w, "default", "built-in", err[0] ? err : "invalid");
    }

    for (size_t i = 0; i < user_count; i++) {
        struct backmux_net_list ulist = {0};
        err[0] = '\0';
        if (backmux_network_load(home, user_names[i], &ulist, err, sizeof(err)) == 0) {
            size_t n = count_unique_hosts(&ulist);
            printf("%-*s  %-10s  %zu %s\n", name_w, user_names[i], "user", n, n == 1 ? "host" : "hosts");
            backmux_net_list_free(&ulist);
        } else {
            printf("%-*s  %-10s  error (%s)\n", name_w, user_names[i], "user", err[0] ? err : "invalid");
        }
    }

    backmux_network_names_free(user_names, user_count);
    return 0;
}

struct strbuf {
    char *data;
    size_t len;
    size_t cap;
};

static int sb_appendf(struct strbuf *sb, const char *fmt, ...) {
    va_list ap, ap2;
    va_start(ap, fmt);
    va_copy(ap2, ap);
    int need = vsnprintf(NULL, 0, fmt, ap);
    va_end(ap);
    if (need < 0) {
        va_end(ap2);
        return -1;
    }
    if (sb->len + (size_t)need + 1 > sb->cap) {
        size_t ncap = sb->cap ? sb->cap * 2 : 512;
        while (ncap < sb->len + (size_t)need + 1) ncap *= 2;
        char *nd = realloc(sb->data, ncap);
        if (!nd) {
            va_end(ap2);
            return -1;
        }
        sb->data = nd;
        sb->cap = ncap;
    }
    vsnprintf(sb->data + sb->len, (size_t)need + 1, fmt, ap2);
    va_end(ap2);
    sb->len += (size_t)need;
    return 0;
}

static int push_allow(const char ***allows, size_t *count, size_t *cap, const char *host) {
    if (*count == *cap) {
        size_t ncap = *cap ? *cap * 2 : 8;
        const char **na = realloc(*allows, ncap * sizeof(*na));
        if (!na) return -1;
        *allows = na;
        *cap = ncap;
    }
    (*allows)[(*count)++] = host;
    return 0;
}

static int cmd_create(const struct backmux_invocation *inv, const char *home, int argc, char **argv) {
    int sudo_rc = refuse_sudo_write(inv, "create");
    if (sudo_rc != 0) return sudo_rc;

    const char *name = NULL;
    const char *from = NULL;
    const char **allows = NULL;
    size_t allow_count = 0, allow_cap = 0;

    for (int i = 1; i < argc; i++) {
        const char *a = argv[i];
        if (!strcmp(a, "--allow")) {
            size_t added = 0;
            while (i + 1 < argc && argv[i + 1][0] != '-') {
                if (push_allow(&allows, &allow_count, &allow_cap, argv[++i]) != 0) {
                    free(allows);
                    return 1;
                }
                added++;
            }
            if (added == 0) {
                fprintf(stderr, "backmux: error: --allow requires a host\n%s", network_usage);
                free(allows);
                return BACKMUX_EXIT_USAGE;
            }
        } else if (!strncmp(a, "--allow=", 8)) {
            if (!a[8]) {
                fprintf(stderr, "backmux: error: --allow requires a host\n%s", network_usage);
                free(allows);
                return BACKMUX_EXIT_USAGE;
            }
            if (push_allow(&allows, &allow_count, &allow_cap, a + 8) != 0) {
                free(allows);
                return 1;
            }
            while (i + 1 < argc && argv[i + 1][0] != '-') {
                if (push_allow(&allows, &allow_count, &allow_cap, argv[++i]) != 0) {
                    free(allows);
                    return 1;
                }
            }
        } else if (!strcmp(a, "--from")) {
            if (i + 1 >= argc) {
                fprintf(stderr, "backmux: error: --from requires a network name\n%s", network_usage);
                free(allows);
                return BACKMUX_EXIT_USAGE;
            }
            if (from) {
                fprintf(stderr, "backmux: error: --from may only be specified once\n%s", network_usage);
                free(allows);
                return BACKMUX_EXIT_USAGE;
            }
            from = argv[++i];
        } else if (!strncmp(a, "--from=", 7)) {
            if (from) {
                fprintf(stderr, "backmux: error: --from may only be specified once\n%s", network_usage);
                free(allows);
                return BACKMUX_EXIT_USAGE;
            }
            from = a + 7;
        } else if (a[0] == '-') {
            fprintf(stderr, "backmux: error: unknown flag '%s'\n%s", a, network_usage);
            free(allows);
            return BACKMUX_EXIT_USAGE;
        } else if (!name) {
            name = a;
        } else {
            fprintf(stderr, "backmux: error: unexpected argument '%s'\n%s", a, network_usage);
            free(allows);
            return BACKMUX_EXIT_USAGE;
        }
    }

    if (!name || (allow_count == 0 && !from)) {
        fputs(network_usage, stderr);
        free(allows);
        return BACKMUX_EXIT_USAGE;
    }
    if (backmux_network_name_is_builtin(name)) {
        fprintf(stderr, "backmux: error: '%s' is a built-in network name\n", name);
        free(allows);
        return 1;
    }
    if (!backmux_network_name_valid(name)) {
        fprintf(stderr, "backmux: error: invalid network name '%s' (use 1-%d lowercase letters, digits, hyphens, or underscores, starting with a letter or digit)\n",
                name, BACKMUX_NET_NAME_MAX);
        free(allows);
        return BACKMUX_EXIT_USAGE;
    }

    char path[BACKMUX_PATH_MAX];
    if (backmux_network_file_path(home, name, path, sizeof(path)) != 0) {
        fprintf(stderr, "backmux: error: cannot resolve path for network '%s'\n", name);
        free(allows);
        return 1;
    }
    if (backmux_path_exists(path)) {
        fprintf(stderr, "backmux: error: network '%s' already exists\n", name);
        free(allows);
        return 1;
    }

    for (size_t i = 0; i < allow_count; i++) {
        if (!backmux_network_host_valid(allows[i])) {
            fprintf(stderr, "backmux: error: invalid host '%s'\n", allows[i]);
            free(allows);
            return BACKMUX_EXIT_USAGE;
        }
    }

    struct backmux_net_list base = {0};
    if (from) {
        if (!strcmp(from, "host")) {
            fprintf(stderr, "backmux: error: cannot copy host rules from 'host' (unrestricted network)\n");
            free(allows);
            return 1;
        }
        char err[256] = "";
        if (backmux_network_load(home, from, &base, err, sizeof(err)) != 0) {
            fprintf(stderr, "backmux: error: %s\n", err[0] ? err : "failed to load base network");
            free(allows);
            return 1;
        }
    }

    struct strbuf sb = {0};
    int rc = sb_appendf(&sb, "# Backmux sandbox network: %s\n", name);
    if (rc == 0 && from) rc = sb_appendf(&sb, "# Base network: %s\n", from);

    const char *cur_sec = NULL;
    for (size_t i = 0; rc == 0 && i < base.count; i++) {
        const char *sec = base.rules[i].section;
        if (sec[0] && (!cur_sec || strcmp(cur_sec, sec) != 0)) {
            rc = sb_appendf(&sb, "\n[%s]\n", sec);
            cur_sec = sec;
        } else if (!sec[0] && cur_sec && cur_sec[0]) {
            rc = sb_appendf(&sb, "\n");
            cur_sec = "";
        }
        if (rc == 0) rc = sb_appendf(&sb, "%s\n", base.rules[i].host);
    }

    if (rc == 0 && allow_count > 0) {
        rc = sb_appendf(&sb, "\n[allow]\n");
        for (size_t i = 0; rc == 0 && i < allow_count; i++) {
            char lower[BACKMUX_NET_HOST_MAX + 1];
            size_t hl = strlen(allows[i]);
            for (size_t j = 0; j < hl; j++) lower[j] = (char)tolower((unsigned char)allows[i][j]);
            lower[hl] = '\0';
            rc = sb_appendf(&sb, "%s\n", lower);
        }
    }

    backmux_net_list_free(&base);
    free(allows);

    if (rc != 0) {
        free(sb.data);
        fprintf(stderr, "backmux: error: out of memory\n");
        return 1;
    }
    if (backmux_network_write_atomic(home, name, sb.data, sb.len) != 0) {
        fprintf(stderr, "backmux: error: cannot write network '%s': %s\n", name, strerror(errno));
        free(sb.data);
        return 1;
    }
    free(sb.data);
    return 0;
}

static int cmd_inspect(const char *home, int argc, char **argv) {
    if (argc != 2 || !argv[1][0]) {
        fputs(network_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    const char *name = argv[1];
    if (!strcmp(name, "none")) {
        printf("network: none (built-in)\nno hosts allowed\n");
        return 0;
    }
    if (!strcmp(name, "host")) {
        printf("network: host (built-in)\nunrestricted host network\n");
        return 0;
    }

    struct backmux_net_list list = {0};
    char err[256] = "";
    if (backmux_network_load(home, name, &list, err, sizeof(err)) != 0) {
        fprintf(stderr, "backmux: error: %s\n", err[0] ? err : "cannot inspect network");
        return 1;
    }

    printf("network: %s (%s)\n", name, backmux_network_name_is_builtin(name) ? "built-in" : "user");
    if (list.count == 0) {
        printf("no hosts allowed\n");
        backmux_net_list_free(&list);
        return 0;
    }

    const char *prev_sec = NULL;
    const char *prev_src = NULL;
    for (size_t i = 0; i < list.count; i++) {
        const struct backmux_net_rule *r = &list.rules[i];
        bool changed = !prev_src || strcmp(prev_src, r->source) != 0 || !prev_sec || strcmp(prev_sec, r->section) != 0;
        if (changed) {
            if (r->section[0]) printf("\n[%s]  # %s\n", r->section, r->source);
            else printf("\n# %s\n", r->source);
            prev_sec = r->section;
            prev_src = r->source;
        }
        printf("  %s\n", r->host);
    }

    backmux_net_list_free(&list);
    return 0;
}

static int cmd_rm(const struct backmux_invocation *inv, const char *home, int argc, char **argv) {
    int sudo_rc = refuse_sudo_write(inv, "rm");
    if (sudo_rc != 0) return sudo_rc;

    if (argc != 2 || !argv[1][0]) {
        fputs(network_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    const char *name = argv[1];
    if (backmux_network_name_is_builtin(name)) {
        fprintf(stderr, "backmux: error: cannot remove built-in network '%s'\n", name);
        return 1;
    }
    if (!backmux_network_name_valid(name)) {
        fprintf(stderr, "backmux: error: invalid network name '%s'\n", name);
        return BACKMUX_EXIT_USAGE;
    }
    if (backmux_network_remove(home, name) != 0) {
        if (errno == ENOENT) fprintf(stderr, "backmux: error: no network named '%s'\n", name);
        else fprintf(stderr, "backmux: error: cannot remove network '%s': %s\n", name, strerror(errno));
        return 1;
    }
    return 0;
}

int backmux_cmd_network_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                               const struct backmux_store *system_store, int argc, char **argv) {
    for (int i = 0; i < argc; i++) {
        if (!strcmp(argv[i], "-h") || !strcmp(argv[i], "--help")) return BACKMUX_RC_SHOW_HELP;
    }
    if (argc < 1) {
        fputs(network_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    const char *home = network_home(inv);
    if (!home || !*home) {
        fprintf(stderr, "backmux: error: HOME is not set\n");
        return 3;
    }
    if (!strcmp(argv[0], "ls")) return cmd_ls(home, argc);
    if (!strcmp(argv[0], "create")) return cmd_create(inv, home, argc, argv);
    if (!strcmp(argv[0], "inspect")) return cmd_inspect(home, argc, argv);
    if (!strcmp(argv[0], "rm")) return cmd_rm(inv, home, argc, argv);
    if (!strcmp(argv[0], "connect")) {
        if (argc != 3) {
            fputs(network_usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        return backmux_sandbox_network_live_switch(inv, user_store, system_store, home, argv[1], argv[2]);
    }
    if (!strcmp(argv[0], "disconnect")) {
        if (argc != 2) {
            fputs(network_usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        return backmux_sandbox_network_live_switch(inv, user_store, system_store, home, "none", argv[1]);
    }
    fprintf(stderr, "backmux: error: unknown network command '%s'\n%s", argv[0], network_usage);
    return BACKMUX_EXIT_USAGE;
}
