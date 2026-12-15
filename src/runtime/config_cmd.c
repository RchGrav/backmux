#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/access.h"
#include <math.h>

/* User defaults are validated before store/settings.c writes them. */

static const char config_usage[] =
    "usage: backmux config get <setting>\n"
    "       backmux config set <setting> <value>\n"
    "       backmux config unset <setting>\n"
    "settings: detach-size COLS ROWS, chat-name NAME, agents NAME...,\n"
    "          slide on|off, autokey on|off, agent-features on|off,\n"
    "          default-agent ID, default-policy NAME, editor CMD,\n"
    "          start shell|interface,\n"
    "          wizard done|skipped, export-crt on|off, export-dest DIR,\n"
    "          export-speed N, export-font-size fit|8..128,\n"
    "          export-autoplay on|off, export-loop on|off,\n"
    "          export-controls 0..127, fx on|off, fx-speed 20..500,\n"
    "          fx-attach on|off, fx-detach on|off, fx-kill on|off,\n"
    "          fx-tui on|off, fx-weather on|off, fx-bg #RRGGBB,\n"
    "          record-compositor on|off\n";

/* The words after the setting's name -> the one-line form that is saved. */
typedef int (*setting_parse)(int argc, char **argv, char *out, size_t n);

static int parse_size_value(int argc, char **argv, char *out, size_t n) {
    static const char shape[] = "a size is COLS ROWS in character cells (for example 120 40)";
    int cols = 0, rows = 0;
    char why[160];
    snprintf(why, sizeof(why), "%s", shape);
    int used = argc >= 1 && argc <= 2
                   ? backmux_parse_term_size(argv[0], argc > 1 ? argv[1] : NULL, &cols, &rows, why, sizeof(why))
                   : -1;
    if (used > 0 && used != argc) { /* a whole size, then a stray word */
        snprintf(why, sizeof(why), "%s", shape);
        used = -1;
    }
    if (used < 0) {
        fprintf(stderr, "backmux: error: %s\n", why);
        return -1;
    }
    snprintf(out, n, "%d %d", cols, rows);
    return 0;
}

/* The person's chat name: the name a new one is given, and setting it
 * renames the one there is at once (backmux_person_chat_rename). */
