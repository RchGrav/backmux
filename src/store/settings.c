#include "backmux/config.h"
#include "backmux/types.h"
#include "settings_internal.h"
#include "backmux/core.h"

/* Per-user settings: "<home>/.config/backmux/config", one "name value" line per
 * setting. Plain text a person can read and edit; lines this build does not
 * know (comments, a newer backmux's settings) are kept as they are. Rewrites are
 * atomic (temp file + rename), so a reader never sees half a file and a
 * refused value never touches what was saved. */

/* The file's real location. A person's ~/.config, the backmux directory in it,
 * or the file itself may be a symlink (dotfile managers make all three), and
 * $HOME may be reached through one: the deepest part of the path that exists
 * is resolved, and what does not exist yet is created beneath it. */
int backmux_settings_path(const char *home, char *out, size_t n) {
    static const char *const tails[] = {("/.config/" BACKMUX_DIR_NAME "/config"), ("/.config/" BACKMUX_DIR_NAME), "/.config", ""};
    char logical[BACKMUX_PATH_MAX], real[BACKMUX_PATH_MAX];
    if (!home || !*home) {
        errno = EINVAL;
        return -1;
    }
    for (size_t i = 0; i < sizeof(tails) / sizeof(tails[0]); i++) {
        if (backmux_checked_snprintf(logical, sizeof(logical), "%s%s", home, tails[i]) != 0) return -1;
        if (realpath(logical, real)) return backmux_checked_snprintf(out, n, "%s%s", real, tails[0] + strlen(tails[i]));
    }
    return backmux_checked_snprintf(out, n, "%s%s", home, tails[0]);
}

int backmux_layouts_dir(const char *home, char *out, size_t n) {
    char cfg[BACKMUX_PATH_MAX];
    if (backmux_settings_path(home, cfg, sizeof(cfg)) != 0) return -1;
    char *slash = strrchr(cfg, '/');
    if (!slash) return -1;
    *slash = '\0';
    return backmux_checked_snprintf(out, n, "%s/layouts", cfg);
}

/* The line's name, when it is a setting line: [name, name+len). */
static bool line_name(const char *line, const char *end, const char **name, size_t *len) {
    while (line < end && (*line == ' ' || *line == '\t')) line++;
    if (line == end || *line == '#') return false;
    const char *p = line;
    while (p < end && *p != ' ' && *p != '\t') p++;
    *name = line;
    *len = (size_t)(p - line);
    return true;
}

/* 0 with the file's text (free it), 1 when there is no file, -1 on error. */
static int read_settings(const char *path, char **text) {
    *text = NULL;
    if (backmux_read_owned_file_no_symlink(path, text) == 0) return 0;
    return errno == ENOENT || errno == ENOTDIR ? 1 : -1;
}

int backmux_settings_get(const char *home, const char *name, char *value, size_t n) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (backmux_settings_path(home, path, sizeof(path)) != 0) return -1;
    int rc = read_settings(path, &text);
    if (rc != 0) return rc;
    size_t want = strlen(name);
    rc = 1;
    for (const char *line = text; *line;) {
        const char *end = strchr(line, '\n');
        if (!end) end = line + strlen(line);
        const char *nm;
        size_t len;
        if (line_name(line, end, &nm, &len) && len == want && !memcmp(nm, name, want)) {
            const char *v = nm + len, *ve = end;
            while (v < ve && (*v == ' ' || *v == '\t')) v++;
            while (ve > v && (ve[-1] == ' ' || ve[-1] == '\t' || ve[-1] == '\r')) ve--;
            if ((size_t)(ve - v) >= n) {
                free(text);
                errno = ENAMETOOLONG;
                return -1;
            }
            memcpy(value, v, (size_t)(ve - v));
            value[ve - v] = '\0';
            rc = 0; /* the last line for a name wins, as a later edit would */
        }
        line = *end ? end + 1 : end;
    }
    free(text);
    return rc;
}

