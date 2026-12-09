#pragma once
#ifndef BACKMUX_APPROVALS_H
#define BACKMUX_APPROVALS_H

#include "backmux/config.h"
#include "backmux/types.h"

/* store/approvals.c - on-disk approval requests under <store>/approvals/.
 *
 * A CLI such as `backmux remote agent-auth` writes <req_id>.json (mode 0600)
 * and notifies terminals over the bus (`approval_open <req_id>`).
 *
 * SECURITY: ONLY a terminal's interactive popup (src/console/mux_approval.c)
 * writes <req_id>.decision (mode 0600, O_CREAT | O_EXCL). This module only
 * reads decisions and cleans up files; never add a CLI or store helper that
 * writes .decision. */

#define BACKMUX_APPROVAL_ID_MAX 64
#define BACKMUX_APPROVAL_URL_MAX 4096
#define BACKMUX_APPROVAL_HOST_MAX 256
#define BACKMUX_APPROVAL_TTL_MS 300000

struct backmux_approval_req {
    char id[BACKMUX_APPROVAL_ID_MAX];
    char kind[32];
    char to[ALIAS_MAX_LEN + 1];
    char agent[64];
    char machine[ALIAS_MAX_LEN + 1];
    char host[BACKMUX_APPROVAL_HOST_MAX];
    char url[BACKMUX_APPROVAL_URL_MAX];
    int64_t created_ms;
};

struct backmux_approval_decision {
    char decision[16]; /* "allow" or "deny" */
    char by[ALIAS_MAX_LEN + 32];
};

bool backmux_approval_valid_id(const char *id);
int backmux_approval_dir(const struct backmux_store *store, char *out, size_t n);
int backmux_approval_req_path(const struct backmux_store *store, const char *id, char *out, size_t n);
int backmux_approval_dec_path(const struct backmux_store *store, const char *id, char *out, size_t n);
int backmux_approval_url_host(const char *url, char *out, size_t n);
int backmux_approval_write_req(const struct backmux_store *store, const struct backmux_approval_req *req);
int backmux_approval_read_req(const struct backmux_store *store, const char *id, struct backmux_approval_req *out);
int backmux_approval_read_decision(const struct backmux_store *store, const char *id,
                                   struct backmux_approval_decision *out);
void backmux_approval_cleanup(const struct backmux_store *store, const char *id);

#endif
