#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/network.h"

#include <arpa/inet.h>
#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

/* store/networks.c - network allow-list parser, validator, matcher, and store.
 *
 * Built-in "default" is compiled in from data/sandbox/default-allow.txt and
 * extended by .txt files in ~/.config/backmux/policies/allow.d/ in sorted
 * filename order. User-defined networks live in ~/.config/backmux/networks/<name>.txt. */

static void set_err(char *err, size_t err_n, const char *fmt, ...) {
    if (!err || err_n == 0) return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(err, err_n, fmt, ap);
    va_end(ap);
}

void backmux_net_list_free(struct backmux_net_list *list) {
    if (!list) return;
    for (size_t i = 0; i < list->count; i++) {
        free(list->rules[i].host);
        free(list->rules[i].section);
        free(list->rules[i].source);
    }
    free(list->rules);
    list->rules = NULL;
    list->count = 0;
    list->cap = 0;
}

static int net_list_push(struct backmux_net_list *list, const char *host, const char *section, const char *source) {
    if (list->count == list->cap) {
        size_t ncap = list->cap ? list->cap * 2 : 32;
        struct backmux_net_rule *nr = realloc(list->rules, ncap * sizeof(*nr));
        if (!nr) return -1;
        list->rules = nr;
        list->cap = ncap;
    }
    char *h = strdup(host);
    char *sec = strdup(section ? section : "");
    char *src = strdup(source ? source : "");
    if (!h || !sec || !src) {
        free(h);
        free(sec);
        free(src);
        return -1;
    }
    list->rules[list->count].host = h;
    list->rules[list->count].section = sec;
    list->rules[list->count].source = src;
    list->count++;
    return 0;
}

bool backmux_network_name_valid(const char *name) {
    if (!name || !*name) return false;
    size_t len = 0;
    for (const unsigned char *p = (const unsigned char *)name; *p; p++, len++) {
        if (len >= BACKMUX_NET_NAME_MAX) return false;
        bool alnum = (*p >= 'a' && *p <= 'z') || (*p >= '0' && *p <= '9');
        if (len == 0 ? !alnum : !(alnum || *p == '_' || *p == '-')) return false;
    }
    return len > 0;
}

bool backmux_network_name_is_builtin(const char *name) {
    if (!name) return false;
    return !strcmp(name, "none") || !strcmp(name, "host") || !strcmp(name, "default");
}

static bool valid_dns_hostname(const char *s, int min_labels) {
    if (!s || !*s || s[0] == '.') return false;
    int labels = 0;
    const char *p = s;
    while (*p) {
        const char *start = p;
        size_t llen = 0;
        while (*p && *p != '.') {
            unsigned char c = (unsigned char)*p;
            bool ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-';
            if (!ok) return false;
            llen++;
            p++;
        }
        if (llen == 0 || llen > 63) return false;
        if (start[0] == '-' || start[llen - 1] == '-') return false;
        labels++;
        if (*p == '.') {
            p++;
            if (!*p) return false; /* trailing dot not allowed */
        }
    }
    return labels >= min_labels;
}

bool backmux_network_host_valid(const char *host) {
    if (!host || !*host) return false;
    size_t len = strlen(host);
    if (len > BACKMUX_NET_HOST_MAX) return false;
    for (size_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)host[i];
        if (c <= 0x20 || c >= 0x7f) return false;
        if (c == '/' || c == '@' || c == '?' || c == '#' || c == '[' || c == ']' || c == '\\') return false;
    }
    struct in_addr v4;
    if (inet_pton(AF_INET, host, &v4) == 1) return true;
    struct in6_addr v6;
    if (inet_pton(AF_INET6, host, &v6) == 1) return true;
    if (strchr(host, ':') != NULL) return false;
    if (host[0] == '*') {
        if (host[1] != '.' || host[2] == '\0') return false;
        return valid_dns_hostname(host + 2, 2);
    }
    return valid_dns_hostname(host, 1);
}

bool backmux_network_host_allowed(const struct backmux_net_list *list, const char *host) {
    if (!list || !host || !*host) return false;
    size_t hlen = strlen(host);
    if (hlen > BACKMUX_NET_HOST_MAX) return false;
    char lower[BACKMUX_NET_HOST_MAX + 1];
    for (size_t i = 0; i < hlen; i++) lower[i] = (char)tolower((unsigned char)host[i]);
    lower[hlen] = '\0';

    for (size_t i = 0; i < list->count; i++) {
        const char *rule = list->rules[i].host;
        if (!rule) continue;
        if (rule[0] == '*' && rule[1] == '.') {
            const char *suffix = rule + 1; /* ".example.com" */
            size_t slen = strlen(suffix);
            if (hlen > slen && memcmp(lower + (hlen - slen), suffix, slen) == 0) return true;
        } else if (strcmp(lower, rule) == 0) {
            return true;
        }
    }
    return false;
}

