#pragma once
#ifndef BACKMUX_NETWORK_H
#define BACKMUX_NETWORK_H

#include <stdbool.h>
#include <stddef.h>

/* Compiled-in default network allow list (gen/default_allow.c from
 * data/sandbox/default-allow.txt). Each entry ends in '\n'; NULL-terminated. */
extern const char *const backmux_default_allow_lines[];

#define BACKMUX_NET_NAME_MAX 64
#define BACKMUX_NET_HOST_MAX 253

struct backmux_net_rule {
    char *host;    /* normalized lowercase host, wildcard (*.domain.tld), or IP literal */
    char *section; /* section name without brackets, or "" when unsectioned */
    char *source;  /* origin label ("built-in default", "allow.d/<file>", "networks/<name>.txt") */
};

struct backmux_net_list {
    struct backmux_net_rule *rules;
    size_t count;
    size_t cap;
};

void backmux_net_list_free(struct backmux_net_list *list);

/* Network name validation: [a-z0-9][a-z0-9_-]*, 1..64 chars. */
bool backmux_network_name_valid(const char *name);
/* True for built-in networks: "none", "host", "default". */
bool backmux_network_name_is_builtin(const char *name);

/* Host rule validation: exact hostname, IPv4/IPv6 literal, or wildcard
 * "*.domain.tld" with at least two labels after "*.". Rejects whitespace,
 * control chars, schemes, paths, ports, '@', empty labels, bare '*', '*.*'. */
bool backmux_network_host_valid(const char *host);

/* Case-insensitive host match against list. "*.example.com" matches any
 * subdomain ("a.example.com", "a.b.example.com") and never "example.com"
 * itself or "badexample.com". */
bool backmux_network_host_allowed(const struct backmux_net_list *list, const char *host);

/* Config-relative paths (resolving symlinks via backmux_settings_path):
 *   networks_dir:      <config>/networks
 *   allow_d_dir:       <config>/policies/allow.d
 *   network_file_path: <config>/networks/<name>.txt */
int backmux_networks_dir(const char *home, char *out, size_t n);
int backmux_allow_d_dir(const char *home, char *out, size_t n);
int backmux_network_file_path(const char *home, const char *name, char *out, size_t n);

/* Parse allow-list text (or NULL-terminated line array) and append rules to out.
 * Returns 0 on success, -1 on syntax/validation error (reason in err if non-NULL). */
int backmux_network_parse_text(const char *text, const char *source, struct backmux_net_list *out, char *err,
                               size_t err_n);
int backmux_network_parse_lines(const char *const *lines, const char *source, struct backmux_net_list *out, char *err,
                                size_t err_n);

/* Load a named network ("none", "host", "default", or user-defined).
 * For "default", loads built-in lines followed by .txt files in allow.d/ in sorted order.
 * Returns 0 on success, -1 on error (ENOENT if user network does not exist). */
int backmux_network_load(const char *home, const char *name, struct backmux_net_list *out, char *err, size_t err_n);

/* Like backmux_network_load, removing rules belonging to any section listed in
 * exclude_sections[0..exclude_count]. */
int backmux_network_load_filtered(const char *home, const char *name, const char *const *exclude_sections,
                                  size_t exclude_count, struct backmux_net_list *out, char *err, size_t err_n);

/* List sorted user-defined network names from ~/.config/backmux/networks/<name>.txt.
 * Caller frees each string and the array via backmux_network_names_free. */
int backmux_network_list_user(const char *home, char ***names_out, size_t *count_out);
void backmux_network_names_free(char **names, size_t count);

/* Atomically write ~/.config/backmux/networks/<name>.txt (mode 0600, dir 0700).
 * Refuses invalid or built-in names (EINVAL). */
int backmux_network_write_atomic(const char *home, const char *name, const char *content, size_t len);

/* Remove ~/.config/backmux/networks/<name>.txt.
 * Refuses invalid or built-in names (EINVAL); returns -1 with ENOENT if missing. */
int backmux_network_remove(const char *home, const char *name);

#endif /* BACKMUX_NETWORK_H */
