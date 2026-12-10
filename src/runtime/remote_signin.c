#include "backmux/core.h"
#include "remote_internal.h"

#include <errno.h>
#include <poll.h>
#include <string.h>
#include <unistd.h>

/* runtime/remote_signin.c - telling a machine that refuses to sign in from
 * one that cannot be reached (docs/ssh-manager.md, part B). A connection
 * that runs in a session of its own has no terminal for ssh to ask for a
 * password on, so transport_start passes ssh -o BatchMode=yes there, and
 * ssh fails at once with its reason instead of waiting. */

bool remote_is_ssh(const char *word) {
    const char *base = word ? strrchr(word, '/') : NULL;
    base = base ? base + 1 : word;
    return base && !strcmp(base, "ssh");
}

const char *remote_signin_reason(const char *said) {
    if (!said) return NULL;
    if (strstr(said, "Permission denied") || strstr(said, "Too many authentication failures"))
        return "it did not accept a key from here, and without a terminal no password can be typed";
    if (strstr(said, "Host key verification failed"))
        return "its host key is not known here yet: connect to it once with ssh to check the key and accept it";
    return NULL;
}

void remote_failure_status(const char *said, char *out, size_t n) {
    const char *reason = remote_signin_reason(said);
    if (reason) snprintf(out, n, "needs sign-in: %s (ssh said: %s)", reason, said);
    else snprintf(out, n, "unreachable: %s", said);
}

bool remote_last_error(int fd, char *line, size_t n) {
    char buf[1024];
    size_t used = 0;
    line[0] = '\0';
    if (fd < 0) return false;
    int64_t until = backmux_monotonic_ms() + 1000;
    while (used < sizeof(buf) - 1) {
        ssize_t r = read(fd, buf + used, sizeof(buf) - 1 - used);
        if (r > 0) {
            used += (size_t)r;
        } else if (r == 0) {
            break;
        } else if (errno == EAGAIN) { /* ssh writes its reason as it exits */
            int64_t left = until - backmux_monotonic_ms();
            if (left <= 0) break;
            struct pollfd p = {.fd = fd, .events = POLLIN};
            int ready = poll(&p, 1, (int)left);
            if (ready == 0 || (ready < 0 && errno != EINTR)) break;
        } else if (errno != EINTR) {
            break;
        }
    }
    buf[used] = '\0';
    char *last = NULL;
    for (char *s = strtok(buf, "\r\n"); s; s = strtok(NULL, "\r\n"))
        if (*s) last = s;
    if (!last) return false;
    snprintf(line, n, "%s", last);
    return true;
}
