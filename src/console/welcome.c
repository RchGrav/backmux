#include "mux.h"
#include "backmux/console_internal.h"

/* Write on the slave PTY after the fork, before the shell reads input. */
int backmux_prepare_shell(void *ctx) {
    struct backmux_shell_child *child = ctx;
    int rc = backmux_broker_child_clear_masker(child->masker);
    if (rc || !child->welcome) return rc;
    unsigned char keys[8];
    char prefix[16];
    mux_key_label(backmux_console_get_detach_keys(keys, sizeof(keys)) == 2 ? keys[0] : KEY_PREFIX, prefix);
    struct winsize ws;
    if (backmux_term_size(&ws) || ws.ws_col < 24 || ws.ws_row < 7) return 0;
    static const char *const letters[][5] = {
        {"#### ", "#   #", "#### ", "#   #", "#### "},
        {" ### ", "#   #", "#####", "#   #", "#   #"},
        {" ####", "#    ", "#    ", "#    ", " ####"},
        {"#   #", "#  # ", "###  ", "#  # ", "#   #"},
        {"#   #", "## ##", "# # #", "#   #", "#   #"},
        {"#   #", "#   #", "#   #", "#   #", " ### "},
        {"#   #", " # # ", "  #  ", " # # ", "#   #"},
    };
    const int colors[] = {51, 45, 39, 75, 111, 141, 177};
    bool color = !getenv("NO_COLOR");
    if (color && ws.ws_col >= 46 && ws.ws_row >= 16) {
        char line[512];
        for (int r = 0; r < 5; r++) {
            size_t n = 0;
            for (int i = 0; i < 7; i++) {
                n += snprintf(line + n, sizeof(line) - n, " \033[38;5;%dm", colors[i]);
                for (int j = 0; j < 5; j++)
                    n += snprintf(line + n, sizeof(line) - n, "%s", letters[i][r][j] == '#' ? "█" : " ");
            }
            dprintf(STDOUT_FILENO, " %s\033[0m\n", line);
        }
    } else dprintf(STDOUT_FILENO, "  Backmux\n");
    if (ws.ws_col >= 42 && ws.ws_row >= 11) {
        dprintf(STDOUT_FILENO, "\n  Press %s, then a key\n", prefix);
        const char *hints[] = {"Enter  New shell", "r      Record Manager", "/      Launch agent",
                               "c      Chat", "p      Animation speed", "?      Keyboard shortcuts"};
        for (int i = 0; i < 6; i++)
            dprintf(STDOUT_FILENO, "  %s%.5s%s%s\n", color ? "\033[1;36m" : "", hints[i], color ? "\033[0m" : "", hints[i] + 5);
    } else dprintf(STDOUT_FILENO, "  %s ?  Help\n", prefix);
    dprintf(STDOUT_FILENO, "\n");
    return 0;
}
