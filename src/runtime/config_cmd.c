#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/access.h"
#include "backmux/app.h"
#include "config_values.h"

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

struct config_change {
    struct bm_config_result result;
    char value[BACKMUX_CONFIG_VALUE_MAX], previous[ALIAS_MAX_LEN + 1];
    FILE *diagnostics;
    bm_record_admit admit;
    void *context;
};

static int read_setting(struct config_change *c, const char *home, const char *name, bool quiet) {
    char *value = c->value;
    int rc = backmux_settings_get(home, name, value, sizeof(c->value));
    if (rc < 0) {
        fprintf(c->diagnostics, "backmux: error: cannot read settings: %s\n", strerror(errno));
        c->result.error = "read_failed";
        return 3;
    }
    if (rc == 1) {
        if (!quiet) fprintf(c->diagnostics, "backmux: %s\n", c->result.when_unset);
        c->result.error = "unset";
        return 1;
    }
    if (!strcmp(name, "fx-speed")) {
        if (!strcmp(value, "medium")) strcpy(value, "slow");
        int percent = backmux_fx_percent(value, true);
        if (percent && isdigit((unsigned char)value[0])) snprintf(value, sizeof(c->value), "%d", percent);
    }
    if (!strcmp(name, "export-controls")) {
        char *end = NULL;
        errno = 0;
        unsigned long mask = isdigit((unsigned char)value[0]) ? strtoul(value, &end, 10) : 128;
        if (errno || !end || *end || mask > 127) {
            fprintf(c->diagnostics, "backmux: error: saved export-controls '%s' is invalid (expected 0..127)\n", value);
            c->result.error = "invalid_saved_value";
            return 3;
        }
    }
    if (!strcmp(name, "prefix-key")) {
        unsigned char lead = 0;
        if (backmux_parse_prefix_key(value, &lead, value, sizeof(c->value), NULL) != 0) {
            fprintf(c->diagnostics, "backmux: error: saved prefix-key '%s' is invalid\n", value);
            c->result.error = "invalid_saved_value";
            return 3;
        }
    }
    c->result.value = value;
    return 0;
}

void backmux_apply_saved_prefix_key(const struct backmux_invocation *inv) {
    char home_buf[BACKMUX_PATH_MAX], value[32];
    const char *home = settings_home(inv, home_buf);
    if (!home || !*home) return;
    if (backmux_settings_get(home, "prefix-key", value, sizeof(value)) != 0) return;
    unsigned char lead = 0;
    if (backmux_parse_prefix_key(value, &lead, NULL, 0, NULL) != 0) return;
    unsigned char keys[2] = {lead, BACKMUX_DETACH_KEY_DEFAULT};
    (void)backmux_console_set_detach_keys(keys, 2);
}