static int write_settings(const char *path, const char *dir, const char *const *names,
                          const char *const *values, size_t count, bool *changed, const struct settings_edit *edit) {
    char *old = NULL;
    int had = read_settings(path, &old);
    if (had < 0) return -1;
    if (edit && edit->check(old ? old : "", edit->context)) {
        free(old);
        return -1;
    }
    bool any_val = false;
    for (size_t i = 0; i < count; i++)
        if (values[i]) any_val = true;
    if (had == 1 && !any_val) return 0;

    const char *const *output = edit && edit->replacement ? edit->replacement : names;
    size_t cap = (old ? strlen(old) : 0) + 4;
    for (size_t i = 0; i < count; i++)
        cap += strlen(output[i]) + (values[i] ? strlen(values[i]) : 0) + 4;
    char *next = malloc(cap);
    bool *placed = calloc(count, sizeof(*placed));
    if (!next || !placed) {
        free(old);
        free(next);
        free(placed);
        return -1;
    }
    size_t len = 0;
    for (const char *line = old ? old : ""; *line;) {
        const char *end = strchr(line, '\n');
        if (!end) end = line + strlen(line);
        const char *nm;
        size_t nl;
        size_t match = count;
        if (line_name(line, end, &nm, &nl)) {
            for (size_t i = 0; i < count; i++) {
                if (nl == strlen(names[i]) && !memcmp(nm, names[i], nl)) {
                    match = i;
                    break;
                }
            }
        }
        if (match == count) {
            memcpy(next + len, line, (size_t)(end - line));
            len += (size_t)(end - line);
            next[len++] = '\n';
        } else if (values[match] && !placed[match]) {
            len += (size_t)snprintf(next + len, cap - len, "%s %s\n", output[match], values[match]);
            placed[match] = true;
        }
        line = *end ? end + 1 : end;
    }
    for (size_t i = 0; i < count; i++)
        if (values[i] && !placed[i])
            len += (size_t)snprintf(next + len, cap - len, "%s %s\n", output[i], values[i]);
    bool same = old && strlen(old) == len && !memcmp(old, next, len);
    free(old);
    free(placed);
    if (same) {
        free(next);
        return 0;
    }

    int rc = -1;
    if (len == 0) {
        rc = unlink(path) == 0 || errno == ENOENT ? 0 : -1;
        goto out;
    }
    char tmp[BACKMUX_PATH_MAX];
    int fd = backmux_open_unique_temp(dir, "config", 0600, tmp, sizeof(tmp));
    if (fd < 0) goto out;
    /* fsync before the rename, as the store's writes do: a crash must leave
     * the old settings or the new ones, never an empty file. */
    bool ok = backmux_write_all(fd, next, len) == 0 && fsync(fd) == 0;
    if (close(fd) != 0) ok = false;
    if (ok && rename(tmp, path) == 0) rc = 0;
    else {
        int saved = errno;
        unlink(tmp);
        errno = saved;
    }
out:
    free(next);
    *changed = rc == 0;
    return rc;
}

static int update_settings(const char *home, const char *const *names, const char *const *values, size_t count, bool *changed, const struct settings_edit *edit) {
    *changed = false;
    if (count == 0) return 0;
    for (size_t i = 0; i < count; i++) {
        if (!names[i] || !names[i][0] || backmux_has_control_chars(names[i]) ||
            strchr(names[i], ' ') || strchr(names[i], '\t') ||
            (values[i] && backmux_has_control_chars(values[i]))) {
            errno = EINVAL;
            return -1;
        }
    }
    char path[BACKMUX_PATH_MAX], dir[BACKMUX_PATH_MAX];
    if (backmux_settings_path(home, path, sizeof(path)) != 0) return -1;
    char *slash = strrchr(path, '/');
    if (!slash || slash == path || backmux_checked_snprintf(dir, sizeof(dir), "%.*s", (int)(slash - path), path) != 0) {
        errno = EINVAL;
        return -1;
    }
    /* The directory survives replacement of the configuration file. Hold
     * its lock across the read and rename so writers retain unrelated keys. */
    int lock = backmux_store_lock(dir);
    if (lock < 0 && errno == ENOENT) {
        bool creating = false;
        for (size_t i = 0; i < count; i++) if (values[i]) creating = true;
        if (!creating) return 0;
        if (backmux_mkdir_p_mode(dir, 0700)) return -1;
        lock = backmux_store_lock(dir);
    }
    if (lock < 0) return -1;
    int rc = write_settings(path, dir, names, values, count, changed, edit);
    int saved = errno;
    backmux_store_unlock(lock);
    errno = saved;
    return rc;
}

int backmux_settings_put_many(const char *home, const char *const *names, const char *const *values, size_t count) {
    bool changed;
    return update_settings(home, names, values, count, &changed, NULL);
}

int backmux_settings_update(const char *home, const char *name, const char *value, bool *changed) {
    return update_settings(home, &name, &value, 1, changed, NULL);
}

int backmux_settings_put(const char *home, const char *name, const char *value) {
    return backmux_settings_put_many(home, &name, &value, 1);
}

