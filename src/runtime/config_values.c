#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/runtime.h"
#include "backmux/console.h"
#include "backmux/recording.h"
#include "config_values.h"
#include "backmux_weather.h"
#include <math.h>

/* User defaults are validated before store/settings.c writes them. */

const char backmux_config_usage[] =
    "usage: backmux config get <setting>\n"
    "       backmux config set <setting> <value>\n"
    "       backmux config unset <setting>\n"
    "settings: detach-size COLS ROWS, chat-name NAME, agents NAME...,\n"
    "          slide on|off, autokey on|off, agent-features on|off,\n"
    "          default-agent ID|profile:NAME, default-policy NAME, editor CMD,\n"
    "          start shell|interface,\n"
    "          wizard done|skipped, export-crt on|off, export-dest DIR,\n"
    "          export-speed N, export-font-size fit|8..128,\n"
    "          export-autoplay on|off, export-loop on|off,\n"
    "          export-controls 0..127, fx on|off, fx-speed 20..500,\n"
    "          fx-attach on|off, fx-detach on|off,\n"
    "          fx-tui on|off, fx-weather on|off, fx-flow zone|pane|porous,\n"
    "          fx-rain bands|report|drizzle|light|moderate|heavy|torrent,\n"
    "          fx-drain manual|overflow|open|soil, fx-life on|off,\n"
    "          fx-location auto|off|CITY|ZIP|LAT,LON, fx-bg #RRGGBB,\n"
    "          record-compositor on|off, prefix-key <key>, todo-key <char>,\n"
    "          confirm-end on|off, actions-popup on|off, help-layout wide|tall\n";

/* The words after the setting's name -> the one-line form that is saved. */


static int parse_size_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    static const char shape[] = "a size is COLS ROWS in character cells (for example 120 40)";
    int cols = 0, rows = 0;
    char why[160];
    snprintf(why, sizeof(why), "%s", shape);
    /* A value returned by config get can be submitted as one argument. */
    char pair[64], *parts[2];
    if (argc == 1 && strlen(argv[0]) < sizeof(pair) && strchr(argv[0], ' ')) {
        strcpy(pair, argv[0]);
        parts[0] = pair;
        parts[1] = strchr(pair, ' ');
        *parts[1]++ = 0;
        argv = parts;
        argc = 2;
    }
    int used = argc >= 1 && argc <= 2
                   ? backmux_parse_term_size(argv[0], argc > 1 ? argv[1] : NULL, &cols, &rows, why, sizeof(why))
                   : -1;
    if (used > 0 && used != argc) { /* a whole size, then a stray word */
        snprintf(why, sizeof(why), "%s", shape);
        used = -1;
    }
    if (used < 0) {
        fprintf(diagnostics, "backmux: error: %s\n", why);
        return -1;
    }
    snprintf(out, n, "%d %d", cols, rows);
    return 0;
}

/* The person's chat name: the name a new one is given, and setting it
 * renames the one there is at once (backmux_person_chat_rename). */
static int parse_name_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || !backmux_valid_alias(argv[0])) {
        fprintf(diagnostics, "backmux: error: chat-name requires 1-%d letters, digits, underscores, or hyphens. "
                        "The name cannot start with - or be a full Backmux ID.\n", ALIAS_MAX_LEN);
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* Additional harness names for terminal chat discovery. */
static int parse_agents_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    size_t k = 0;
    out[0] = '\0';
    for (int i = 0; i < argc; i++)
        for (const char *p = argv[i]; *p;) {
            while (*p == ' ' || *p == ',') p++;
            size_t l = strcspn(p, " ,");
            if (!l) break;
            for (size_t j = 0; j < l; j++)
                if (!isalnum((unsigned char)p[j]) && p[j] != '-' && p[j] != '_' && p[j] != '.') {
                    fprintf(diagnostics, "backmux: error: agents are program names: letters, digits, - _ and .\n");
                    return -1;
                }
            if (l >= AGENT_NAME_MAX || k + l + 2 > n) {
                fprintf(diagnostics, "backmux: error: agent names are at most %d characters, the list at most %zu bytes\n",
                        AGENT_NAME_MAX - 1, n - 1);
                return -1;
            }
            k += (size_t)snprintf(out + k, n - k, "%s%.*s", k ? " " : "", (int)l, p);
            p += l;
        }
    if (!k) {
        fprintf(diagnostics, "backmux: error: agents needs at least one program name\n");
        return -1;
    }
    return 0;
}

