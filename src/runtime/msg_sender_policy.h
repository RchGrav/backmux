#ifndef BACKMUX_MSG_SENDER_POLICY_H
#define BACKMUX_MSG_SENDER_POLICY_H
#include <stdbool.h>
#include <string.h>

/* A partial ownership scan cannot prove that the only visible pane is the
 * only client. Count endpoints, not panes: one pane can own several sockets. */
static inline bool sender_peers_complete(size_t peers, size_t resolved, bool unknown) {
    return !unknown && peers > 0 && peers == resolved;
}

static inline bool sender_shared_scope(bool ancestor, int verified_panes) {
    return ancestor || verified_panes > 0;
}

static inline const char *sender_basename(const char *path) {
    const char *slash = strrchr(path, '/');
    return slash ? slash + 1 : path;
}

/* Only the shared managed server breaks the ordinary direct-child rule.
 * A CLI, daemon maintenance command, or an argument mentioning codex does not. */
static inline bool sender_shared_daemon_argv(int argc, char *const *argv) {
    if (argc < 4 || !argv) return false;
    int command = 0;
    const char *exe = sender_basename(argv[0]);
    if (!strcmp(exe, "python") || !strcmp(exe, "python3") ||
        !strcmp(exe, "Python") || !strcmp(exe, "node")) command = 1;
    if (strcmp(sender_basename(argv[command]), "codex") ||
        strcmp(argv[command + 1], "app-server")) return false;
    bool managed = false, unix_listener = false;
    for (int i = command + 2; i < argc; i++) {
        if (!strcmp(argv[i], "--managed-daemon")) managed = true;
        if (!strncmp(argv[i], "--listen=unix://", 16)) unix_listener = true;
        if (!strcmp(argv[i], "--listen") && i + 1 < argc &&
            !strncmp(argv[i + 1], "unix://", 7)) unix_listener = true;
    }
    return managed && unix_listener;
}
#endif