int backmux_settings_edit(const char *home, const char *const *keys, const char *const *values,
                          size_t count, const struct settings_edit *edit) {
    bool changed;
    return update_settings(home, keys, values, count, &changed, edit);
}

int backmux_settings_visit(const char *text, const char *prefix, backmux_setting_fn fn, void *ctx) {
    size_t plen = strlen(prefix);
    int rc = 0;
    for (const char *line = text; *line && rc == 0;) {
        const char *end = strchr(line, '\n');
        if (!end) end = line + strlen(line);
        const char *nm;
        size_t len;
        if (line_name(line, end, &nm, &len) && len > plen && !memcmp(nm, prefix, plen)) {
            char name[256], value[BACKMUX_PATH_MAX];
            const char *v = nm + len, *ve = end;
            while (v < ve && (*v == ' ' || *v == '\t')) v++;
            while (ve > v && (ve[-1] == ' ' || ve[-1] == '\t' || ve[-1] == '\r')) ve--;
            if (len < sizeof(name) && (size_t)(ve - v) < sizeof(value)) {
                memcpy(name, nm, len);
                name[len] = '\0';
                memcpy(value, v, (size_t)(ve - v));
                value[ve - v] = '\0';
                rc = fn(name + plen, value, ctx);
            }
        }
        line = *end ? end + 1 : end;
    }
    return rc;
}

int backmux_settings_each(const char *home, const char *prefix, backmux_setting_fn fn, void *ctx) {
    return backmux_settings_scan(home, prefix, fn, NULL, ctx);
}

int backmux_settings_scan(const char *home, const char *prefix, backmux_setting_fn fn,
                          backmux_setting_fn details, void *ctx) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (backmux_settings_path(home, path, sizeof(path)) != 0) return -1;
    int rc = read_settings(path, &text);
    if (rc != 0) return rc > 0 ? 0 : -1;
    rc = backmux_settings_visit(text, prefix, fn, ctx);
    if (!rc && details) rc = backmux_settings_visit(text, "", details, ctx);
    free(text);
    return rc;
}

int backmux_fx_percent(const char *value, bool saved) {
    if (!strcmp(value, "fast")) return 100;
    if (!strcmp(value, "slow") || (saved && !strcmp(value, "medium"))) return 50;
    if (!*value || strspn(value, "0123456789") != strlen(value)) return 0;
    long percent = strtol(value, NULL, 10);
    if (saved && percent >= 10 && percent < BACKMUX_FX_MIN_PERCENT) return BACKMUX_FX_MIN_PERCENT;
    return percent >= BACKMUX_FX_MIN_PERCENT && percent <= BACKMUX_FX_MAX_PERCENT ? (int)percent : 0;
}

/* Older terminals wrote autoload-Z on every save and load. Those entries
 * cannot establish whether the user requested a default. */
int backmux_autoload_get(const char *home, int zone, char *name, size_t n) {
    char key[24];
    if (zone < 1 || zone > 9) return -1;
    snprintf(key, sizeof(key), "layout-default-%d", zone);
    return backmux_settings_get(home, key, name, n);
}

int backmux_autoload_set(const char *home, const char *name, int zone) {
    char keys[9][24];
    const char *names[9], *values[9];
    size_t count = 0;
    if (zone < 0 || zone > 9 || !backmux_valid_alias(name)) return -1;
    for (int z = 1; z <= 9; z++) {
        char was[256];
        int got = backmux_autoload_get(home, z, was, sizeof(was));
        if (got < 0) return -1;
        bool matches = got == 0 && !strcmp(was, name);
        if (matches == (z == zone)) continue;
        snprintf(keys[count], sizeof(keys[count]), "layout-default-%c", '0' + z);
        names[count] = keys[count];
        values[count++] = z == zone ? name : NULL;
    }
    return count ? backmux_settings_put_many(home, names, values, count) : 0;
}

bool backmux_export_crt_default(const char *home) {
    char value[32];
    if (!home || !*home) return true;
    return !(backmux_settings_get(home, "export-crt", value, sizeof(value)) == 0 && !strcmp(value, "off"));
}

bool backmux_export_speed_valid(double speed) {
    double mag = speed < 0 ? -speed : speed;
    return mag == 0 || (mag >= 0.0001 && mag <= 100);
}

void backmux_export_speed_format(char *out, size_t size, double speed) {
    /* Keep the usual three places for presets, with more precision at low speeds. */
    double mag = speed < 0 ? -speed : speed;
    snprintf(out, size, mag > 0 && mag < 0.1 ? "%.7g" : "%.3f", speed);
}

