/* Compositor-only borderless floating window (`struct float_win` / `BM_FLOAT_RATIO`, non-modal):
 *   Row 0: `float_draw_title` header bar (`Ratio`, `◈/◇` Pin, `−` Shelve, `×` Close).
 *   Rows 1–3: stacked `1s`, `1m`, `Tot` 2-decimal `fluitty/pty` ratio + exact byte counts.
 *   Row 4: 12-char Zero-Center Bipolar Rate-of-Change Delta Gauge centered on the bottom row
 *          (no box border, ±48 sub-cell 2^block octave differential velocity meter at 60fps). */
#include "play_ratio.h"
#include "backmux/app.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include <ctype.h>
#include <dirent.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

struct bm_ratio_overlay_sample {
    uint64_t sec_flt;
    uint64_t sec_pty;
    uint64_t min_flt;
    uint64_t min_pty;
    uint64_t tot_flt;
    uint64_t tot_pty;
    uint16_t sec_ratio_pct;
    uint16_t min_ratio_pct;
    uint16_t tot_ratio_pct;
    int16_t gauge_subcells;
    uint32_t has_diff16;
    uint32_t pad;
};

extern uint64_t bm_blood_ratio_overlay_new(void);
extern void bm_blood_ratio_overlay_free(uint64_t h);
extern void bm_blood_ratio_overlay_reset(uint64_t h);
extern int32_t bm_blood_ratio_overlay_ingest_chunk(uint64_t h, uint32_t idx, const uint8_t *buf, size_t len);
extern int32_t bm_blood_ratio_overlay_set_diff16(uint64_t h, bool has_file, const uint8_t *buf, size_t len);
extern int32_t bm_blood_ratio_overlay_sample(uint64_t h, uint64_t rel_ns, uint64_t total_ns,
                                             struct bm_ratio_overlay_sample *out);

static const struct comp_style ST_BODY = {0, 252, 236};
static const struct comp_style ST_LABEL = {0, 244, 236};
static const struct comp_style ST_GOOD = {BACKMUX_ATTR_BOLD, 114, 236};
static const struct comp_style ST_EVEN = {BACKMUX_ATTR_BOLD, 252, 236};
static const struct comp_style ST_BAD = {BACKMUX_ATTR_BOLD, 203, 236};

static void default_upper_right(int view_row, int view_col, int view_cols, bool has_scrollbar,
                                int *x_out, int *y_out) {
    int usable = view_cols - (has_scrollbar ? 1 : 0);
    int x = view_col + usable - PLAY_RATIO_W;
    if (x < view_col) x = view_col;
    *x_out = x;
    *y_out = view_row;
}

void play_ratio_init(struct play_ratio *pr, struct float_win *fw,
                     int view_row, int view_col, int body_rows, int view_cols, bool has_scrollbar) {
    memset(pr, 0, sizeof(*pr));
    pr->visible = true;
    if (fw && fw->mgr) {
        int x = 0, y = 0;
        default_upper_right(view_row, view_col, view_cols, has_scrollbar, &x, &y);
        (void)body_rows;
        float_open(fw, x, y, PLAY_RATIO_W, PLAY_RATIO_H);
        bm_float_set_pinned(fw->mgr, fw->bm_id, true);
    }
}

void play_ratio_close(struct play_ratio *pr, struct float_win *fw) {
    if (fw && fw->mgr) float_close(fw);
    if (!pr) return;
    if (pr->handle) bm_blood_ratio_overlay_free(pr->handle);
    free(pr->chunk_sizes);
    memset(pr, 0, sizeof(*pr));
}

void play_ratio_toggle(struct play_ratio *pr, struct float_win *fw,
                       int view_row, int view_col, int body_rows, int view_cols, bool has_scrollbar) {
    if (!pr) return;
    (void)body_rows;
    if (fw && fw->mgr) {
        if (fw->open) {
            float_close(fw);
            pr->visible = false;
        } else {
            int x = 0, y = 0;
            default_upper_right(view_row, view_col, view_cols, has_scrollbar, &x, &y);
            float_open(fw, x, y, PLAY_RATIO_W, PLAY_RATIO_H);
            bm_float_set_pinned(fw->mgr, fw->bm_id, true);
            pr->visible = true;
        }
        return;
    }
    pr->visible = !pr->visible;
    pr->dragging = false;
}

