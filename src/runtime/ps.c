#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/runtime_internal.h"
#include "list_rows.h"

/* Keep filter operands separate from the native list's exact name selector. */
static bool filter_key(const char *s, size_t n, const char *key) {
    return strlen(key) == n && !memcmp(s, key, n);
}

static int invalid_option(const char *arg) {
    fprintf(stderr, "backmux ps: invalid option or operand '%s'\n", arg);
    return BACKMUX_EXIT_USAGE;
}

int backmux_ps_parse(int argc, char **argv, struct backmux_ps_options *opts) {
    for (int i = 0; i < argc; i++) {
        const char *a = argv[i];
        if (!strcmp(a, "--help") || !strcmp(a, "-h")) return BACKMUX_RC_SHOW_HELP;
        if (!strcmp(a, "--all")) opts->all = true;
        else if (!strcmp(a, "--quiet")) opts->quiet = true;
        else if (!strcmp(a, "--no-trunc")) opts->full = true;
        else if (!strcmp(a, "--format") || !strncmp(a, "--format=", 9)) {
            opts->format = a[8] == '=' ? a + 9 : ++i < argc ? argv[i] : NULL;
            if (!opts->format || !*opts->format) return invalid_option(a);
        } else if (!strcmp(a, "-f") || !strcmp(a, "--filter") || !strncmp(a, "--filter=", 9) || !strncmp(a, "-f=", 3)) {
            const char *eq = strchr(a, '=');
            const char *f = eq ? eq + 1 : ++i < argc ? argv[i] : NULL;
            eq = f ? strchr(f, '=') : NULL;
            if (!eq || !eq[1]) return invalid_option(a);
            size_t len = (size_t)(eq - f);
            if (!filter_key(f, len, "name") && !filter_key(f, len, "id") &&
                !filter_key(f, len, "status") && !filter_key(f, len, "type"))
                return invalid_option(f);
            opts->filters[opts->filter_count++] = f;
        } else if (a[0] == '-' && a[1]) {
            for (const char *c = a + 1; *c; c++) {
                if (*c == 'a') opts->all = true;
                else if (*c == 'q') opts->quiet = true;
                else return invalid_option(a);
            }
        } else if (!opts->name && backmux_valid_alias(a)) opts->name = a;
        else return invalid_option(a);
    }
    return 0;
}

static bool matches(const struct list_row *row, const char *key, size_t len, const char *value) {
    if (filter_key(key, len, "name")) return strstr(row->name, value) != NULL;
    if (filter_key(key, len, "id")) return !strncmp(row->full_id, value, strlen(value));
    if (filter_key(key, len, "type")) return !strcasecmp(row->type, value);
    return !strcasecmp(row->state, value);
}

static bool wanted(const struct list_row *row, const struct backmux_ps_options *opts) {
    for (size_t i = 0; i < opts->filter_count; i++) {
        const char *f = opts->filters[i], *sep = strchr(f, '=');
        size_t len = (size_t)(sep - f);
        bool ok = matches(row, f, len, sep + 1);
        for (size_t j = 0; j < opts->filter_count && !ok; j++) {
            const char *other = opts->filters[j];
            if (!strncmp(other, f, len + 1)) ok = matches(row, f, len, other + len + 1);
        }
        if (!ok) return false;
    }
    return true;
}

enum { ID, TYPE, COMMAND, CREATED, STATUS, PORTS, NAMES, NCOLS };
static const char *const labels[NCOLS] = {"BACKMUX ID", "TYPE", "COMMAND", "CREATED", "STATUS", "PORTS", "NAMES"};
static const char *const fields[NCOLS] = {"ID", "Type", "Command", "Created", "Status", "Ports", "Names"};

