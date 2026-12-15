#pragma once
struct config_setting {
    const char *name;
    int (*parse)(int argc, char **argv, char *out, size_t n, FILE *diagnostics);
    const char *unset_note;
};
extern const char backmux_config_usage[];
const struct config_setting *backmux_config_setting(const char *name);