/* on or off: whether the compositor's view slides when it moves (it does
 * unless this is off). */
static int parse_slide_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || (strcmp(argv[0], "on") && strcmp(argv[0], "off"))) {
        fprintf(diagnostics, "backmux: error: slide is on or off\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* on or off: whether backmux connect adds this machine's key (on unless set
 * off; -k adds it even then). */
static int parse_autokey_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || (strcmp(argv[0], "on") && strcmp(argv[0], "off"))) {
        fprintf(diagnostics, "backmux: error: autokey is on or off\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* One of two words, for the settings below that the interface's first-run
 * wizard writes (crates/backmux/src/ui/setup.rs). */
static int parse_one_of(const char *name, const char *a, const char *b, int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || (strcmp(argv[0], a) && strcmp(argv[0], b))) {
        fprintf(diagnostics, "backmux: error: %s is %s or %s\n", name, a, b);
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* Whether the interface shows its agent commands (on unless set off). */
static int parse_agent_features_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("agent-features", "on", "off", argc, argv, out, n, diagnostics);
}

/* What bare backmux opens on a terminal: the shell or the interface. */
static int parse_start_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("start", "shell", "interface", argc, argv, out, n, diagnostics);
}

/* The first-run wizard was saved or declined: the interface stops offering it. */
static int parse_wizard_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("wizard", "done", "skipped", argc, argv, out, n, diagnostics);
}

/* Whether HTML and MP4 exports use the CRT view (on unless set off). */
static int parse_export_crt_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("export-crt", "on", "off", argc, argv, out, n, diagnostics);
}

static int parse_export_dest_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || !argv[0][0] || backmux_has_control_chars(argv[0])) {
        fprintf(diagnostics, "backmux: error: export-dest requires a directory path without control characters\n");
        return -1;
    }
    if (backmux_checked_snprintf(out, n, "%s", argv[0]) != 0) {
        fprintf(diagnostics, "backmux: error: export-dest path is too long\n");
        return -1;
    }
    return 0;
}

static int parse_export_speed_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1) {
        fprintf(diagnostics, "backmux: error: export-speed requires a number (0, or 0.0001..100 with optional -)\n");
        return -1;
    }
    char *end = NULL;
    double v = strtod(argv[0], &end);
    if (!end || end == argv[0] || *end || !backmux_export_speed_valid(v)) {
        fprintf(diagnostics, "backmux: error: export-speed must be 0 or between 0.0001 and 100 (positive or negative)\n");
        return -1;
    }
    backmux_export_speed_format(out, n, v);
    return 0;
}

static int parse_export_font_size_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1) {
        fprintf(diagnostics, "backmux: error: export-font-size must be fit or an integer from 8 to 128\n");
        return -1;
    }
    if (!strcmp(argv[0], "fit") || !strcmp(argv[0], "Fit")) {
        snprintf(out, n, "fit");
        return 0;
    }
    char *end = NULL;
    unsigned long f = strtoul(argv[0], &end, 10);
    if (!end || end == argv[0] || *end || f < 8 || f > 128) {
        fprintf(diagnostics, "backmux: error: export-font-size must be fit or an integer from 8 to 128\n");
        return -1;
    }
    snprintf(out, n, "%lu", f);
    return 0;
}

static int parse_export_autoplay_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("export-autoplay", "on", "off", argc, argv, out, n, diagnostics);
}

static int parse_export_loop_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("export-loop", "on", "off", argc, argv, out, n, diagnostics);
}

static int parse_export_controls_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || !isdigit((unsigned char)argv[0][0])) {
        fprintf(diagnostics, "backmux: error: export-controls must be an integer bitmask from 0 to 127\n");
        return -1;
    }
    char *end = NULL;
    errno = 0;
    unsigned long mask = strtoul(argv[0], &end, 10);
    if (errno || !end || *end || mask > 127) {
        fprintf(diagnostics, "backmux: error: export-controls must be an integer bitmask from 0 to 127\n");
        return -1;
    }
    snprintf(out, n, "%lu", mask);
    return 0;
}

