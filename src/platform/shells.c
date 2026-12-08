/* platform/shells.c - the shells a launch record's Shell setting offers
 * (backmux set NAME shell=SHELL, the Record Manager's edit form): those
 * /etc/shells lists that exist, one per program name, then PowerShell
 * (pwsh) when it is on PATH. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/platform.h"

static const char *base_name(const char *path) {
    const char *b = strrchr(path, '/');
    return b ? b + 1 : path;
}

int backmux_shells_list(char (*out)[BACKMUX_PATH_MAX], int max) {
    int n = 0;
    FILE *f = fopen("/etc/shells", "re");
    char line[BACKMUX_PATH_MAX];
    while (f && n < max && fgets(line, sizeof(line), f)) {
        line[strcspn(line, " \t\r\n#")] = '\0';
        if (line[0] != '/' || access(line, X_OK) != 0) continue;
        bool seen = false; /* /bin/bash and /usr/bin/bash: one bash */
        for (int i = 0; i < n && !seen; i++) seen = !strcmp(base_name(out[i]), base_name(line));
        if (!seen) snprintf(out[n++], BACKMUX_PATH_MAX, "%s", line);
    }
    if (f) fclose(f);
    char pwsh[BACKMUX_PATH_MAX];
    bool listed = false;
    for (int i = 0; i < n && !listed; i++) listed = !strcmp(base_name(out[i]), "pwsh");
    if (!listed && n < max && backmux_find_binary_path("pwsh", pwsh, sizeof(pwsh)) == 0) snprintf(out[n++], BACKMUX_PATH_MAX, "%s", pwsh);
    return n;
}

int backmux_shell_resolve(const char *value, char *out, size_t n) {
    char list[32][BACKMUX_PATH_MAX];
    if (!value || !*value) {
        errno = EINVAL;
        return -1;
    }
    if (!strcmp(value, "on")) { /* the login shell */
        const char *login = getenv("SHELL");
        value = login && login[0] == '/' && access(login, X_OK) == 0 ? login : "/bin/sh";
    }
    if (!strchr(value, '/')) {
        int count = backmux_shells_list(list, 32);
        for (int i = 0; i < count; i++)
            if (!strcmp(base_name(list[i]), value)) return snprintf(out, n, "%s", list[i]) < (int)n ? 0 : -1;
    }
    return backmux_find_binary_path(value, out, n);
}
