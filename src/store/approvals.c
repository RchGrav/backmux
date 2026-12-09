#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/approvals.h"

/* store/approvals.c - read/write <store>/approvals/<req_id>.json and read
 * <store>/approvals/<req_id>.decision. Never writes .decision: only the
 * interactive terminal popup in console/mux_approval.c may write .decision. */

bool backmux_approval_valid_id(const char *id) {
    if (!id || !id[0]) return false;
    size_t n = 0;
    for (const char *p = id; *p; p++, n++) {
        if (n >= BACKMUX_APPROVAL_ID_MAX - 1) return false;
        unsigned char c = (unsigned char)*p;
        if (!isalnum(c) && c != '_' && c != '-') return false;
    }
    return n > 0;
}

int backmux_approval_dir(const struct backmux_store *store, char *out, size_t n) {
    if (!store || !store->base[0]) return -1;
    return backmux_checked_snprintf(out, n, "%s/approvals", store->base);
}

int backmux_approval_req_path(const struct backmux_store *store, const char *id, char *out, size_t n) {
    if (!store || !backmux_approval_valid_id(id)) return -1;
    return backmux_checked_snprintf(out, n, "%s/approvals/%s.json", store->base, id);
}

int backmux_approval_dec_path(const struct backmux_store *store, const char *id, char *out, size_t n) {
    if (!store || !backmux_approval_valid_id(id)) return -1;
    return backmux_checked_snprintf(out, n, "%s/approvals/%s.decision", store->base, id);
}

int backmux_approval_url_host(const char *url, char *out, size_t n) {
    if (!url || !out || n < 2) return -1;
    bool is_https = false;
    const char *p = NULL;
    if (!strncmp(url, "https://", 8)) {
        is_https = true;
        p = url + 8;
    } else if (!strncmp(url, "http://", 7)) {
        is_https = false;
        p = url + 7;
    } else {
        return -1;
    }
    const char *auth_end = p + strcspn(p, "/?#");
    /* Refuse empty authority or any `@` userinfo in the authority. */
    if (auth_end == p || memchr(p, '@', (size_t)(auth_end - p)) != NULL) return -1;
    const char *host_start = p;
    const char *host_end = NULL;
    if (*p == '[') {
        const char *rb = memchr(p, ']', (size_t)(auth_end - p));
        if (!rb || rb == p + 1) return -1;
        if (rb + 1 < auth_end && rb[1] != ':') return -1;
        host_end = rb + 1;
    } else {
        const char *colon = memchr(p, ':', (size_t)(auth_end - p));
        host_end = colon ? colon : auth_end;
        if (host_end == host_start) return -1;
    }
    size_t len = (size_t)(host_end - host_start);
    if (len == 0 || len >= n) return -1;
    memcpy(out, host_start, len);
    out[len] = '\0';
    if (!is_https) {
        if (strcasecmp(out, "localhost") != 0 && strcmp(out, "127.0.0.1") != 0 && strcmp(out, "[::1]") != 0) {
            out[0] = '\0';
            return -1;
        }
    }
    return 0;
}

static char *read_small_file(const char *path, size_t max_bytes) {
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return NULL;
    char *buf = malloc(max_bytes + 1);
    if (!buf) {
        close(fd);
        return NULL;
    }
    size_t total = 0;
    while (total < max_bytes) {
        ssize_t r = read(fd, buf + total, max_bytes - total);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) break;
        total += (size_t)r;
    }
    close(fd);
    buf[total] = '\0';
    return buf;
}

