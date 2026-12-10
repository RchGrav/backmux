/* runtime/sandbox_proxy_main.c - internal fresh-process entry point
 * (`backmux _sandbox-proxy`) spawned via posix_spawn for the host-side
 * sandbox allow-list proxy. Running post-exec avoids multi-threaded fork
 * hazards (including macOS Objective-C / libnetwork SIGABRT on getaddrinfo). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/sandbox.h"
#include "backmux/runtime.h"
#include "backmux_core.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#ifdef __linux__
#include <sys/syscall.h>
#endif

#if defined(__linux__) || defined(__APPLE__)

static void close_other_fds(int keep1, int keep2) {
#if defined(__linux__) && defined(SYS_close_range)
    int lo = keep1 < keep2 ? keep1 : keep2;
    int hi = keep1 < keep2 ? keep2 : keep1;
    bool ok = true;
    if (lo > 3 && syscall(SYS_close_range, 3U, (unsigned int)(lo - 1), 0U) != 0) ok = false;
    if (ok && hi > lo + 1 && syscall(SYS_close_range, (unsigned int)(lo + 1), (unsigned int)(hi - 1), 0U) != 0) ok = false;
    if (ok && syscall(SYS_close_range, (unsigned int)(hi + 1), ~0U, 0U) != 0) ok = false;
    if (ok) return;
#endif
#ifdef __APPLE__
    DIR *d = opendir("/dev/fd");
#else
    DIR *d = opendir("/proc/self/fd");
#endif
    if (d) {
        int dfd = dirfd(d);
        struct dirent *ent;
        while ((ent = readdir(d)) != NULL) {
            if (ent->d_name[0] == '.') continue;
            char *end = NULL;
            long fd = strtol(ent->d_name, &end, 10);
            if (!end || *end != '\0' || fd <= 2 || fd == dfd || fd == keep1 || fd == keep2) continue;
            close((int)fd);
        }
        closedir(d);
        return;
    }
    long max_fd = sysconf(_SC_OPEN_MAX);
    if (max_fd < 0 || max_fd > 4096) max_fd = 4096;
    for (int fd = 3; fd < (int)max_fd; fd++) {
        if (fd != keep1 && fd != keep2) close(fd);
    }
}

static void write_ready_err(int ready_fd, const char *msg) {
    char buf[256];
    int n = snprintf(buf, sizeof(buf), "E%s", msg);
    if (n > 0) {
        size_t len = (size_t)n < sizeof(buf) ? (size_t)n : sizeof(buf) - 1;
        ssize_t written = write(ready_fd, buf, len);
        (void)written;
    }
    close(ready_fd);
}

int backmux_cmd_sandbox_proxy_main(int argc, char **argv) {
    (void)argc;
    (void)argv;
    const int ready_fd = 3;
    const int life_fd = 4;

    char sandbox_dir[BACKMUX_PATH_MAX] = "";
    char network_name[128] = "";
    int allow_loopback = 0;
    int bind_tcp_proxy = 0;

    char **hosts = NULL;
    size_t host_count = 0, host_cap = 0;
    char port_ips[BACKMUX_SANDBOX_MAX_PORTS][64];
    bm_sandbox_port_t ports[BACKMUX_SANDBOX_MAX_PORTS];
    size_t port_count = 0;

    char line[BACKMUX_PATH_MAX + 64];
    bool saw_end = false;
    while (fgets(line, sizeof(line), stdin) != NULL) {
        size_t len = strlen(line);
        while (len > 0 && (line[len - 1] == '\n' || line[len - 1] == '\r')) line[--len] = '\0';
        if (strcmp(line, "END") == 0) {
            saw_end = true;
            break;
        }
        if (strncmp(line, "sandbox_dir=", 12) == 0) {
            (void)backmux_checked_snprintf(sandbox_dir, sizeof(sandbox_dir), "%s", line + 12);
        } else if (strncmp(line, "network=", 8) == 0) {
            (void)backmux_checked_snprintf(network_name, sizeof(network_name), "%s", line + 8);
        } else if (strncmp(line, "allow_loopback=", 15) == 0) {
            allow_loopback = atoi(line + 15) != 0 ? 1 : 0;
        } else if (strncmp(line, "bind_tcp_proxy=", 15) == 0) {
            bind_tcp_proxy = atoi(line + 15) != 0 ? 1 : 0;
        } else if (strncmp(line, "host=", 5) == 0 && line[5]) {
            if (host_count == host_cap) {
                size_t ncap = host_cap ? host_cap * 2 : 64;
                char **nh = realloc(hosts, ncap * sizeof(*nh));
                if (!nh) {
                    write_ready_err(ready_fd, "out of memory reading proxy hosts");
                    return 1;
                }
                hosts = nh;
                host_cap = ncap;
            }
            char *dup = strdup(line + 5);
            if (!dup) {
                write_ready_err(ready_fd, "out of memory duplicating proxy host");
                return 1;
            }
            hosts[host_count++] = dup;
        } else if (strncmp(line, "port=", 5) == 0 && port_count < BACKMUX_SANDBOX_MAX_PORTS) {
            char *c1 = strchr(line + 5, ',');
            char *c2 = c1 ? strchr(c1 + 1, ',') : NULL;
            if (c1 && c2) {
                *c1 = '\0';
                *c2 = '\0';
                if (backmux_checked_snprintf(port_ips[port_count], sizeof(port_ips[port_count]), "%s", line + 5) == 0) {
                    ports[port_count].host_ip = port_ips[port_count];
                    ports[port_count].host_port = (uint16_t)strtoul(c1 + 1, NULL, 10);
                    ports[port_count].sandbox_port = (uint16_t)strtoul(c2 + 1, NULL, 10);
                    port_count++;
                }
            }
        }
    }

    if (!saw_end || !sandbox_dir[0] || !network_name[0]) {
        write_ready_err(ready_fd, "incomplete sandbox proxy configuration");
        return 1;
    }

    /* Detach as a daemon from this fresh single-threaded post-exec process so
     * the launcher can reap our parent immediately without leaving zombies. */
    (void)setsid();
    pid_t daemon_pid = fork();
    if (daemon_pid < 0) {
        write_ready_err(ready_fd, "failed to fork sandbox proxy daemon");
        return 1;
    }
    if (daemon_pid > 0) {
        _exit(0);
    }

    close_other_fds(ready_fd, life_fd);
    backmux_close_stdio_to_devnull();

    bm_sandbox_proxy_cfg_t pcfg = {
        .sandbox_dir = sandbox_dir,
        .network_name = network_name,
        .allow_hosts = (const char *const *)hosts,
        .allow_host_count = host_count,
        .ports = port_count > 0 ? ports : NULL,
        .port_count = port_count,
        .allow_loopback = allow_loopback,
        .bind_tcp_proxy = bind_tcp_proxy,
        .ready_fd = ready_fd,
        .life_fd = life_fd,
    };
    char perr[256] = {0};
    (void)bm_sandbox_proxy_run(&pcfg, perr, sizeof(perr));
    for (size_t i = 0; i < host_count; i++) free(hosts[i]);
    free(hosts);
    _exit(0);
}

#else

int backmux_cmd_sandbox_proxy_main(int argc, char **argv) {
    (void)argc;
    (void)argv;
    return 1;
}

#endif
