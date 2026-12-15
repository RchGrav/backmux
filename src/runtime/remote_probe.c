#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "remote_internal.h"
#include "remote_builds.h"
#include <limits.h>

/* runtime/remote_probe.c - what a remote machine is, which decides how a
 * process is started there (remote_identify):
 *   installed  backmux is installed there and speaks this protocol
 *   shim       Linux or macOS on a processor this build carries a shim for
 *   ssh        anything else: the process is a plain ssh session here
 * One connection asks; what the machine said (its system, and the protocol
 * of a backmux installed there) is kept in ~/.cache/backmux/remotes/NAME with
 * the command it was asked over, and asked again when that changes. The
 * kind is worked out from it at each launch, so a later build that carries a
 * shim for that system uses it. A launch uses the shim whenever this build
 * carries one for the system, installed or not (start_remote.c); the kind
 * installed matters to a link. */

#define PROBE_MS 30000

static const char probe_script[] =
    "b=$(command -v backmux 2>/dev/null); "
    "if [ -z \"$b\" ] && [ -x \"$HOME/.local/bin/backmux\" ]; then b=\"$HOME/.local/bin/backmux\"; fi; "
    "if [ -n \"$b\" ] && p=$(\"$b\" remote serve --protocol 2>/dev/null); then echo \"BACKMUX-INSTALLED $p\"; fi; "
    "echo \"BACKMUX-SYSTEM $(uname -s 2>/dev/null) $(uname -m 2>/dev/null)\"";

/* ~/.cache/backmux/remotes, under $HOME resolved as the store resolves it
 * (store/layout.c): backmux_mkdir_p_mode refuses a path through a symlink,
 * and $HOME may be reached through one, as /tmp is on macOS. */
static int cache_dir(const char *home, char *out, size_t n) {
    char real[BACKMUX_PATH_MAX];
    return backmux_checked_snprintf(out, n, "%s/.cache/backmux/remotes", realpath(home, real) ? real : home);
}

static int cache_path(const char *home, const char *name, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    return cache_dir(home, dir, sizeof(dir)) == 0 ? backmux_checked_snprintf(out, n, "%s/%s", dir, name) : -1;
}

void remote_forget(const char *home, const char *name) {
    char path[BACKMUX_PATH_MAX];
    if (cache_path(home, name, path, sizeof(path)) == 0) (void)unlink(path);
}

/* The kind, from what the machine said. */
static enum remote_kind kind_of(unsigned protocol, const char *os, const char *arch) {
    if (protocol == REMOTE_PROTOCOL) return REMOTE_KIND_INSTALLED;
    if (os[0] && arch[0] && remote_build_for(os, arch) >= 0) return REMOTE_KIND_SHIM;
    return REMOTE_KIND_SSH;
}

/* The kept answer, when it was given over the machine's command as it is. */
int remote_remembered(const char *home, const struct backmux_remote *m, struct remote_system *out) {
    char path[BACKMUX_PATH_MAX], *text = NULL;
    if (cache_path(home, m->name, path, sizeof(path)) != 0 || backmux_read_owned_file_no_symlink(path, &text) != 0) return -1;
    char command[BACKMUX_PATH_MAX] = "";
    unsigned protocol = 0;
    bool system = false;
    memset(out, 0, sizeof(*out));
    char *next = NULL;
    for (char *line = strtok_r(text, "\n", &next); line; line = strtok_r(NULL, "\n", &next)) {
        if (!strncmp(line, "command ", 8)) snprintf(command, sizeof(command), "%s", line + 8);
        else if (!strncmp(line, "installed ", 10)) (void)sscanf(line + 10, "%u", &protocol);
        else if (!strncmp(line, "system ", 7)) system = sscanf(line + 7, "%15s %15s", out->os, out->arch) == 2;
    }
    free(text);
    if (!system || strcmp(command, m->command) != 0) return -1;
    if (!strcmp(out->os, "-")) out->os[0] = '\0';
    if (!strcmp(out->arch, "-")) out->arch[0] = '\0';
    out->protocol = protocol;
    out->kind = kind_of(protocol, out->os, out->arch);
    return 0;
}