static int parse_fx_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("fx", "on", "off", argc, argv, out, n, diagnostics);
}

static int parse_fx_speed_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    int percent = argc == 1 ? backmux_fx_percent(argv[0], false) : 0;
    if (!percent) {
        fprintf(diagnostics, "backmux: error: fx-speed must be a percentage from %d to %d, slow or fast\n",
                BACKMUX_FX_MIN_PERCENT, BACKMUX_FX_MAX_PERCENT);
        return -1;
    }
    if (!strcmp(argv[0], "fast") || !strcmp(argv[0], "slow")) snprintf(out, n, "%s", argv[0]);
    else snprintf(out, n, "%d", percent);
    return 0;
}

static int parse_fx_attach_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("fx-attach", "on", "off", argc, argv, out, n, diagnostics);
}

static int parse_fx_detach_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("fx-detach", "on", "off", argc, argv, out, n, diagnostics);
}

static int parse_fx_tui_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("fx-tui", "on", "off", argc, argv, out, n, diagnostics);
}

static int parse_location(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc == 1 && bm_weather_location(argv[0], out, n)) return 0;
    fprintf(diagnostics, "backmux: fx-location requires auto, off, a US city, a ZIP code or latitude,longitude\n");
    return -1;
}

static int parse_fx_weather_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("fx-weather", "on", "off", argc, argv, out, n, diagnostics);
}

static int parse_fx_rain_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || bm_rain_index(argv[0]) < 0) {
        fprintf(diagnostics, "backmux: fx-rain requires bands, report, drizzle, light, moderate, heavy or torrent\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

static int parse_fx_flow_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || (strcmp(argv[0], "zone") && strcmp(argv[0], "pane") && strcmp(argv[0], "porous"))) {
        fprintf(diagnostics, "backmux: error: fx-flow is zone, pane or porous\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

static int parse_fx_drain_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || (strcmp(argv[0], "manual") && strcmp(argv[0], "overflow") && strcmp(argv[0], "open") &&
                      strcmp(argv[0], "soil"))) {
        fprintf(diagnostics, "backmux: error: fx-drain is manual, overflow, open or soil\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

static int parse_fx_drain_at_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    char *end = NULL;
    long col = argc == 1 ? strtol(argv[0], &end, 10) : -1;
    if (argc == 1 && !strcmp(argv[0], "auto")) snprintf(out, n, "auto");
    else if (end && end != argv[0] && !*end && col >= 0 && col <= 999) snprintf(out, n, "%ld", col);
    else {
        fprintf(diagnostics, "backmux: error: fx-drain-at is auto or a column from 0 to 999\n");
        return -1;
    }
    return 0;
}

static int parse_fx_life_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_one_of("fx-life", "on", "off", argc, argv, out, n, diagnostics);
}

/* The terminal's background as #RRGGBB, saved as given with the #. */
static int parse_fx_bg_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    const char *v = argc == 1 ? argv[0] : "";
    if (*v == '#') v++;
    if (argc != 1 || strlen(v) != 6 || strspn(v, "0123456789abcdefABCDEF") != 6) {
        fprintf(diagnostics, "backmux: error: fx-bg is a color as #RRGGBB (for example #000000)\n");
        return -1;
    }
    snprintf(out, n, "#%s", v);
    return 0;
}

/* A profile name can also be a registry ID. The prefix selects the profile. */
static int parse_default_agent_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1) {
        fprintf(diagnostics, "backmux: error: default-agent requires a registry ID, profile:NAME or an empty string\n");
        return -1;
    }
    if (argv[0][0] == '\0') {
        out[0] = '\0';
        return 0;
    }
    if (!strncmp(argv[0], "profile:", 8)) {
        const char *name = argv[0] + 8;
        size_t len = strlen(name);
        if (!len || len > 64 || strspn(name, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.") != len) {
            fprintf(diagnostics, "backmux: error: use profile:NAME with 1 to 64 letters, digits, hyphens, underscores or periods\n");
            return -1;
        }
    } else if (!backmux_valid_agent_id(argv[0])) {
        fprintf(diagnostics, "backmux: error: default-agent must match [a-z0-9][a-z0-9-]* (1-64 characters)\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* Default permission policy for backmux interface startup; empty clears it. */
static int parse_default_policy_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1) {
        fprintf(diagnostics, "backmux: error: default-policy requires a policy name (lowercase letters, digits, hyphens, underscores; max 64 chars) or empty string\n");
        return -1;
    }
    if (argv[0][0] == '\0') {
        out[0] = '\0';
        return 0;
    }
    const char *s = argv[0];
    size_t len = strlen(s);
    if (len == 0 || len > 64 || !((s[0] >= 'a' && s[0] <= 'z') || (s[0] >= '0' && s[0] <= '9'))) {
        fprintf(diagnostics, "backmux: error: default-policy must match [a-z0-9][a-z0-9_-]* (1-64 characters)\n");
        return -1;
    }
    for (size_t i = 1; i < len; i++) {
        char c = s[i];
        if (!((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-' || c == '_')) {
            fprintf(diagnostics, "backmux: error: default-policy must match [a-z0-9][a-z0-9_-]* (1-64 characters)\n");
            return -1;
        }
    }
    snprintf(out, n, "%s", s);
    return 0;
}

/* Default external editor command for reviewing ACP file changes; empty clears it. */
static int parse_editor_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc < 1) {
        fprintf(diagnostics, "backmux: error: editor requires a command name or empty string\n");
        return -1;
    }
    if (argc == 1 && argv[0][0] == '\0') {
        out[0] = '\0';
        return 0;
    }
    size_t used = 0;
    for (int i = 0; i < argc; i++) {
        if (!argv[i][0] || backmux_has_control_chars(argv[i])) {
            fprintf(diagnostics, "backmux: error: editor must not contain control characters\n");
            return -1;
        }
        size_t wlen = strlen(argv[i]);
        if (used + (i ? 1 : 0) + wlen >= n || used + (i ? 1 : 0) + wlen > 240) {
            fprintf(diagnostics, "backmux: error: editor command is too long\n");
            return -1;
        }
        if (i) out[used++] = ' ';
        memcpy(out + used, argv[i], wlen);
        used += wlen;
    }
    while (used && out[used - 1] == ' ') used--;
    out[used] = '\0';
    size_t start = strspn(out, " ");
    if (start) memmove(out, out + start, used - start + 1);
    return 0;
}

static int parse_record_compositor_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc == 1 && (!strcmp(argv[0], "fx") || !strcmp(argv[0], "with-fx") || !strcmp(argv[0], "overlay"))) {
        fprintf(diagnostics,
                "backmux: error: whole-compositor capture with ANSI effects overlays is session-only and never saved\n"
                "  (use 'backmux shell --record-compositor-fx' or Ctrl-Space R inside a session)\n");
        return -1;
    }
    return parse_one_of("record-compositor", "on", "off", argc, argv, out, n, diagnostics);
}