void backmux_export_prefs_load(const char *home, struct backmux_export_prefs *out) {
    memset(out, 0, sizeof(*out));
    out->speed = 1.0;
    out->font_size = 0; /* Fit */
    out->controls = 0x7fu;
    out->crt = backmux_export_crt_default(home);
    if (!home || !*home) return;
    char val[BACKMUX_PATH_MAX];
    if (backmux_settings_get(home, "export-dest", val, sizeof(val)) == 0 && val[0] && !backmux_has_control_chars(val))
        snprintf(out->dest, sizeof(out->dest), "%s", val);
    if (backmux_settings_get(home, "export-speed", val, sizeof(val)) == 0) {
        char *end = NULL;
        double s = strtod(val, &end);
        double mag = s < 0 ? -s : s;
        /* Older dialogs allowed magnitudes up to 1000. */
        if (end && end != val && !*end && mag <= 1000.0) {
            if (mag > 100) out->speed = s < 0 ? -100 : 100;
            else if (backmux_export_speed_valid(s)) out->speed = s;
        }
    }
    if (backmux_settings_get(home, "export-font-size", val, sizeof(val)) == 0) {
        if (!strcmp(val, "fit") || !strcmp(val, "Fit")) {
            out->font_size = 0;
        } else {
            char *end = NULL;
            unsigned long f = strtoul(val, &end, 10);
            if (end && end != val && !*end && f >= 8 && f <= 128) out->font_size = (uint16_t)f;
        }
    }
    if (backmux_settings_get(home, "export-autoplay", val, sizeof(val)) == 0)
        out->autoplay = !strcmp(val, "on");
    if (backmux_settings_get(home, "export-loop", val, sizeof(val)) == 0)
        out->loop = !strcmp(val, "on");
    if (backmux_settings_get(home, "export-controls", val, sizeof(val)) == 0) {
        char *end = NULL;
        unsigned long mask = strtoul(val, &end, 10);
        if (end && end != val && !*end && mask <= 0x7fu) out->controls = (uint32_t)mask;
    }
}

void backmux_export_prefs_save(const char *home, const struct backmux_export_prefs *prefs, bool save_html_opts) {
    if (!home || !*home || !prefs) return;
    const char *names[7], *values[7];
    char speed_buf[32], font_buf[16], ctrl_buf[16];
    size_t n = 0;
    if (prefs->dest[0] && !backmux_has_control_chars(prefs->dest)) {
        names[n] = "export-dest";
        values[n++] = prefs->dest;
    }
    names[n] = "export-crt";
    values[n++] = prefs->crt ? "on" : "off";
    if (save_html_opts) {
        backmux_export_speed_format(speed_buf, sizeof(speed_buf), prefs->speed);
        names[n] = "export-speed";
        values[n++] = speed_buf;
        if (prefs->font_size == 0) snprintf(font_buf, sizeof(font_buf), "fit");
        else snprintf(font_buf, sizeof(font_buf), "%u", (unsigned)prefs->font_size);
        names[n] = "export-font-size";
        values[n++] = font_buf;
        names[n] = "export-autoplay";
        values[n++] = prefs->autoplay ? "on" : "off";
        names[n] = "export-loop";
        values[n++] = prefs->loop ? "on" : "off";
        snprintf(ctrl_buf, sizeof(ctrl_buf), "%u", (unsigned)(prefs->controls & 0x7fu));
        names[n] = "export-controls";
        values[n++] = ctrl_buf;
    }
    (void)backmux_settings_put_many(home, names, values, n);
}

bool backmux_setup_is_pending(const char *home) {
    if (!home || !*home) return false;
    char val[128] = "";
    if (backmux_settings_get(home, "wizard", val, sizeof(val)) == 0) return false;
    if (backmux_settings_get(home, "default-agent", val, sizeof(val)) == 0 && val[0] && strcmp(val, "none") != 0)
        return false;
    if (backmux_settings_get(home, "agent-features", val, sizeof(val)) == 0 && !strcmp(val, "off")) return false;
    return true;
}

unsigned char backmux_shell_start_cmd(const char *home) {
    return backmux_setup_is_pending(home) ? 0 : 'c';
}

bool backmux_valid_agent_id(const char *s) {
    if (!s || !*s) return false;
    size_t len = 0;
    for (const unsigned char *p = (const unsigned char *)s; *p; p++, len++) {
        if (len >= 64) return false;
        bool alnum = (*p >= 'a' && *p <= 'z') || (*p >= '0' && *p <= '9');
        if (len == 0 ? !alnum : !(alnum || *p == '-')) return false;
    }
    return len > 0;
}