static int config_root_dir(const char *home, char *out, size_t n) {
    char cfg[BACKMUX_PATH_MAX];
    if (backmux_settings_path(home, cfg, sizeof(cfg)) != 0) return -1;
    char *slash = strrchr(cfg, '/');
    if (!slash || slash == cfg) {
        errno = EINVAL;
        return -1;
    }
    *slash = '\0';
    return backmux_checked_snprintf(out, n, "%s", cfg);
}

int backmux_networks_dir(const char *home, char *out, size_t n) {
    char root[BACKMUX_PATH_MAX];
    if (config_root_dir(home, root, sizeof(root)) != 0) return -1;
    return backmux_checked_snprintf(out, n, "%s/networks", root);
}

int backmux_allow_d_dir(const char *home, char *out, size_t n) {
    char root[BACKMUX_PATH_MAX];
    if (config_root_dir(home, root, sizeof(root)) != 0) return -1;
    return backmux_checked_snprintf(out, n, "%s/policies/allow.d", root);
}

int backmux_network_file_path(const char *home, const char *name, char *out, size_t n) {
    if (!backmux_network_name_valid(name)) {
        errno = EINVAL;
        return -1;
    }
    char dir[BACKMUX_PATH_MAX];
    if (backmux_networks_dir(home, dir, sizeof(dir)) != 0) return -1;
    return backmux_checked_snprintf(out, n, "%s/%s.txt", dir, name);
}

static int parse_line(const char *line, size_t len, size_t lineno, const char *source, char *section, size_t sec_cap,
                      struct backmux_net_list *out, char *err, size_t err_n) {
    while (len > 0 && (line[len - 1] == '\n' || line[len - 1] == '\r')) len--;
    const char *hash = memchr(line, '#', len);
    if (hash) len = (size_t)(hash - line);
    while (len > 0 && (*line == ' ' || *line == '\t')) {
        line++;
        len--;
    }
    while (len > 0 && (line[len - 1] == ' ' || line[len - 1] == '\t')) len--;
    if (len == 0) return 0;

    if (line[0] == '[') {
        if (line[len - 1] != ']') {
            set_err(err, err_n, "%s:%zu: unclosed section header", source ? source : "network", lineno);
            errno = EINVAL;
            return -1;
        }
        const char *s = line + 1;
        size_t slen = len - 2;
        while (slen > 0 && (*s == ' ' || *s == '\t')) {
            s++;
            slen--;
        }
        while (slen > 0 && (s[slen - 1] == ' ' || s[slen - 1] == '\t')) slen--;
        if (slen == 0 || slen >= sec_cap) {
            set_err(err, err_n, "%s:%zu: invalid section name", source ? source : "network", lineno);
            errno = EINVAL;
            return -1;
        }
        for (size_t i = 0; i < slen; i++) {
            unsigned char c = (unsigned char)s[i];
            if (c < 0x20 || c >= 0x7f) {
                set_err(err, err_n, "%s:%zu: control character in section name", source ? source : "network", lineno);
                errno = EINVAL;
                return -1;
            }
        }
        memcpy(section, s, slen);
        section[slen] = '\0';
        return 0;
    }

    if (len > BACKMUX_NET_HOST_MAX) {
        set_err(err, err_n, "%s:%zu: host entry too long", source ? source : "network", lineno);
        errno = EINVAL;
        return -1;
    }
    char host[BACKMUX_NET_HOST_MAX + 1];
    memcpy(host, line, len);
    host[len] = '\0';
    if (!backmux_network_host_valid(host)) {
        set_err(err, err_n, "%s:%zu: invalid host entry '%s'", source ? source : "network", lineno, host);
        errno = EINVAL;
        return -1;
    }
    for (size_t i = 0; i < len; i++) host[i] = (char)tolower((unsigned char)host[i]);
    if (net_list_push(out, host, section, source) != 0) {
        set_err(err, err_n, "out of memory");
        return -1;
    }
    return 0;
}