static bool is_hex16(const char *s, uint64_t *ns_out) {
    if (strlen(s) != 16) return false;
    for (int i = 0; i < 16; i++)
        if (!isxdigit((unsigned char)s[i])) return false;
    char *end = NULL;
    unsigned long long v = strtoull(s, &end, 16);
    if (!end || *end != '\0') return false;
    *ns_out = (uint64_t)v;
    return true;
}

static bool resolve_run_dir(const char *pinot_path, uint64_t origin_ns, char *out, size_t cap) {
    if (!pinot_path || !*pinot_path) return false;
    struct stat st;
    if (stat(pinot_path, &st) != 0 || !S_ISDIR(st.st_mode)) return false;
    if (origin_ns) {
        char exact[1024];
        if (backmux_checked_snprintf(exact, sizeof(exact), "%s/%016llx",
                                     pinot_path, (unsigned long long)origin_ns) == 0 &&
            stat(exact, &st) == 0 && S_ISDIR(st.st_mode))
            return backmux_checked_snprintf(out, cap, "%s", exact) == 0;
    }
    DIR *d = opendir(pinot_path);
    if (!d) return false;
    bool saw_launch = false, have_best = false;
    uint64_t best_ns = 0;
    char best_name[32] = "";
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL) {
        uint64_t ns = 0;
        if (!is_hex16(ent->d_name, &ns)) continue;
        char sub[1024];
        if (backmux_checked_snprintf(sub, sizeof(sub), "%s/%s", pinot_path, ent->d_name) != 0) continue;
        if (stat(sub, &st) != 0 || !S_ISDIR(st.st_mode)) continue;
        saw_launch = true;
        if ((!origin_ns || ns <= origin_ns) && (!have_best || ns > best_ns)) {
            have_best = true;
            best_ns = ns;
            snprintf(best_name, sizeof(best_name), "%s", ent->d_name);
        }
    }
    closedir(d);
    if (have_best)
        return backmux_checked_snprintf(out, cap, "%s/%s", pinot_path, best_name) == 0;
    if (saw_launch) return false;
    return backmux_checked_snprintf(out, cap, "%s", pinot_path) == 0;
}

static uint8_t *slurp_file(const char *path, size_t expected, size_t *len_out) {
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return NULL;
    size_t cap = expected > 0 ? expected + 64 : 4096;
    uint8_t *buf = malloc(cap);
    if (!buf) { close(fd); return NULL; }
    size_t got = 0;
    for (;;) {
        if (got == cap) {
            size_t next = cap * 2;
            uint8_t *nb = realloc(buf, next);
            if (!nb) { free(buf); close(fd); return NULL; }
            buf = nb;
            cap = next;
        }
        ssize_t n = read(fd, buf + got, cap - got);
        if (n < 0) {
            if (errno == EINTR) continue;
            free(buf);
            close(fd);
            return NULL;
        }
        if (n == 0) break;
        got += (size_t)n;
    }
    close(fd);
    *len_out = got;
    return buf;
}

static bool ensure_chunk_slot(struct play_ratio *pr, uint32_t idx) {
    if ((size_t)idx < pr->chunk_cap) return true;
    size_t next = pr->chunk_cap ? pr->chunk_cap * 2 : 16;
    while (next <= (size_t)idx) next *= 2;
    size_t *arr = realloc(pr->chunk_sizes, next * sizeof(*arr));
    if (!arr) return false;
    memset(arr + pr->chunk_cap, 0, (next - pr->chunk_cap) * sizeof(*arr));
    pr->chunk_sizes = arr;
    pr->chunk_cap = next;
    return true;
}