int backmux_parse_prefix_key(const char *token, unsigned char *lead_out, char *canon, size_t canon_n, FILE *diagnostics) {
    unsigned char lead = 0;
    bool ok = false;
    size_t len = token ? strlen(token) : 0;
    if (len == 10 && !strncasecmp(token, "ctrl-space", 10)) {
        lead = 0x00;
        ok = true;
    } else if (len == 2 && token[0] == '^') {
        unsigned char c = (unsigned char)token[1];
        if (c >= 'a' && c <= 'z') c = (unsigned char)(c - 'a' + 'A');
        if (c >= '@' && c <= '_') {
            lead = (unsigned char)(c - '@');
            ok = true;
        }
    } else if (len == 6 && !strncasecmp(token, "ctrl-", 5)) {
        unsigned char c = (unsigned char)token[5];
        if (c >= 'a' && c <= 'z') c = (unsigned char)(c - 'a' + 'A');
        if (c >= '@' && c <= '_') {
            lead = (unsigned char)(c - '@');
            ok = true;
        }
    }
    if (!ok) {
        if (diagnostics)
            fprintf(diagnostics, "backmux: error: prefix-key must be ctrl-space, ctrl-a..ctrl-z, ctrl-\\, ctrl-], ctrl-^, or ctrl-_\n");
        return -1;
    }
    if (lead == 0x03 || lead == 0x09 || lead == 0x0a || lead == 0x0d || lead == 0x1b) {
        if (diagnostics)
            fprintf(diagnostics, "backmux: error: prefix-key cannot override Ctrl-C, Tab, Enter, or Escape\n");
        return -1;
    }
    if (lead_out) *lead_out = lead;
    if (canon && canon_n) {
        if (lead == 0x00) snprintf(canon, canon_n, "ctrl-space");
        else if (lead >= 1 && lead <= 26) snprintf(canon, canon_n, "ctrl-%c", (char)('a' + lead - 1));
        else snprintf(canon, canon_n, "ctrl-%c", (char)('\\' + (lead - 0x1c)));
    }
    return 0;
}

