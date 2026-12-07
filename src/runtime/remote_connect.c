#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "remote_internal.h"
#include "remote_builds.h"

#include <sys/utsname.h>

/* runtime/remote_connect.c - reaching a remote machine: its command line
 * (ssh host, boat ssh ID --, ...) with one more word, the shell command to
 * run there. The shim for that machine's system and processor is kept in
 * ~/.cache/backmux/remote/<hash>/backmux-shim, named by the hash of its
 * bytes, so a machine never runs a shim other than the one this build
 * speaks with. The processes it runs keep their folders in
 * ~/.cache/backmux/remote/spool/, apart from any one shim. */

int transport_start(struct transport *t, char **command, const char *script, bool own_session) {
    int in[2], out[2], err[2];
    memset(t, 0, sizeof(*t));
    t->pid = -1, t->in = t->out = t->err = -1;
    if (pipe(in) != 0) return -1;
    if (pipe(out) != 0) {
        close(in[0]), close(in[1]);
        return -1;
    }
    if (pipe(err) != 0) {
        close(in[0]), close(in[1]), close(out[0]), close(out[1]);
        return -1;
    }
    int n = 0;
    while (command[n]) n++;
    char **argv = calloc((size_t)n + 2, sizeof(*argv));
    pid_t pid = argv ? fork() : -1;
    if (pid == 0) {
        if (own_session) (void)setsid();
        dup2(in[0], 0), dup2(out[1], 1), dup2(err[1], 2);
        for (int fd = 3; fd < 1024; fd++) close(fd);
        for (int i = 0; i < n; i++) argv[i] = command[i];
        argv[n] = (char *)script;
        execvp(argv[0], argv);
        dprintf(2, "cannot run %s: %s\n", argv[0], strerror(errno));
        _exit(127);
    }
    free(argv);
    close(in[0]), close(out[1]), close(err[1]);
    if (pid < 0) {
        close(in[1]), close(out[0]), close(err[0]);
        return -1;
    }
    t->pid = pid, t->in = in[1], t->out = out[0], t->err = err[0];
    for (int i = 0; i < 3; i++) {
        int fd = i == 0 ? t->in : i == 1 ? t->out : t->err;
        (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
        (void)fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
    }
    return 0;
}

void transport_stop(struct transport *t) {
    if (t->in >= 0) close(t->in);
    if (t->out >= 0) close(t->out);
    if (t->err >= 0) close(t->err);
    if (t->pid > 0) {
        (void)kill(t->pid, SIGTERM);
        while (waitpid(t->pid, NULL, 0) < 0 && errno == EINTR) continue;
    }
    t->pid = -1, t->in = t->out = t->err = -1;
}

int transport_shim_script(char *out, size_t n) {
    char hashes[REMOTE_BUILDS_MAX * 16] = "";
    size_t at = 0;
    for (int i = 0; i < remote_build_count(); i++) {
        const char *h = remote_build_hash(i);
        if (h) at += (size_t)snprintf(hashes + at, sizeof(hashes) - at, "%s%s", at ? " " : "", h);
    }
    return backmux_checked_snprintf(out, n,
        "for h in %s; do b=\"$HOME/.cache/backmux/remote/$h/backmux-shim\"; "
        "if [ -x \"$b\" ]; then exec \"$b\"; fi; done; "
        "echo \"" REMOTE_NEED_PREFIX "$(uname -s) $(uname -m)\"", hashes[0] ? hashes : "none");
}

/* Writes all of data to fd, which is non-blocking. */
static int write_fully(int fd, const unsigned char *data, size_t len) {
    while (len) {
        ssize_t w = write(fd, data, len);
        if (w > 0) {
            data += w, len -= (size_t)w;
        } else if (w < 0 && (errno == EAGAIN || errno == EINTR)) {
            struct pollfd p = {.fd = fd, .events = POLLOUT};
            (void)poll(&p, 1, 1000);
        } else {
            return -1;
        }
    }
    return 0;
}

int transport_upload(char **command, const char *os, const char *arch, char *why, size_t wn) {
    int b = remote_build_for(os, arch);
    const unsigned char *data;
    size_t len;
    if (b < 0 || remote_build_bytes(b, &data, &len) != 0) {
        snprintf(why, wn, "this build of backmux has no shim for %s on %s", os, arch);
        return -1;
    }
    char script[2048];
    if (backmux_checked_snprintf(script, sizeof(script),
            "umask 077; d=\"$HOME/.cache/backmux/remote/%s\"; mkdir -p \"$d\" && "
            "gzip -dc > \"$d/backmux-shim.part\" && chmod 700 \"$d/backmux-shim.part\" && "
            "mv -f \"$d/backmux-shim.part\" \"$d/backmux-shim\" && echo BACKMUX-COPIED; "
            /* Other shims go: a holder runs on from its file once it is deleted. */
            "for o in \"$HOME/.cache/backmux/remote\"/*/; do case \"$o\" in \"$d/\"|*/spool/) continue ;; esac; "
            "rm -rf \"$o\"; done", remote_build_hash(b)) != 0)
        return -1;
    struct transport t;
    if (transport_start(&t, command, script, true) != 0) {
        snprintf(why, wn, "cannot start %s: %s", command[0], strerror(errno));
        return -1;
    }
    int rc = write_fully(t.in, data, len);
    close(t.in);
    t.in = -1;
    char out[256] = "", err[512] = "";
    size_t on = 0, en = 0;
    for (int open_fds = 2; open_fds > 0;) {
        struct pollfd p[2] = {{.fd = t.out, .events = POLLIN}, {.fd = t.err, .events = POLLIN}};
        if (poll(p, 2, 60000) <= 0) break;
        for (int k = 0; k < 2; k++) {
            if (p[k].fd < 0 || !(p[k].revents & (POLLIN | POLLHUP | POLLERR))) continue;
            char *dst = k ? err : out;
            size_t cap = k ? sizeof(err) : sizeof(out), *used = k ? &en : &on;
            ssize_t r = read(p[k].fd, dst + *used, cap - 1 - *used);
            if (r > 0) {
                *used += (size_t)r;
                dst[*used] = '\0';
            } else if (r == 0 || (errno != EAGAIN && errno != EINTR)) {
                close(p[k].fd);
                *(k ? &t.err : &t.out) = -1;
                open_fds--;
            }
        }
    }
    int st = 0;
    while (waitpid(t.pid, &st, 0) < 0 && errno == EINTR) continue;
    t.pid = -1;
    transport_stop(&t);
    if (rc == 0 && strstr(out, "BACKMUX-COPIED")) return 0;
    err[strcspn(err, "\n")] = '\0';
    snprintf(why, wn, "could not copy the shim to the machine%s%s", err[0] ? ": " : "", err);
    return -1;
}