static int parse_name_value(int argc, char **argv, char *out, size_t n) {
    if (argc != 1 || !backmux_valid_alias(argv[0])) {
        fprintf(stderr, "backmux: error: chat-name requires 1-%d letters, digits, underscores, or hyphens. "
                        "The name cannot start with - or be a full Backmux ID.\n", ALIAS_MAX_LEN);
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* Program names that are agent harnesses besides the ones backmux knows
 * (claude, codex, ...): chat lists processes that run them. --agent adds
 * to this list; set replaces it. */
static int parse_agents_value(int argc, char **argv, char *out, size_t n) {
    size_t k = 0;
    out[0] = '\0';
    for (int i = 0; i < argc; i++)
        for (const char *p = argv[i]; *p;) {
            while (*p == ' ' || *p == ',') p++;
            size_t l = strcspn(p, " ,");
            if (!l) break;
            for (size_t j = 0; j < l; j++)
                if (!isalnum((unsigned char)p[j]) && p[j] != '-' && p[j] != '_' && p[j] != '.') {
                    fprintf(stderr, "backmux: error: agents are program names: letters, digits, - _ and .\n");
                    return -1;
                }
            if (l >= AGENT_NAME_MAX || k + l + 2 > n) {
                fprintf(stderr, "backmux: error: agent names are at most %d characters, the list 1000\n",
                        AGENT_NAME_MAX - 1);
                return -1;
            }
            k += (size_t)snprintf(out + k, n - k, "%s%.*s", k ? " " : "", (int)l, p);
            p += l;
        }
    if (!k) {
        fprintf(stderr, "backmux: error: agents needs at least one program name\n");
        return -1;
    }
    return 0;
}

/* on or off: whether the compositor's view slides when it moves (it does
 * unless this is off). */
static int parse_slide_value(int argc, char **argv, char *out, size_t n) {
    if (argc != 1 || (strcmp(argv[0], "on") && strcmp(argv[0], "off"))) {
        fprintf(stderr, "backmux: error: slide is on or off\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* on or off: whether backmux connect adds this machine's key (on unless set
 * off; -k adds it even then). */
static int parse_autokey_value(int argc, char **argv, char *out, size_t n) {
    if (argc != 1 || (strcmp(argv[0], "on") && strcmp(argv[0], "off"))) {
        fprintf(stderr, "backmux: error: autokey is on or off\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* One of two words, for the settings below that the interface's first-run
 * wizard writes (crates/backmux-core/src/ui/setup.rs). */
static int parse_one_of(const char *name, const char *a, const char *b, int argc, char **argv, char *out, size_t n) {
    if (argc != 1 || (strcmp(argv[0], a) && strcmp(argv[0], b))) {
        fprintf(stderr, "backmux: error: %s is %s or %s\n", name, a, b);
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* Whether the interface shows its agent commands (on unless set off). */
static int parse_agent_features_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("agent-features", "on", "off", argc, argv, out, n);
}

/* What bare backmux opens on a terminal: the shell or the interface. */
static int parse_start_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("start", "shell", "interface", argc, argv, out, n);
}

/* The first-run wizard was saved or declined: the interface stops offering it. */
static int parse_wizard_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("wizard", "done", "skipped", argc, argv, out, n);
}

/* Whether HTML and MP4 exports use the CRT view (on unless set off). */
static int parse_export_crt_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("export-crt", "on", "off", argc, argv, out, n);
}

static int parse_export_dest_value(int argc, char **argv, char *out, size_t n) {
    if (argc != 1 || !argv[0][0] || backmux_has_control_chars(argv[0])) {
        fprintf(stderr, "backmux: error: export-dest requires a directory path without control characters\n");
        return -1;
    }
    if (backmux_checked_snprintf(out, n, "%s", argv[0]) != 0) {
        fprintf(stderr, "backmux: error: export-dest path is too long\n");
        return -1;
    }
    return 0;
}

static int parse_export_speed_value(int argc, char **argv, char *out, size_t n) {
    if (argc != 1) {
        fprintf(stderr, "backmux: error: export-speed requires a number (0, or 0.001..1000 with optional -)\n");
        return -1;
    }
    char *end = NULL;
    double v = strtod(argv[0], &end);
    double mag = fabs(v);
    if (!end || end == argv[0] || *end || !isfinite(v) || mag > 1000.0 || (v != 0.0 && mag < 0.001)) {
        fprintf(stderr, "backmux: error: export-speed must be 0 or between 0.001 and 1000 (positive or negative)\n");
        return -1;
    }
    snprintf(out, n, "%.3f", v);
    return 0;
}

static int parse_export_font_size_value(int argc, char **argv, char *out, size_t n) {
    if (argc != 1) {
        fprintf(stderr, "backmux: error: export-font-size must be fit or an integer from 8 to 128\n");
        return -1;
    }
    if (!strcmp(argv[0], "fit") || !strcmp(argv[0], "Fit")) {
        snprintf(out, n, "fit");
        return 0;
    }
    char *end = NULL;
    unsigned long f = strtoul(argv[0], &end, 10);
    if (!end || end == argv[0] || *end || f < 8 || f > 128) {
        fprintf(stderr, "backmux: error: export-font-size must be fit or an integer from 8 to 128\n");
        return -1;
    }
    snprintf(out, n, "%lu", f);
    return 0;
}

static int parse_export_autoplay_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("export-autoplay", "on", "off", argc, argv, out, n);
}

static int parse_export_loop_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("export-loop", "on", "off", argc, argv, out, n);
}

static int parse_export_controls_value(int argc, char **argv, char *out, size_t n) {
    if (argc != 1 || !isdigit((unsigned char)argv[0][0])) {
        fprintf(stderr, "backmux: error: export-controls must be an integer bitmask from 0 to 127\n");
        return -1;
    }
    char *end = NULL;
    errno = 0;
    unsigned long mask = strtoul(argv[0], &end, 10);
    if (errno || !end || *end || mask > 127) {
        fprintf(stderr, "backmux: error: export-controls must be an integer bitmask from 0 to 127\n");
        return -1;
    }
    snprintf(out, n, "%lu", mask);
    return 0;
}

static int parse_fx_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("fx", "on", "off", argc, argv, out, n);
}

static int parse_fx_speed_value(int argc, char **argv, char *out, size_t n) {
    int percent = argc == 1 ? backmux_fx_percent(argv[0], false) : 0;
    if (!percent) {
        fprintf(stderr, "backmux: error: fx-speed must be a percentage from %d to %d, slow or fast\n",
                BACKMUX_FX_MIN_PERCENT, BACKMUX_FX_MAX_PERCENT);
        return -1;
    }
    if (!strcmp(argv[0], "fast") || !strcmp(argv[0], "slow")) snprintf(out, n, "%s", argv[0]);
    else snprintf(out, n, "%d", percent);
    return 0;
}

static int parse_fx_attach_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("fx-attach", "on", "off", argc, argv, out, n);
}

static int parse_fx_detach_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("fx-detach", "on", "off", argc, argv, out, n);
}