static int probe_timeout_ms(void) {
#ifdef BACKMUX_TESTING
    const char *value = getenv("BACKMUX_TEST_PROBE_MS");
    if (value && *value) {
        char *end;
        long ms = strtol(value, &end, 10);
        if (!*end && ms > 0 && ms < PROBE_MS) return (int)ms;
    }
#endif
    return PROBE_MS;
}

/* Writes path whole or not at all: a temporary file, then a rename. */
bool remote_write_whole(const char *path, const char *text, size_t n) {
    char tmp[BACKMUX_PATH_MAX], dir[BACKMUX_PATH_MAX];
    const char *slash = strrchr(path, '/');
    if (!slash || backmux_checked_snprintf(dir, sizeof(dir), "%.*s", (int)(slash - path), path) != 0) return false;
    int fd = backmux_open_unique_temp(dir, "remote", 0600, tmp, sizeof(tmp));
    if (fd < 0) return false;
    bool ok = backmux_write_all(fd, text, n) == 0;
    ok = close(fd) == 0 && ok;
    if (ok && rename(tmp, path) == 0) return true;
    int saved = errno;
    unlink(tmp);
    errno = saved;
    return false;
}

static void remember(const char *home, const struct backmux_remote *m, const struct remote_system *sys) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], text[BACKMUX_PATH_MAX + 128];
    if (cache_dir(home, dir, sizeof(dir)) != 0 || backmux_mkdir_p_mode(dir, 0700) != 0 || cache_path(home, m->name, path, sizeof(path)) != 0)
        return;
    int n = snprintf(text, sizeof(text), "command %s\ninstalled %u\nsystem %s %s\n", m->command, sys->protocol,
                     sys->os[0] ? sys->os : "-", sys->arch[0] ? sys->arch : "-");
    if (n > 0 && (size_t)n < sizeof(text)) remote_write_whole(path, text, (size_t)n);
}

/* Closing both pipes does not mean the transport exited. Keep the original
 * deadline across the pipe drain and the exit notification. */
static int probe_exit(struct transport *t, int64_t until, int wake_fd, int *status) {
    struct backmux_event_watch watch;
    backmux_event_watch_init(&watch);
    if (wake_fd >= 0 && backmux_event_watch_add_fd(&watch, wake_fd) < 0) {
        backmux_event_watch_close(&watch);
        return EIO;
    }
    bool armed = backmux_event_watch_add_pid(&watch, t->pid);
    int error = 0;
    for (;;) {
        pid_t result = waitpid(t->pid, status, WNOHANG);
        if (result > 0) {
            t->pid = -1;
            break;
        }
        if (result < 0 && errno != EINTR) {
            error = errno;
            if (error == ECHILD) t->pid = -1;
            break;
        }
        int64_t left = until - backmux_monotonic_ms();
        if (left <= 0) {
            error = ETIMEDOUT;
            break;
        }
        if (result < 0) continue;
        /* Older kernels without a process exit event require a status check. */
        if (!armed && left > 100) left = 100;
        int events = backmux_event_watch_wait(&watch, (int)left);
        if (events & BACKMUX_EVENT_FD) {
            error = ECANCELED;
            break;
        }
        if (events & BACKMUX_EVENT_ERROR) {
            error = EIO;
            break;
        }
    }
    backmux_event_watch_close(&watch);
    return error;
}

/* Runs the probe: what it printed on each stream, and how it ended. */
static int ask(char **transport, bool batch, int wake_fd, char *out, size_t on, char *err, size_t en, int *status) {
    struct transport t;
    if (transport_start(&t, transport, probe_script, batch && remote_is_ssh(transport[0])) != 0) return -1;
    close(t.in);
    t.in = -1;
    size_t ol = 0, el = 0;
    out[0] = err[0] = '\0';
    int64_t until = backmux_monotonic_ms() + probe_timeout_ms();
    int error = 0;
    while (t.out >= 0 || t.err >= 0) {
        int64_t left = until - backmux_monotonic_ms();
        struct pollfd p[] = {{.fd = t.out, .events = POLLIN}, {.fd = t.err, .events = POLLIN},
                             {.fd = wake_fd, .events = POLLIN}};
        int ready = left > 0 ? poll(p, 3, (int)left) : 0;
        if (ready < 0 && errno == EINTR) continue;
        if (ready <= 0) {
            error = ready < 0 ? errno : ETIMEDOUT;
            break;
        }
        if (p[2].revents) {
            error = ECANCELED;
            break;
        }
        for (int k = 0; k < 2; k++) {
            if (p[k].fd < 0 || !(p[k].revents & (POLLIN | POLLHUP | POLLERR))) continue;
            char *dst = k ? err : out;
            size_t cap = k ? en : on, *len = k ? &el : &ol;
            char buf[1024];
            ssize_t r = read(p[k].fd, buf, sizeof(buf));
            if (r > 0) {
                size_t take = (size_t)r < cap - 1 - *len ? (size_t)r : cap - 1 - *len;
                memcpy(dst + *len, buf, take);
                dst[*len += take] = '\0';
            } else if (r == 0 || (errno != EAGAIN && errno != EINTR)) {
                close(p[k].fd);
                *(k ? &t.err : &t.out) = -1;
            }
        }
    }
    *status = -1;
    if (!error) error = probe_exit(&t, until, wake_fd, status);
    /* The probe owns this unreaped child. A transport that ignores SIGTERM
     * must not hold the host beyond its deadline. */
    if (error && t.pid > 0) (void)kill(t.pid, SIGKILL);
    transport_stop(&t);
    if (error) return errno = error, -1;
    return 0;
}