int backmux_network_parse_text(const char *text, const char *source, struct backmux_net_list *out, char *err,
                               size_t err_n) {
    if (!text || !out) {
        errno = EINVAL;
        return -1;
    }
    char section[128] = "";
    size_t lineno = 1;
    for (const char *p = text; *p; lineno++) {
        const char *nl = strchr(p, '\n');
        size_t len = nl ? (size_t)(nl - p) : strlen(p);
        if (parse_line(p, len, lineno, source, section, sizeof(section), out, err, err_n) != 0) return -1;
        p = nl ? nl + 1 : p + len;
    }
    return 0;
}

int backmux_network_parse_lines(const char *const *lines, const char *source, struct backmux_net_list *out, char *err,
                                size_t err_n) {
    if (!lines || !out) {
        errno = EINVAL;
        return -1;
    }
    char section[128] = "";
    for (size_t i = 0; lines[i]; i++) {
        if (parse_line(lines[i], strlen(lines[i]), i + 1, source, section, sizeof(section), out, err, err_n) != 0)
            return -1;
    }
    return 0;
}

static int cmp_str_ptr(const void *a, const void *b) {
    const char *sa = *(const char *const *)a;
    const char *sb = *(const char *const *)b;
    return strcmp(sa, sb);
}

void backmux_network_names_free(char **names, size_t count) {
    if (!names) return;
    for (size_t i = 0; i < count; i++) free(names[i]);
    free(names);
}

static int list_txt_entries(const char *dir, bool strip_ext, bool validate_net_name, char ***out_names,
                            size_t *out_count) {
    *out_names = NULL;
    *out_count = 0;
    DIR *dp = opendir(dir);
    if (!dp) {
        if (errno == ENOENT || errno == ENOTDIR) return 0;
        return -1;
    }
    char **items = NULL;
    size_t count = 0, cap = 0;
    struct dirent *de;
    while ((de = readdir(dp)) != NULL) {
        const char *dname = de->d_name;
        if (dname[0] == '.') continue;
        if (!backmux_has_suffix(dname, ".txt")) continue;
        size_t stem_len = strlen(dname) - 4;
        if (stem_len == 0) continue;
        char stem[BACKMUX_NET_NAME_MAX + 1];
        if (strip_ext || validate_net_name) {
            if (stem_len > BACKMUX_NET_NAME_MAX) continue;
            memcpy(stem, dname, stem_len);
            stem[stem_len] = '\0';
            if (validate_net_name && (!backmux_network_name_valid(stem) || backmux_network_name_is_builtin(stem)))
                continue;
        }
        const char *entry = strip_ext ? stem : dname;
        if (count == cap) {
            size_t ncap = cap ? cap * 2 : 16;
            char **ni = realloc(items, ncap * sizeof(*ni));
            if (!ni) {
                closedir(dp);
                backmux_network_names_free(items, count);
                return -1;
            }
            items = ni;
            cap = ncap;
        }
        items[count] = strdup(entry);
        if (!items[count]) {
            closedir(dp);
            backmux_network_names_free(items, count);
            return -1;
        }
        count++;
    }
    closedir(dp);
    if (count > 1) qsort(items, count, sizeof(*items), cmp_str_ptr);
    *out_names = items;
    *out_count = count;
    return 0;
}

int backmux_network_list_user(const char *home, char ***names_out, size_t *count_out) {
    char dir[BACKMUX_PATH_MAX];
    if (backmux_networks_dir(home, dir, sizeof(dir)) != 0) return -1;
    return list_txt_entries(dir, true, true, names_out, count_out);
}