static int parse_fx_kill_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("fx-kill", "on", "off", argc, argv, out, n);
}

static int parse_fx_tui_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("fx-tui", "on", "off", argc, argv, out, n);
}

static int parse_fx_weather_value(int argc, char **argv, char *out, size_t n) {
    return parse_one_of("fx-weather", "on", "off", argc, argv, out, n);
}

/* The terminal's background as #RRGGBB, saved as given with the #. */
static int parse_fx_bg_value(int argc, char **argv, char *out, size_t n) {
    const char *v = argc == 1 ? argv[0] : "";
    if (*v == '#') v++;
    if (argc != 1 || strlen(v) != 6 || strspn(v, "0123456789abcdefABCDEF") != 6) {
        fprintf(stderr, "backmux: error: fx-bg is a color as #RRGGBB (for example #000000)\n");
        return -1;
    }
    snprintf(out, n, "#%s", v);
    return 0;
}

/* Default ACP registry agent ID for backmux interface startup; empty clears it. */
static int parse_default_agent_value(int argc, char **argv, char *out, size_t n) {
    if (argc != 1) {
        fprintf(stderr, "backmux: error: default-agent requires a registry ID (lowercase letters, digits, hyphens; max 64 chars) or empty string\n");
        return -1;
    }
    if (argv[0][0] == '\0') {
        out[0] = '\0';
        return 0;
    }
    if (!backmux_valid_agent_id(argv[0])) {
        fprintf(stderr, "backmux: error: default-agent must match [a-z0-9][a-z0-9-]* (1-64 characters)\n");
        return -1;
    }
    snprintf(out, n, "%s", argv[0]);
    return 0;
}