static int parse_prefix_key_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1) {
        fprintf(diagnostics, "backmux: error: prefix-key expects one key name (for example ctrl-g or ctrl-a)\n");
        return -1;
    }
    return backmux_parse_prefix_key(argv[0], NULL, out, n, diagnostics);
}

static int parse_todo_key_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    static const char reserved[] = "]/[];\\=?123456789aAbcdefghikmnprRsStvVwxzZ";
    if (argc != 1 || strlen(argv[0]) != 1 || (unsigned char)argv[0][0] < 0x21 || (unsigned char)argv[0][0] > 0x7e) {
        fprintf(diagnostics, "backmux: error: todo-key must be a single printable ASCII character\n");
        return -1;
    }
    if (strchr(reserved, argv[0][0])) {
        fprintf(diagnostics, "backmux: error: '%c' is already bound to another prefix command\n", argv[0][0]);
        return -1;
    }
    snprintf(out, n, "%c", argv[0][0]);
    return 0;
}

static int parse_bar_layout_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || strlen(argv[0]) >= n) {
        fprintf(diagnostics, "backmux: error: bar-layout must be a single layout string (L:...;R:...)\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

static int parse_help_layout_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || (strcmp(argv[0], "wide") && strcmp(argv[0], "tall"))) {
        fprintf(diagnostics, "backmux: error: help-layout is wide or tall\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

static int parse_toggle_value(const char *name, int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || (strcmp(argv[0], "on") && strcmp(argv[0], "off"))) {
        fprintf(diagnostics, "backmux: error: %s is on or off\n", name);
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

static int parse_display_mode_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    if (argc != 1 || (strcmp(argv[0], "auto") && strcmp(argv[0], "1") && strcmp(argv[0], "2") &&
                      strcmp(argv[0], "3") && strcmp(argv[0], "viewport") && strcmp(argv[0], "pin") &&
                      strcmp(argv[0], "behavioral"))) {
        fprintf(diagnostics, "backmux: error: display-mode is auto, 1 (viewport), 2 (pin), or 3 (behavioral)\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

static int parse_confirm_end_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_toggle_value("confirm-end", argc, argv, out, n, diagnostics);
}

static int parse_actions_popup_value(int argc, char **argv, char *out, size_t n, FILE *diagnostics) {
    return parse_toggle_value("actions-popup", argc, argv, out, n, diagnostics);
}

static const struct config_setting settings[] = {
    {"detach-size", parse_size_value,
     "detach-size is unset: detached terminal processes use the invoking terminal's size, or 80 columns by 24 rows without one"},
    {"chat-name", parse_name_value, "chat-name is unset: new chat inboxes receive generated names"},
    {"agents", parse_agents_value, "agents is unset: chat lists only the harnesses backmux knows"},
    {"slide", parse_slide_value, "slide is unset: the view slides when it moves"},
    {"autokey", parse_autokey_value, "autokey is unset: backmux connect adds this machine's key"},
    {"agent-features", parse_agent_features_value, "agent-features is unset: the interface shows its agent commands"},
    {"default-agent", parse_default_agent_value, "default-agent is unset: backmux interface starts idle with no agent"},
    {"default-policy", parse_default_policy_value, "default-policy is unset: backmux interface starts agents with the default policy"},
    {"editor", parse_editor_value, "editor is unset: Edit uses VISUAL, EDITOR, or the first editor found on PATH"},
    {"start", parse_start_value, "start is unset: bare backmux opens the shell"},
    {"wizard", parse_wizard_value, "wizard is unset: backmux interface runs first-run setup (unless agent-features is off)"},
    {"export-crt", parse_export_crt_value, "export-crt is unset: HTML and MP4 exports use the CRT view"},
    {"export-dest", parse_export_dest_value, "export-dest is unset: Save Export starts in the current directory"},
    {"export-speed", parse_export_speed_value, "export-speed is unset: Save Export starts at 1.000x"},
    {"export-font-size", parse_export_font_size_value, "export-font-size is unset. Save Export starts at Fit."},
    {"export-autoplay", parse_export_autoplay_value, "export-autoplay is unset: Save Export starts with autoplay off"},
    {"export-loop", parse_export_loop_value, "export-loop is unset: Save Export starts with loop off"},
    {"export-controls", parse_export_controls_value, "export-controls is unset: all 7 HTML player controls are shown (127)"},
    {"fx", parse_fx_value, "fx is unset: special visual effects are off"},
    {"fx-speed", parse_fx_speed_value, "fx-speed is unset: animation speed is 100%"},
    {"fx-attach", parse_fx_attach_value, "fx-attach is unset: attach effects (crt-on/decrypt) run when fx is on"},
    {"fx-detach", parse_fx_detach_value, "fx-detach is unset: detach effect (crt-off) runs when fx is on"},
    {"fx-tui", parse_fx_tui_value, "fx-tui is unset: burn and melt on full-screen program start/end run when fx is on"},
    {"fx-weather", parse_fx_weather_value, "fx-weather is unset: weather runs when fx is on"},
    {"fx-rain", parse_fx_rain_value, "fx-rain is unset: manual storms vary in intensity (bands)"},
    {"fx-flow", parse_fx_flow_value, "fx-flow is unset: rainwater flows across panes in the zone (zone)"},
    {"fx-drain", parse_fx_drain_value, "fx-drain is unset: water drains manually when DRAIN is opened (manual)"},
    {"fx-drain-at", parse_fx_drain_at_value, "fx-drain-at is unset: DRAIN keeps its place among the bar's buttons (auto)"},
    {"fx-life", parse_fx_life_value, "fx-life is unset: natural wildlife inhabitants appear when conditions fit"},
    {"fx-location", parse_location, "fx-location is unset: Weather estimates the location from the public IP address"},
    {"fx-bg", parse_fx_bg_value, "fx-bg is unset: effects ask the terminal for its background, and take black when it does not answer"},
    {"record-compositor", parse_record_compositor_value, "record-compositor is unset: full-GUI compositor capture (without effects overlay) is off"},
    {"prefix-key", parse_prefix_key_value, "prefix-key is unset: Ctrl-Space is the terminal prefix key"},
    {"todo-key", parse_todo_key_value, "todo-key is unset: Ctrl-Space o opens Backmux Todo"},
    {"bar-layout", parse_bar_layout_value, "bar-layout is unset: bottom bar uses default mux-first layout"},
    {"confirm-end", parse_confirm_end_value, "confirm-end is unset: ending a pane does not ask for confirmation (off)"},
    {"actions-popup", parse_actions_popup_value, "actions-popup is unset: pressing the prefix waits quietly (off)"},
    {"help-layout", parse_help_layout_value, "help-layout is unset: Help window opens wide when both layouts fit (wide)"},
    {"display-mode", parse_display_mode_value, "display-mode is unset: auto (Mode 1 for regular consoles, Mode 3 @ 160x48 for LLM clients)"},
    {"llm-size", parse_size_value, "llm-size is unset: detected LLM clients default to 160 columns by 48 rows"},
};

const struct config_setting *backmux_config_setting(const char *name) {
    if (!strncmp(name, "zone", 4) && name[4] >= '1' && name[4] <= '9' && name[5] == '-') {
        name += 6;
        if (strcmp(name, "slide") && strcmp(name, "fx") && strcmp(name, "fx-speed") &&
            strcmp(name, "fx-weather") && strcmp(name, "fx-flow") && strcmp(name, "fx-drain") && strcmp(name, "fx-drain-at") &&
            strcmp(name, "fx-rain") && strcmp(name, "fx-life") && strcmp(name, "fx-attach") && strcmp(name, "fx-detach") &&
            strcmp(name, "fx-tui")) return NULL;
    }
    for (size_t i = 0; i < sizeof(settings) / sizeof(settings[0]); i++)
        if (!strcmp(settings[i].name, name)) return &settings[i];
    return NULL;
}