static char *full_command(const struct list_row *r) {
    size_t cap = 3;
    for (int i = 0; i < r->argc; i++) {
        size_t len = strlen(r->argv[i]);
        if (cap > SIZE_MAX - 3 || len > (SIZE_MAX - cap - 3) / 4) return NULL;
        cap += 4 * len + 3;
    }
    char *out = malloc(cap);
    if (!out) return NULL;
    if (backmux_format_argv_human(out + 1, cap - 2, r->argc, r->argv) != 0) {
        free(out);
        return NULL;
    }
    size_t end = strlen(out + 1) + 1;
    out[0] = out[end] = '"';
    out[end + 1] = '\0';
    return out;
}

static size_t utf8_floor(const char *s, size_t limit) {
    size_t n = limit;
    while (n > 0 && ((unsigned char)s[n] & 0xC0) == 0x80) n--;
    return n;
}

static size_t utf8_prefix_chars(const char *s, size_t max_chars) {
    size_t i = 0, chars = 0;
    while (s[i] && chars < max_chars) {
        unsigned char c = (unsigned char)s[i];
        size_t step = (c < 0x80) ? 1 : ((c & 0xE0) == 0xC0) ? 2 : ((c & 0xF0) == 0xE0) ? 3 : 4;
        for (size_t k = 1; k < step; k++) {
            if (!s[i + k]) return i;
        }
        i += step;
        chars++;
    }
    return i;
}

static void values(const struct list_row *r, bool full, const char *out[NCOLS], char *command, size_t cap,
                   const char *expanded) {
    out[ID] = full ? r->full_id : r->id;
    out[TYPE] = r->type[0] ? r->type : "Unknown";
    if (r->redacted) snprintf(command, cap, "hidden");
    else if (full) snprintf(command, cap, "\"%s\"", r->cmd);
    else {
        size_t cut = utf8_prefix_chars(r->cmd, 30);
        if (r->cmd[cut] == '\0') snprintf(command, cap, "\"%s\"", r->cmd);
        else snprintf(command, cap, "\"%.*s...\"", (int)cut, r->cmd);
    }
    out[COMMAND] = expanded ? expanded : command;
    out[CREATED] = r->created;
    out[STATUS] = r->status;
    out[PORTS] = r->ports;
    out[NAMES] = r->name;
}

static int format_row(FILE *out, const char *format, const char *const cols[NCOLS]) {
    if (!strcmp(format, "json") || !strcmp(format, "{{json .}}")) {
        if (out) {
            fputc('{', out);
            for (int i = 0; i < NCOLS; i++) {
                fprintf(out, "%s\"%s\":\"", i ? "," : "", fields[i]);
                backmux_json_escape(out, cols[i]);
                fputc('"', out);
            }
            fputc('}', out);
        }
        return 0;
    }
    const char *p = format;
    while (*p) {
        if (!strncmp(p, "{{", 2)) {
            const char *end = strstr(p += 2, "}}");
            if (!end) return -1;
            const char *stop = end;
            while (p < stop && *p == ' ') p++;
            while (stop > p && stop[-1] == ' ') stop--;
            if (p == stop || *p++ != '.') return -1;
            int field;
            for (field = 0; field < NCOLS; field++)
                if (filter_key(p, (size_t)(stop - p), fields[field])) break;
            if (field == NCOLS && filter_key(p, (size_t)(stop - p), "RunningFor")) field = CREATED;
            if (field == NCOLS) return -1;
            if (out) fputs(cols[field], out);
            p = end + 2;
        } else {
            int c = (unsigned char)*p++;
            if (c == '\\' && (*p == 't' || *p == 'n')) c = *p++ == 't' ? '\t' : '\n';
            if (out) fputc(c, out);
        }
    }
    return 0;
}

static size_t env_columns(void) {
    const char *s = getenv("COLUMNS");
    if (!s || !*s) return 0;
    char *end = NULL;
    unsigned long v = strtoul(s, &end, 10);
    return (end && !*end && v >= 40 && v <= 4096) ? (size_t)v : 0;
}