static bool parse_chunk_filename(const char *name, uint32_t *idx_out) {
    const char *us = strchr(name, '_');
    if (!us || us == name || us[1] == '\0') return false;
    for (const char *p = name; p < us; p++)
        if (!isdigit((unsigned char)*p)) return false;
    for (const char *p = us + 1; *p; p++)
        if (!isxdigit((unsigned char)*p)) return false;
    unsigned long v = strtoul(name, NULL, 10);
    if (v > UINT32_MAX) return false;
    *idx_out = (uint32_t)v;
    return true;
}

void play_ratio_sync(struct play_ratio *pr, const char *pinot_path, uint64_t run_origin_ns) {
    if (!pr) return;
    char dir[sizeof(pr->run_dir)];
    if (!resolve_run_dir(pinot_path, run_origin_ns, dir, sizeof(dir))) return;
    if (!pr->handle) {
        pr->handle = bm_blood_ratio_overlay_new();
        if (!pr->handle) return;
    }
    if (strcmp(pr->run_dir, dir) != 0) {
        snprintf(pr->run_dir, sizeof(pr->run_dir), "%s", dir);
        bm_blood_ratio_overlay_reset(pr->handle);
        if (pr->chunk_sizes) memset(pr->chunk_sizes, 0, pr->chunk_cap * sizeof(*pr->chunk_sizes));
        pr->diff16_size = 0;
        pr->has_diff16 = false;
    }
    DIR *d = opendir(dir);
    if (d) {
        struct dirent *ent;
        while ((ent = readdir(d)) != NULL) {
            uint32_t idx = 0;
            if (!parse_chunk_filename(ent->d_name, &idx) || !ensure_chunk_slot(pr, idx)) continue;
            char cpath[1200];
            if (backmux_checked_snprintf(cpath, sizeof(cpath), "%s/%s", dir, ent->d_name) != 0) continue;
            struct stat st;
            if (stat(cpath, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size < 48) continue;
            size_t sz = (size_t)st.st_size;
            if (pr->chunk_sizes[idx] == sz) continue;
            size_t got = 0;
            uint8_t *buf = slurp_file(cpath, sz, &got);
            if (!buf) continue;
            if (bm_blood_ratio_overlay_ingest_chunk(pr->handle, idx, buf, got) == 0)
                pr->chunk_sizes[idx] = got;
            free(buf);
        }
        closedir(d);
    }
    char dpath[1200];
    if (backmux_checked_snprintf(dpath, sizeof(dpath), "%s.diff16", dir) != 0) return;
    struct stat dst;
    if (stat(dpath, &dst) == 0 && S_ISREG(dst.st_mode)) {
        size_t sz = (size_t)dst.st_size;
        if (!pr->has_diff16 || sz != pr->diff16_size) {
            size_t got = 0;
            uint8_t *buf = slurp_file(dpath, sz, &got);
            if (buf) {
                if (bm_blood_ratio_overlay_set_diff16(pr->handle, true, buf, got) == 0) {
                    pr->diff16_size = got;
                    pr->has_diff16 = true;
                }
                free(buf);
            }
        }
    } else if (pr->has_diff16) {
        (void)bm_blood_ratio_overlay_set_diff16(pr->handle, false, NULL, 0);
        pr->has_diff16 = false;
        pr->diff16_size = 0;
    }
}

static bool standalone_rect(const struct play_ratio *pr, int view_row, int view_col,
                            int body_rows, int view_cols, bool has_scrollbar,
                            int *y_out, int *x_out) {
    if (!pr || !pr->visible || !pr->handle) return false;
    int usable_cols = view_cols - (has_scrollbar ? 1 : 0);
    if (body_rows < PLAY_RATIO_H || usable_cols < PLAY_RATIO_W) return false;
    int min_x = view_col, max_x = view_col + usable_cols - PLAY_RATIO_W;
    int min_y = view_row, max_y = view_row + body_rows - PLAY_RATIO_H;
    int x = pr->placed ? pr->ux : max_x;
    int y = pr->placed ? pr->uy : min_y;
    if (x < min_x) x = min_x;
    if (x > max_x) x = max_x;
    if (y < min_y) y = min_y;
    if (y > max_y) y = max_y;
    *y_out = y;
    *x_out = x;
    return true;
}

bool play_ratio_mouse(struct play_ratio *pr, struct float_win *fw,
                      int b, int scr_row, int scr_col, bool release,
                      int term_rows, int term_cols,
                      int view_row, int view_col, int body_rows, int view_cols, bool has_scrollbar) {
    if (!pr || !pr->handle || (b & 64)) return false;
    if (fw && fw->mgr) {
        if (!fw->open) return false;
        enum float_event ev = float_pointer(fw, b, scr_row, scr_col, release, term_rows, term_cols);
        if (ev == FE_NONE) return false;
        if (ev == FE_CLOSED) pr->visible = false;
        return true;
    }
    int wy = 0, wx = 0;
    if (!standalone_rect(pr, view_row, view_col, body_rows, view_cols, has_scrollbar, &wy, &wx))
        return false;
    if (pr->dragging) {
        int usable_cols = view_cols - (has_scrollbar ? 1 : 0);
        int min_x = view_col, max_x = view_col + usable_cols - PLAY_RATIO_W;
        int min_y = view_row, max_y = view_row + body_rows - PLAY_RATIO_H;
        int nx = scr_col - pr->drag_dx, ny = scr_row - pr->drag_dy;
        pr->ux = nx < min_x ? min_x : nx > max_x ? max_x : nx;
        pr->uy = ny < min_y ? min_y : ny > max_y ? max_y : ny;
        pr->placed = true;
        if (release) pr->dragging = false;
        return true;
    }
    bool inside = scr_row >= wy && scr_row < wy + PLAY_RATIO_H &&
                  scr_col >= wx && scr_col < wx + PLAY_RATIO_W;
    if (!inside) return false;
    if (!release && (b & 35) == 0 && scr_row == wy) {
        if (scr_col >= wx + PLAY_RATIO_W - 3) {
            pr->visible = false;
            return true;
        }
        pr->dragging = true;
        pr->drag_dx = scr_col - wx;
        pr->drag_dy = 0;
    }
    return true;
}

static void fmt_bytes8(uint64_t b, char out[9]) {
    if (b <= 99999999ULL) snprintf(out, 9, "%8llu", (unsigned long long)b);
    else if (b <= 99999999999ULL) snprintf(out, 9, "%7.2fM", (double)b / 1048576.0);
    else snprintf(out, 9, "%7.2fG", (double)b / 1073741824.0);
}

static void draw_stat_row(struct compositor *comp, int row, int col, const char *label,
                          uint16_t pct, uint64_t flt, uint64_t pty, bool has_diff16) {
    comp_fill(comp, row, col, PLAY_RATIO_W, &ST_BODY);
    comp_text(comp, row, col, 4, label, strlen(label), &ST_LABEL);
    char rbuf[8], fbuf[9], pbuf[9], cbuf[24];
    const struct comp_style *rst = &ST_LABEL;
    if (has_diff16) {
        snprintf(rbuf, sizeof(rbuf), "%2u.%02u", (unsigned)(pct / 100u), (unsigned)(pct % 100u));
        rst = pct < 100u ? &ST_GOOD : pct > 100u ? &ST_BAD : &ST_EVEN;
        fmt_bytes8(pty, pbuf);
    } else {
        snprintf(rbuf, sizeof(rbuf), "  n/a");
        snprintf(pbuf, sizeof(pbuf), "      --");
    }
    fmt_bytes8(flt, fbuf);
    snprintf(cbuf, sizeof(cbuf), " %s / %s ", fbuf, pbuf);
    comp_text(comp, row, col + 4, 5, rbuf, strlen(rbuf), rst);
    comp_text(comp, row, col + 9, 21, cbuf, strlen(cbuf), &ST_BODY);
}

static void draw_bipolar_gauge_row(struct compositor *comp, int row, int col, int16_t sub) {
    static const struct comp_style trk_g = {0, 114, 239}, swp_g = {0, 239, 114};
    static const struct comp_style trk_r = {0, 203, 239};
    comp_fill(comp, row, col, PLAY_RATIO_W, &ST_BODY);
    if (sub < -48) sub = -48;
    if (sub > 48) sub = 48;
    int gx = col + (PLAY_RATIO_W - 12) / 2;
    static const char ltag[] = " -64\xc3\x97 ";
    static const char rtag[] = " +64\xc3\x97 ";
    comp_text(comp, row, gx - 6, 6, ltag, strlen(ltag), &ST_GOOD);
    comp_text(comp, row, gx + 12, 6, rtag, strlen(rtag), &ST_BAD);
    int left_mag = sub < 0 ? (int)(-sub) : 0;
    int right_mag = sub > 0 ? (int)sub : 0;
    for (int i = 0; i < 6; i++) {
        int rem = left_mag - (5 - i) * 8;
        if (rem >= 8) comp_put(comp, row, gx + i, 0x2588, &trk_g);
        else if (rem <= 0) comp_put(comp, row, gx + i, ' ', &trk_g);
        else comp_put(comp, row, gx + i, (uint32_t)(0x2590 - (8 - rem)), &swp_g);
    }
    for (int i = 0; i < 6; i++) {
        int rem = right_mag - i * 8;
        if (rem >= 8) comp_put(comp, row, gx + 6 + i, 0x2588, &trk_r);
        else if (rem <= 0) comp_put(comp, row, gx + 6 + i, ' ', &trk_r);
        else comp_put(comp, row, gx + 6 + i, (uint32_t)(0x2590 - rem), &trk_r);
    }
}

void play_ratio_draw(const struct play_ratio *pr, struct float_win *fw,
                     struct compositor *comp, struct comp_want *want,
                     int term_rows, int term_cols,
                     int view_row, int view_col, int body_rows, int view_cols,
                     bool has_scrollbar, uint64_t done_ns, uint64_t total_ns) {
    if (!pr || !pr->handle) return;
    int wy = 0, wx = 0;
    if (fw && fw->mgr) {
        if (!fw->open || float_is_shelved(fw)) return;
        float_fit(fw, PLAY_RATIO_W, PLAY_RATIO_H, term_rows, term_cols);
        if (fw->w < PLAY_RATIO_W || fw->h < PLAY_RATIO_H) return;
        wy = fw->y;
        wx = fw->x;
        float_draw_title(fw, comp, "Ratio", false);
    } else {
        if (!standalone_rect(pr, view_row, view_col, body_rows, view_cols, has_scrollbar, &wy, &wx))
            return;
        const struct comp_style *tst = float_title_style(false);
        comp_fill(comp, wy, wx, PLAY_RATIO_W, tst);
        comp_text(comp, wy, wx + 1, PLAY_RATIO_W - 5, "Ratio", 5, tst);
        comp_put(comp, wy, wx + PLAY_RATIO_W - 2, 0xd7, tst);
    }
    struct bm_ratio_overlay_sample s;
    if (bm_blood_ratio_overlay_sample(pr->handle, done_ns, total_ns, &s) != 0) return;
    bool has_d = s.has_diff16 != 0;
    draw_stat_row(comp, wy + 1, wx, " 1s ", s.sec_ratio_pct, s.sec_flt, s.sec_pty, has_d);
    draw_stat_row(comp, wy + 2, wx, " 1m ", s.min_ratio_pct, s.min_flt, s.min_pty, has_d);
    draw_stat_row(comp, wy + 3, wx, "Tot ", s.tot_ratio_pct, s.tot_flt, s.tot_pty, has_d);
    draw_bipolar_gauge_row(comp, wy + 4, wx, s.gauge_subcells);
    if (want && want->cursor_visible &&
        want->cursor_row >= wy && want->cursor_row < wy + PLAY_RATIO_H &&
        want->cursor_col >= wx && want->cursor_col < wx + PLAY_RATIO_W)
        want->cursor_visible = false;
}
