#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "indexed_log.h"
#include "manager_recording_log.h"
#include "th_rec.h"

int bm_mgr_copy_log(const struct backmux_store *store, const char *id, FILE *out) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.log", store->log_dir, id) != 0) return -1;
    int indexed = backmux_indexed_log_copy(path, fileno(out));
    if (indexed <= 0) return indexed;
    int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return -1;
    struct stat st;
    unsigned char buf[65536];
    int rc = fstat(fd, &st) == 0 && S_ISREG(st.st_mode) ? 0 : -1;
    for (off_t left = rc == 0 ? st.st_size : 0; left > 0;) {
        ssize_t len = read(fd, buf, (uint64_t)left < sizeof(buf) ? (size_t)left : sizeof(buf));
        if (len < 0 && errno == EINTR) continue;
        if (len <= 0 || fwrite(buf, 1, (size_t)len, out) != (size_t)len) { rc = -1; break; }
        left -= len;
    }
    close(fd);
    return rc;
}

void bm_mgr_record_term_meta(const struct backmux_store *store, const char *id,
                             uint16_t *rows_out, uint16_t *cols_out, bool *is_pty_out) {
    *rows_out = 0; *cols_out = 0; *is_pty_out = true;
    struct backmux_run_record rec;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &rec, path, sizeof(path)) != 0) return;
    if (rec.has_term && rec.term.rows > 0) *rows_out = rec.term.rows;
    else if (rec.recipe.has_size && rec.recipe.size_rows > 0) *rows_out = (uint16_t)rec.recipe.size_rows;
    if (rec.has_term && rec.term.cols > 0) *cols_out = rec.term.cols;
    else if (rec.recipe.has_size && rec.recipe.size_cols > 0) *cols_out = (uint16_t)rec.recipe.size_cols;
    *is_pty_out = rec.has_term || rec.recipe.mode_tty;
    backmux_free_run_record(&rec);
}

static bool scan_mouse_reporting_bytes(const unsigned char *buf, size_t len) {
    /* Scan for DECSET CSI ? <params> h enabling mouse tracking (1000/1002/1003/1006). */
    for (size_t i = 0; i + 4 < len; i++) {
        if (buf[i] != 0x1b || buf[i + 1] != '[' || buf[i + 2] != '?') continue;
        size_t j = i + 3;
        unsigned val = 0;
        bool has_num = false, match = false;
        while (j < len) {
            unsigned char c = buf[j++];
            if (c >= '0' && c <= '9') {
                val = val * 10u + (unsigned)(c - '0');
                has_num = true;
            } else if (c == ';' || c == 'h') {
                if (has_num && (val == 1000 || val == 1002 || val == 1003 || val == 1006)) match = true;
                val = 0;
                has_num = false;
                if (c == 'h') {
                    if (match) return true;
                    break;
                }
            } else {
                break;
            }
        }
    }
    return false;
}

static bool scan_mouse_stream(const unsigned char *data, size_t len, unsigned char carry[32], size_t *carry_len) {
    unsigned char window[BACKMUX_OUTPUT_BLOCK_SIZE + 32];
    size_t off = 0;
    while (off < len) {
        size_t chunk = len - off > BACKMUX_OUTPUT_BLOCK_SIZE ? BACKMUX_OUTPUT_BLOCK_SIZE : len - off;
        if (*carry_len) memcpy(window, carry, *carry_len);
        memcpy(window + *carry_len, data + off, chunk);
        size_t total = *carry_len + chunk;
        if (scan_mouse_reporting_bytes(window, total)) return true;
        *carry_len = total >= 32 ? 32 : total;
        memcpy(carry, window + total - *carry_len, *carry_len);
        off += chunk;
    }
    return false;
}

bool bm_mgr_log_signals_mouse(const struct backmux_store *store, const char *id,
                              uint64_t run_start_ns, uint64_t last_ns) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.log", store->log_dir, id) != 0) return false;
    unsigned char carry[32];
    size_t carry_len = 0;
    struct backmux_indexed_log reader;
    if (backmux_indexed_log_open(&reader, path, 0) == 0) {
        struct stat idx_st;
        bool found = false;
        uint64_t min_ns = run_start_ns > TH_SECOND_NS ? run_start_ns - TH_SECOND_NS : 0;
        if (fstat(reader.index, &idx_st) == 0) {
            off_t total = idx_st.st_size - idx_st.st_size % BACKMUX_OUTPUT_EVENT_SIZE;
            for (off_t pos = 0; pos < total && !found; pos += BACKMUX_OUTPUT_EVENT_SIZE) {
                unsigned char wire[BACKMUX_OUTPUT_EVENT_SIZE];
                struct backmux_output_event ev;
                if (pread(reader.index, wire, sizeof(wire), pos) != (ssize_t)sizeof(wire) ||
                    !backmux_output_event_decode(wire, &ev)) break;
                if (ev.time_ns && last_ns >= run_start_ns && (ev.time_ns < min_ns || ev.time_ns > last_ns)) continue;
                if (ev.compressed) {
                    char decoded[BACKMUX_OUTPUT_BLOCK_SIZE];
                    size_t n = 0;
                    if (backmux_output_read_compressed(reader.log, &ev, decoded, &n) == 0 &&
                        scan_mouse_stream((const unsigned char *)decoded, n, carry, &carry_len))
                        found = true;
                } else {
                    unsigned char raw[BACKMUX_OUTPUT_BLOCK_SIZE];
                    uint64_t left = ev.length, at = ev.offset;
                    while (left > 0 && !found) {
                        size_t want = left > sizeof(raw) ? sizeof(raw) : (size_t)left;
                        ssize_t got = pread(reader.log, raw, want, (off_t)at);
                        if (got <= 0) break;
                        if (scan_mouse_stream(raw, (size_t)got, carry, &carry_len)) found = true;
                        at += (uint64_t)got;
                        left -= (uint64_t)got;
                    }
                }
            }
        }
        backmux_indexed_log_close(&reader);
        return found;
    }
    int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return false;
    struct stat st;
    bool found = false;
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode)) {
        unsigned char raw[16384];
        for (off_t left = st.st_size; left > 0 && !found;) {
            size_t want = (uint64_t)left < sizeof(raw) ? (size_t)left : sizeof(raw);
            ssize_t got = read(fd, raw, want);
            if (got < 0 && errno == EINTR) continue;
            if (got <= 0) break;
            if (scan_mouse_stream(raw, (size_t)got, carry, &carry_len)) found = true;
            left -= got;
        }
    }
    close(fd);
    return found;
}