int backmux_network_load(const char *home, const char *name, struct backmux_net_list *out, char *err, size_t err_n) {
    if (!name || !out) {
        errno = EINVAL;
        return -1;
    }
    memset(out, 0, sizeof(*out));
    if (!strcmp(name, "none") || !strcmp(name, "host")) return 0;

    if (!strcmp(name, "default")) {
        if (backmux_network_parse_lines(backmux_default_allow_lines, "built-in default", out, err, err_n) != 0) {
            backmux_net_list_free(out);
            return -1;
        }
        if (!home || !*home) return 0;
        char dir[BACKMUX_PATH_MAX];
        if (backmux_allow_d_dir(home, dir, sizeof(dir)) != 0) return 0;
        char **files = NULL;
        size_t nfiles = 0;
        if (list_txt_entries(dir, false, false, &files, &nfiles) != 0) {
            set_err(err, err_n, "cannot read %s: %s", dir, strerror(errno));
            backmux_net_list_free(out);
            return -1;
        }
        for (size_t i = 0; i < nfiles; i++) {
            char path[BACKMUX_PATH_MAX], src[300];
            if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, files[i]) != 0 ||
                backmux_checked_snprintf(src, sizeof(src), "allow.d/%s", files[i]) != 0) {
                set_err(err, err_n, "path too long for allow.d/%s", files[i]);
                backmux_network_names_free(files, nfiles);
                backmux_net_list_free(out);
                return -1;
            }
            char *text = NULL;
            if (backmux_read_owned_file_no_symlink(path, &text) != 0) {
                set_err(err, err_n, "cannot read %s: %s", path, strerror(errno));
                backmux_network_names_free(files, nfiles);
                backmux_net_list_free(out);
                return -1;
            }
            int prc = backmux_network_parse_text(text, src, out, err, err_n);
            free(text);
            if (prc != 0) {
                backmux_network_names_free(files, nfiles);
                backmux_net_list_free(out);
                return -1;
            }
        }
        backmux_network_names_free(files, nfiles);
        return 0;
    }

    if (!backmux_network_name_valid(name)) {
        set_err(err, err_n, "invalid network name '%s'", name);
        errno = EINVAL;
        return -1;
    }
    char path[BACKMUX_PATH_MAX], src[128];
    if (backmux_network_file_path(home, name, path, sizeof(path)) != 0 ||
        backmux_checked_snprintf(src, sizeof(src), "networks/%s.txt", name) != 0) {
        set_err(err, err_n, "cannot resolve network path for '%s'", name);
        return -1;
    }
    char *text = NULL;
    if (backmux_read_owned_file_no_symlink(path, &text) != 0) {
        int saved = errno;
        if (saved == ENOENT || saved == ENOTDIR) set_err(err, err_n, "no network named '%s'", name);
        else set_err(err, err_n, "cannot read %s: %s", path, strerror(saved));
        errno = saved;
        return -1;
    }
    int prc = backmux_network_parse_text(text, src, out, err, err_n);
    free(text);
    if (prc != 0) {
        backmux_net_list_free(out);
        return -1;
    }
    return 0;
}

int backmux_network_load_filtered(const char *home, const char *name, const char *const *exclude_sections,
                                  size_t exclude_count, struct backmux_net_list *out, char *err, size_t err_n) {
    if (backmux_network_load(home, name, out, err, err_n) != 0) return -1;
    if (!exclude_sections || exclude_count == 0 || out->count == 0) return 0;
    size_t write_idx = 0;
    for (size_t i = 0; i < out->count; i++) {
        bool excluded = false;
        const char *sec = out->rules[i].section;
        if (sec && sec[0]) {
            for (size_t j = 0; j < exclude_count; j++) {
                if (exclude_sections[j] && strcmp(sec, exclude_sections[j]) == 0) {
                    excluded = true;
                    break;
                }
            }
        }
        if (excluded) {
            free(out->rules[i].host);
            free(out->rules[i].section);
            free(out->rules[i].source);
        } else {
            if (write_idx != i) out->rules[write_idx] = out->rules[i];
            write_idx++;
        }
    }
    out->count = write_idx;
    return 0;
}

int backmux_network_write_atomic(const char *home, const char *name, const char *content, size_t len) {
    if (!backmux_network_name_valid(name) || backmux_network_name_is_builtin(name)) {
        errno = EINVAL;
        return -1;
    }
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX];
    if (backmux_networks_dir(home, dir, sizeof(dir)) != 0 ||
        backmux_network_file_path(home, name, path, sizeof(path)) != 0)
        return -1;
    if (backmux_mkdir_p_mode(dir, 0700) != 0) return -1;
    int fd = backmux_open_unique_temp(dir, name, 0600, tmp, sizeof(tmp));
    if (fd < 0) return -1;
    bool ok = backmux_write_all(fd, content, len) == 0 && fsync(fd) == 0;
    if (close(fd) != 0) ok = false;
    if (ok && rename(tmp, path) == 0) return 0;
    int saved = errno;
    unlink(tmp);
    errno = saved;
    return -1;
}

int backmux_network_remove(const char *home, const char *name) {
    if (!backmux_network_name_valid(name) || backmux_network_name_is_builtin(name)) {
        errno = EINVAL;
        return -1;
    }
    char path[BACKMUX_PATH_MAX];
    if (backmux_network_file_path(home, name, path, sizeof(path)) != 0) return -1;
    return unlink(path);
}