int backmux_approval_write_req(const struct backmux_store *store, const struct backmux_approval_req *req) {
    if (!store || !req || !backmux_approval_valid_id(req->id)) return -1;
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX];
    if (backmux_approval_dir(store, dir, sizeof(dir)) != 0 ||
        backmux_mkdir_p_mode(dir, 0700) != 0 ||
        backmux_approval_req_path(store, req->id, path, sizeof(path)) != 0 ||
        backmux_checked_snprintf(tmp, sizeof(tmp), "%s/.%s.tmp.%ld", dir, req->id, (long)getpid()) != 0)
        return -1;

    int fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return -1;
    FILE *f = fdopen(fd, "w");
    if (!f) {
        close(fd);
        (void)unlink(tmp);
        return -1;
    }
    fputs("{\"id\":\"", f);
    backmux_json_escape(f, req->id);
    fputs("\",\"kind\":\"", f);
    backmux_json_escape(f, req->kind[0] ? req->kind : "signin");
    fputs("\",\"to\":\"", f);
    backmux_json_escape(f, req->to);
    fputs("\",\"agent\":\"", f);
    backmux_json_escape(f, req->agent);
    fputs("\",\"machine\":\"", f);
    backmux_json_escape(f, req->machine);
    fputs("\",\"host\":\"", f);
    backmux_json_escape(f, req->host);
    fputs("\",\"url\":\"", f);
    backmux_json_escape(f, req->url);
    fprintf(f, "\",\"created_ms\":%lld}\n", (long long)req->created_ms);
    bool ok = !ferror(f) && fflush(f) == 0 && fsync(fileno(f)) == 0;
    if (fclose(f) != 0) ok = false;
    if (!ok || rename(tmp, path) != 0) {
        (void)unlink(tmp);
        return -1;
    }
    return 0;
}

int backmux_approval_read_req(const struct backmux_store *store, const char *id, struct backmux_approval_req *out) {
    if (!store || !out || !backmux_approval_valid_id(id)) return -1;
    memset(out, 0, sizeof(*out));
    char path[BACKMUX_PATH_MAX];
    if (backmux_approval_req_path(store, id, path, sizeof(path)) != 0) return -1;
    char *doc = read_small_file(path, 16384);
    if (!doc) return -1;
    int rc = 0;
    if (backmux_json_get_str(doc, "id", out->id, sizeof(out->id)) != 0 ||
        strcmp(out->id, id) != 0 ||
        backmux_json_get_str(doc, "kind", out->kind, sizeof(out->kind)) != 0 ||
        backmux_json_get_str(doc, "to", out->to, sizeof(out->to)) != 0 ||
        backmux_json_get_str(doc, "agent", out->agent, sizeof(out->agent)) != 0 ||
        backmux_json_get_str(doc, "machine", out->machine, sizeof(out->machine)) != 0 ||
        backmux_json_get_str(doc, "host", out->host, sizeof(out->host)) != 0 ||
        backmux_json_get_str(doc, "url", out->url, sizeof(out->url)) != 0 ||
        backmux_json_get_i64(doc, "created_ms", &out->created_ms) != 0) {
        rc = -1;
    }
    free(doc);
    return rc;
}

int backmux_approval_read_decision(const struct backmux_store *store, const char *id,
                                   struct backmux_approval_decision *out) {
    if (!store || !out || !backmux_approval_valid_id(id)) return -1;
    memset(out, 0, sizeof(*out));
    char path[BACKMUX_PATH_MAX];
    if (backmux_approval_dec_path(store, id, path, sizeof(path)) != 0) return -1;
    char *doc = read_small_file(path, 4096);
    if (!doc) return -1;
    int rc = 0;
    if (backmux_json_get_str(doc, "decision", out->decision, sizeof(out->decision)) != 0 ||
        (strcmp(out->decision, "allow") != 0 && strcmp(out->decision, "deny") != 0)) {
        rc = -1;
    } else {
        (void)backmux_json_get_str(doc, "by", out->by, sizeof(out->by));
    }
    free(doc);
    return rc;
}

void backmux_approval_cleanup(const struct backmux_store *store, const char *id) {
    if (!store || !backmux_approval_valid_id(id)) return;
    char path[BACKMUX_PATH_MAX];
    if (backmux_approval_req_path(store, id, path, sizeof(path)) == 0) (void)unlink(path);
    if (backmux_approval_dec_path(store, id, path, sizeof(path)) == 0) (void)unlink(path);
}