static void print_cell(const char *s, size_t width, bool pad_right) {
    size_t len = strlen(s);
    if (len > width && width >= 4) {
        bool quoted = len >= 2 && s[0] == '"' && s[len - 1] == '"' && width >= 6;
        if (quoted) {
            size_t cut = utf8_floor(s, width - 4);
            printf("%.*s...\"", (int)cut, s);
            size_t printed = cut + 4;
            while (pad_right && printed++ < width) putchar(' ');
        } else {
            size_t cut = utf8_floor(s, width - 3);
            printf("%.*s...", (int)cut, s);
            size_t printed = cut + 3;
            while (pad_right && printed++ < width) putchar(' ');
        }
    } else {
        size_t cut = len > width ? utf8_floor(s, width) : len;
        printf("%.*s", (int)cut, s);
        size_t printed = cut;
        while (pad_right && printed++ < width) putchar(' ');
    }
}

static void table_row(const char *const cols[NCOLS], const size_t widths[NCOLS], bool bounded) {
    for (int i = 0; i < NCOLS - 1; i++) {
        print_cell(cols[i], widths[i], true);
        fputs("  ", stdout);
    }
    const char *name = cols[NAMES][0] ? cols[NAMES] : "-";
    if (bounded) {
        print_cell(name, widths[NAMES], false);
        putchar('\n');
    } else {
        puts(name);
    }
}

int backmux_ps_output(const struct list_rows *rows, const struct backmux_ps_options *opts) {
    const char *format = opts->format;
    bool headings = format && !strncmp(format, "table ", 6);
    if (headings) format += 6;
    if (format && format_row(NULL, format, labels) != 0) {
        fprintf(stderr, "backmux ps: invalid format '%s'\n", opts->format);
        return BACKMUX_EXIT_USAGE;
    }
    size_t widths[NCOLS];
    for (int c = 0; c < NCOLS; c++) widths[c] = strlen(labels[c]);
    if (!opts->quiet && !format) {
        for (size_t i = 0; i < rows->count; i++) {
            const struct list_row *r = &rows->items[i];
            if (!wanted(r, opts)) continue;
            const char *cols[NCOLS];
            char command[BACKMUX_PATH_MAX + 4];
            char *full = opts->full && r->argc ? full_command(r) : NULL;
            if (opts->full && r->argc && !full) return 3;
            values(r, opts->full, cols, command, sizeof(command), full);
            for (int c = 0; c < NCOLS; c++)
                if (strlen(cols[c]) > widths[c]) widths[c] = strlen(cols[c]);
            free(full);
        }
        size_t max_cols = opts->full ? 0 : env_columns();
        if (max_cols > 0) {
            /* Shrink only COMMAND and NAMES down to 8 cols each; never cut short fixed columns. */
            static const int shrink_order[2] = {COMMAND, NAMES};
            size_t total = (NCOLS - 1) * 2;
            for (int c = 0; c < NCOLS; c++) total += widths[c];
            for (int k = 0; k < 2 && total > max_cols; k++) {
                int c = shrink_order[k];
                if (widths[c] > 8) {
                    size_t cut = total - max_cols;
                    size_t room = widths[c] - 8;
                    size_t take = cut < room ? cut : room;
                    widths[c] -= take;
                    total -= take;
                }
            }
        }
        table_row(labels, widths, max_cols > 0);
    }
    if (!opts->quiet && headings) {
        (void)format_row(stdout, format, labels);
        putchar('\n');
    }
    for (size_t i = 0; i < rows->count; i++) {
        const struct list_row *r = &rows->items[i];
        if (!wanted(r, opts)) continue;
        if (opts->quiet) {
            puts(opts->full ? r->full_id : r->id);
            continue;
        }
        const char *cols[NCOLS];
        char command[BACKMUX_PATH_MAX + 4];
        char *full = opts->full && r->argc ? full_command(r) : NULL;
        if (opts->full && r->argc && !full) return 3;
        values(r, opts->full, cols, command, sizeof(command), full);
        if (format) {
            (void)format_row(stdout, format, cols);
            putchar('\n');
        } else table_row(cols, widths, !opts->full && env_columns() > 0);
        free(full);
    }
    return ferror(stdout) ? 3 : 0;
}