static int apply_setting(struct config_change *c, const struct backmux_invocation *inv,
                         const struct backmux_store *store, enum bm_config_action action,
                         const char *name, int argc, char **argv) {
    const struct config_setting *s = backmux_config_setting(name);
    FILE *err = c->diagnostics;
    if (!s) {
        fprintf(err, "backmux: error: unknown setting '%s'\n%s", name, backmux_config_usage);
        c->result.error = "unknown_setting";
        return 1;
    }
    c->result.when_unset = s->unset_note;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = settings_home(inv, home_buf);
    if (!home || !*home) {
        fprintf(err, "backmux: error: HOME is not a valid absolute path\n");
        c->result.error = "invalid_home";
        return 3;
    }
    if (action == BM_CONFIG_GET) return read_setting(c, home, name, inv->quiet);
    bool set = action == BM_CONFIG_SET;
    char *value = c->value;
    if (set && s->parse(argc, argv, value, sizeof(c->value), err) != 0) {
        c->result.error = "invalid_value";
        return 1;
    }
    if (inv->euid_root && inv->have_sudo_user) {
        fprintf(err, "backmux: error: settings belong to %s; run backmux config %s without sudo to change them\n",
                inv->invoking_user, set ? "set" : "unset");
        c->result.error = "access_denied";
        return 2;
    }
    if (c->admit && !c->admit(c->context)) {
        c->result.error = "cancelled";
        return 10;
    }
    bool active = store && store->base[0];
    if (set && !strcmp(name, "chat-name") && active) {
        int renamed = backmux_person_chat_rename(store, value, c->previous, sizeof(c->previous));
        if (renamed < 0 && errno == EEXIST) {
            fprintf(err, "backmux: error: %s is already the name of a process or another chat name\n", value);
            c->result.error = "name_taken";
            return BACKMUX_EXIT_NAME_TAKEN;
        }
        if (renamed < 0) {
            fprintf(err, "backmux: error: cannot rename your chat name: %s\n", strerror(errno));
            c->result.error = "rename_failed";
            return 3;
        }
        if (renamed == 0 && strcmp(c->previous, value)) c->result.renamed_from = c->previous;
    }
    bool clearing = !set || !*value;
    if (backmux_settings_update(home, name, clearing ? NULL : value, &c->result.changed) != 0) {
        fprintf(err, "backmux: error: cannot save settings: %s\n", strerror(errno));
        if (c->result.renamed_from)
            fprintf(err, "The active chat name changed to %s. Retry saving the setting.\n", value);
        c->result.error = "write_failed";
        return 3;
    }
    if (!clearing) c->result.value = value;
    if (!clearing && active &&
        (!strcmp(name, "wizard") || (!strcmp(name, "agent-features") && !strcmp(value, "off")) ||
         (!strcmp(name, "default-agent") && strcmp(value, "none"))))
        backmux_console_tell_setup_done(store);
    if (inv->quiet) return 0;
    if (c->result.renamed_from)
        fprintf(err, "Renamed your chat name from %s to %s. Messages to %s still arrive until Backmux restarts.\n",
                c->previous, value, c->previous);
    else if (!clearing) fprintf(err, "Updated %s to %s.\n", name, value);
    else fprintf(err, "Reset %s to its default.\n", name);
    return 0;
}

int backmux_cmd_config_action(const struct backmux_invocation *inv, const struct backmux_store *store,
                              int argc, char **argv) {
    for (int i = 0; i < argc; i++)
        if (!strcmp(argv[i], "-h") || !strcmp(argv[i], "--help")) return BACKMUX_RC_SHOW_HELP;
    enum bm_config_action action;
    if (argc == 2 && !strcmp(argv[0], "get")) action = BM_CONFIG_GET;
    else if (argc >= 3 && !strcmp(argv[0], "set")) action = BM_CONFIG_SET;
    else if (argc == 2 && !strcmp(argv[0], "unset")) action = BM_CONFIG_UNSET;
    else {
        fputs(backmux_config_usage, stderr);
        return 1;
    }
    struct config_change c = {.diagnostics = stderr};
    int rc = apply_setting(&c, inv, store, action, argv[1], argc - 2, argv + 2);
    if (!rc && action == BM_CONFIG_GET) printf("%s\n", c.value);
    return rc;
}

int bm_config_apply(enum bm_config_action action, const char *name, const char *value,
                    bm_record_admit admit, bm_config_emit emit, void *context) {
    struct backmux_invocation inv;
    struct backmux_store store = {0};
    if (backmux_detect_invocation(&inv, false) || backmux_init_personal_store(&inv, &store)) return 3;
    char *message = NULL;
    size_t length = 0;
    FILE *stream = open_memstream(&message, &length);
    if (!stream) return 3;
    struct config_change c = {.diagnostics = stream, .admit = admit, .context = context};
    char *arg = (char *)value;
    int rc = apply_setting(&c, &inv, &store, action, name, value != NULL, &arg);
    fclose(stream);
    emit(context, &c.result, message ? message : "");
    free(message);
    return rc;
}