int remote_identify(const char *home, const struct backmux_remote *m, char **transport, bool check, int wake_fd,
                    struct remote_system *out, char *why, size_t wn) {
    if (!check && remote_remembered(home, m, out) == 0) return 0;
    if (check) remote_forget(home, m->name);
    char text[2048], err[1024];
    int status;
    if (ask(transport, check, wake_fd, text, sizeof(text), err, sizeof(err), &status) != 0) {
        if (errno == ETIMEDOUT) {
            snprintf(why, wn, "the connection check for %s timed out", m->name);
            return -3;
        }
        if (errno == ECANCELED) {
            snprintf(why, wn, "cancelled the connection check for %s", m->name);
            return -4;
        }
        snprintf(why, wn, "cannot run %s: %s", transport[0], strerror(errno));
        return -1;
    }
    memset(out, 0, sizeof(*out));
    bool system = false, ran = false;
    char *next = NULL;
    for (char *line = strtok_r(text, "\r\n", &next); line; line = strtok_r(NULL, "\r\n", &next)) {
        char extra;
        if (!strncmp(line, "BACKMUX-INSTALLED ", 18)) {
            char digits[11];
            if (sscanf(line + 18, "%10[0-9] %c", digits, &extra) == 1) {
                unsigned long long value = strtoull(digits, NULL, 10);
                if (value <= UINT_MAX) out->protocol = (unsigned)value;
            }
        }
        if (!strncmp(line, "BACKMUX-SYSTEM ", 15)) {
            ran = true;
            system = sscanf(line + 15, "%15s%*[ \t]%15s %c", out->os, out->arch, &extra) == 2;
        }
    }
    if ((check && (!system || !WIFEXITED(status) || WEXITSTATUS(status) != 0)) ||
        (!system && (status == -1 || !WIFEXITED(status) || WEXITSTATUS(status) == 255))) {
        /* Explicit checks require the script to finish. Launches may still use a plain transport. */
        char *last = err[0] ? err : NULL;
        for (char *nl = strchr(err, '\n'); nl && nl[1]; nl = strchr(nl + 1, '\n')) last = nl + 1;
        if (last) last[strcspn(last, "\r\n")] = '\0';
        const char *reason = remote_signin_reason(last);
        if (reason) {
            snprintf(why, wn, "%s needs sign-in: %s (ssh said: %s)", m->name, reason, last);
            return -2;
        }
        if (last && *last) snprintf(why, wn, "cannot reach %s: %s", m->name, last);
        else if (WIFEXITED(status) && WEXITSTATUS(status))
            snprintf(why, wn, "cannot reach %s: the connection command exited with status %d", m->name, WEXITSTATUS(status));
        else snprintf(why, wn, "cannot verify %s: the connection returned no valid system information", m->name);
        return -1;
    }
    if (!system) out->os[0] = out->arch[0] = '\0';
    out->kind = kind_of(out->protocol, out->os, out->arch);
    /* Kept only when the script ran there. A command that failed in some
     * other way (a client that is not logged in, a shell that is not sh)
     * gets a plain ssh session this time, and is asked again next time. */
    if (ran) remember(home, m, out);
    return 0;
}