/* Default permission policy for backmux interface startup; empty clears it. */
static int parse_default_policy_value(int argc, char **argv, char *out, size_t n) {
    if (argc != 1) {
        fprintf(stderr, "backmux: error: default-policy requires a policy name (lowercase letters, digits, hyphens, underscores; max 64 chars) or empty string\n");
        return -1;
    }
    if (argv[0][0] == '\0') {
        out[0] = '\0';
        return 0;
    }
    const char *s = argv[0];
    size_t len = strlen(s);
    if (len == 0 || len > 64 || !((s[0] >= 'a' && s[0] <= 'z') || (s[0] >= '0' && s[0] <= '9'))) {
        fprintf(stderr, "backmux: error: default-policy must match [a-z0-9][a-z0-9_-]* (1-64 characters)\n");
        return -1;
    }
    for (size_t i = 1; i < len; i++) {
        char c = s[i];
        if (!((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-' || c == '_')) {
            fprintf(stderr, "backmux: error: default-policy must match [a-z0-9][a-z0-9_-]* (1-64 characters)\n");
            return -1;
        }
    }
    snprintf(out, n, "%s", s);
    return 0;
}

/* Default external editor command for reviewing ACP file changes; empty clears it. */
static int parse_editor_value(int argc, char **argv, char *out, size_t n) {
    if (argc < 1) {
        fprintf(stderr, "backmux: error: editor requires a command name or empty string\n");
        return -1;
    }
    if (argc == 1 && argv[0][0] == '\0') {
        out[0] = '\0';
        return 0;
    }
    size_t used = 0;
    for (int i = 0; i < argc; i++) {
        if (!argv[i][0] || backmux_has_control_chars(argv[i])) {
            fprintf(stderr, "backmux: error: editor must not contain control characters\n");
            return -1;
        }
        size_t wlen = strlen(argv[i]);
        if (used + (i ? 1 : 0) + wlen >= n || used + (i ? 1 : 0) + wlen > 240) {
            fprintf(stderr, "backmux: error: editor command is too long\n");
            return -1;
        }
        if (i) out[used++] = ' ';
        memcpy(out + used, argv[i], wlen);
        used += wlen;
    }
    out[used] = '\0';
    return 0;
}

static int parse_record_compositor_value(int argc, char **argv, char *out, size_t n) {
    if (argc == 1 && (!strcmp(argv[0], "fx") || !strcmp(argv[0], "with-fx") || !strcmp(argv[0], "overlay"))) {
        fprintf(stderr, "backmux: error: whole-compositor capture with ANSI effects overlays is session-only and never saved\n"
                        "  (use 'backmux shell --record-compositor-fx' or Ctrl-Space R inside a session)\n");
        return -1;
    }
    return parse_one_of("record-compositor", "on", "off", argc, argv, out, n);
}

static const struct setting {
    const char *name;
    setting_parse parse;
    const char *unset_note;
} settings[] = {
    {"detach-size", parse_size_value,
     "detach-size is unset: detached terminal processes use the invoking terminal's size, or 80 columns by 24 rows without one"},
    {"chat-name", parse_name_value, "chat-name is unset: new chat inboxes receive generated names"},
    {"agents", parse_agents_value, "agents is unset: chat lists only the harnesses backmux knows"},
    {"slide", parse_slide_value, "slide is unset: the view slides when it moves"},
    {"autokey", parse_autokey_value, "autokey is unset: backmux connect adds this machine's key"},
    {"agent-features", parse_agent_features_value, "agent-features is unset: the interface shows its agent commands"},
    {"default-agent", parse_default_agent_value, "default-agent is unset: backmux interface starts idle with no agent"},
    {"default-policy", parse_default_policy_value, "default-policy is unset: backmux interface shows the access screen before starting"},
    {"editor", parse_editor_value, "editor is unset: Edit uses VISUAL, EDITOR, or the first editor found on PATH"},
    {"start", parse_start_value, "start is unset: bare backmux opens the shell"},
    {"wizard", parse_wizard_value, "wizard is unset: backmux interface runs first-run setup (unless agent-features is off)"},
    {"export-crt", parse_export_crt_value, "export-crt is unset: HTML and MP4 exports use the CRT view"},
    {"export-dest", parse_export_dest_value, "export-dest is unset: Save Export starts in the current directory"},
    {"export-speed", parse_export_speed_value, "export-speed is unset: Save Export starts at 1.000x"},
    {"export-font-size", parse_export_font_size_value, "export-font-size is unset: Save Export starts at 32 (CLI starts at 14)"},
    {"export-autoplay", parse_export_autoplay_value, "export-autoplay is unset: Save Export starts with autoplay off"},
    {"export-loop", parse_export_loop_value, "export-loop is unset: Save Export starts with loop off"},
    {"export-controls", parse_export_controls_value, "export-controls is unset: all 7 HTML player controls are shown (127)"},
    {"fx", parse_fx_value, "fx is unset: special visual effects are off"},
    {"fx-speed", parse_fx_speed_value, "fx-speed is unset: animation speed is 100%"},
    {"fx-attach", parse_fx_attach_value, "fx-attach is unset: attach effects (crt-on/decrypt) run when fx is on"},
    {"fx-detach", parse_fx_detach_value, "fx-detach is unset: detach effect (crt-off) runs when fx is on"},
    {"fx-kill", parse_fx_kill_value, "fx-kill is unset: kill effect (vortex) runs when fx is on"},
    {"fx-tui", parse_fx_tui_value, "fx-tui is unset: burn and melt on full-screen program start/end run when fx is on"},
    {"fx-weather", parse_fx_weather_value, "fx-weather is unset: load-driven storm and post-storm ripple run when fx is on"},
    {"fx-bg", parse_fx_bg_value, "fx-bg is unset: effects ask the terminal for its background, and take black when it does not answer"},
    {"record-compositor", parse_record_compositor_value, "record-compositor is unset: full-GUI compositor capture (without effects overlay) is off"},
};

static const struct setting *find_setting(const char *name) {
    for (size_t i = 0; i < sizeof(settings) / sizeof(settings[0]); i++)
        if (!strcmp(settings[i].name, name)) return &settings[i];
    fprintf(stderr, "backmux: error: unknown setting '%s'\n%s", name, config_usage);
    return NULL;
}

/* Whose settings: the person at the keyboard - under sudo the invoking user
 * (read only: see backmux_cmd_config_action), using the unified HOME rule. */
static const char *settings_home(const struct backmux_invocation *inv, char buf[BACKMUX_PATH_MAX]) {
    return backmux_resolve_home(inv, buf, BACKMUX_PATH_MAX) == 0 ? buf : NULL;
}

int backmux_saved_detach_size(const struct backmux_invocation *inv, int *cols, int *rows) {
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = settings_home(inv, home_buf);
    char value[64], why[160];
    if (!home || !*home) return 1;
    int rc = backmux_settings_get(home, "detach-size", value, sizeof(value));
    if (rc == 1) return 1;
    char *second = rc == 0 ? strchr(value, ' ') : NULL;
    if (second) *second++ = '\0';
    if (rc != 0 || backmux_parse_term_size(value, second, cols, rows, why, sizeof(why)) != (second ? 2 : 1)) {
        /* A saved value that no longer reads as a size (a hand edit) is not
         * guessed at: nothing starts until it is set again or cleared. */
        fprintf(stderr, "backmux: error: the saved detach-size cannot be used%s%s\n"
                        "  set it again:  backmux config set detach-size COLS ROWS\n"
                        "  or clear it:   backmux config unset detach-size\n",
                rc != 0 ? ": " : "", rc != 0 ? strerror(errno) : "");
        return -1;
    }
    return 0;
}

int backmux_cmd_config_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc,
                           char **argv) {
    for (int i = 0; i < argc; i++)
        if (!strcmp(argv[i], "-h") || !strcmp(argv[i], "--help")) return BACKMUX_RC_SHOW_HELP;
    if (argc < 2) {
        fputs(config_usage, stderr);
        return 1;
    }
    const char *verb = argv[0];
    bool get = !strcmp(verb, "get"), set = !strcmp(verb, "set"), unset = !strcmp(verb, "unset");
    if ((!get && !set && !unset) || ((get || unset) && argc != 2) || (set && argc < 3)) {
        fputs(config_usage, stderr);
        return 1;
    }
    const struct setting *s = find_setting(argv[1]);
    if (!s) return 1;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = settings_home(inv, home_buf);
    if (!home || !*home) {
        fprintf(stderr, "backmux: error: HOME is not a valid absolute path\n");
        return 3;
    }
    char value[BACKMUX_PATH_MAX];
    if (get) {
        int rc = backmux_settings_get(home, s->name, value, sizeof(value));
        if (rc < 0) {
            fprintf(stderr, "backmux: error: cannot read settings: %s\n", strerror(errno));
            return 3;
        }
        if (rc == 1) {
            backmux_sig_note(inv, "backmux: %s\n", s->unset_note);
            return 1;
        }
        if (!strcmp(s->name, "fx-speed")) {
            if (!strcmp(value, "medium")) strcpy(value, "slow");
            int percent = backmux_fx_percent(value, true);
            if (percent && isdigit((unsigned char)value[0])) snprintf(value, sizeof(value), "%d", percent);
        }
        if (!strcmp(s->name, "export-controls")) {
            char *end = NULL;
            errno = 0;
            unsigned long mask = isdigit((unsigned char)value[0]) ? strtoul(value, &end, 10) : 128;
            if (errno || !end || *end || mask > 127) {
                fprintf(stderr, "backmux: error: saved export-controls '%s' is invalid (expected 0..127)\n", value);
                return 3;
            }
        }
        printf("%s\n", value);
        return 0;
    }
    if (set && s->parse(argc - 2, argv + 2, value, sizeof(value)) != 0) return 1;
    /* Under sudo, config reads the invoking user's settings but does not
     * write them as root. */
    if (inv && inv->euid_root && inv->have_sudo_user) {
        fprintf(stderr, "backmux: error: settings belong to %s; run backmux config %s without sudo to change them\n",
                inv->invoking_user, verb);
        return 2;
    }
    char was[ALIAS_MAX_LEN + 1] = "";
    int renamed = 1;
    if (set && !strcmp(s->name, "chat-name") && user_store && user_store->base[0]) {
        renamed = backmux_person_chat_rename(user_store, value, was, sizeof(was));
        if (renamed < 0 && errno == EEXIST) {
            fprintf(stderr, "backmux: error: %s is already the name of a process or another chat name\n", value);
            return BACKMUX_EXIT_NAME_TAKEN;
        }
        if (renamed < 0) {
            fprintf(stderr, "backmux: error: cannot rename your chat name: %s\n", strerror(errno));
            return 3;
        }
    }
    bool clearing = !set || value[0] == '\0';
    if (backmux_settings_put(home, s->name, clearing ? NULL : value) != 0) {
        fprintf(stderr, "backmux: error: cannot save settings: %s\n", strerror(errno));
        return 3;
    }
    if (set && !clearing && user_store && user_store->base[0] &&
        (!strcmp(s->name, "wizard") || (!strcmp(s->name, "agent-features") && !strcmp(value, "off")) ||
         (!strcmp(s->name, "default-agent") && strcmp(value, "none") != 0))) {
        backmux_console_tell_setup_done(user_store);
    }
    if (renamed == 0 && strcmp(was, value) != 0)
        backmux_sig_note(inv, "Renamed your chat name from %s to %s. Messages to %s still arrive until Backmux restarts.\n",
                         was, value, was);
    else if (!clearing) backmux_sig_note(inv, "Updated %s to %s.\n", s->name, value);
    else backmux_sig_note(inv, "Reset %s to its default.\n", s->name);
    return 0;
}
