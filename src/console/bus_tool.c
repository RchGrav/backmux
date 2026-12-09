#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "bus.h"

/* console/bus_tool.c - one-shot tool client for the machine's bus.
 *
 * Connects to <store>/bus/sock via backmux_connect_console_socket (relative
 * sun_path-safe), sends `hello tool pid=<pid> v=<BUS_VERSION>`, waits up to
 * 1000 ms for `tool_ok` (so a v4 primary fails immediately), then sends the
 * tool command line. For `approval_open`, also waits for `tool_sent` or
 * `tool_err <reason>`. */

#define BUS_TOOL_ACK_MS 1000

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static bool send_all_nosig(int fd, const char *buf, size_t n) {
    size_t sent = 0;
    while (sent < n) {
#ifdef MSG_NOSIGNAL
        ssize_t w = send(fd, buf + sent, n - sent, MSG_NOSIGNAL);
#else
        ssize_t w = send(fd, buf + sent, n - sent, 0);
#endif
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return false;
        sent += (size_t)w;
    }
    return true;
}

/* Reads one newline-terminated line before deadline_ms into out (without '\n'). */
static bool read_line_until(int fd, char *out, size_t cap, int64_t deadline_ms) {
    size_t len = 0;
    while (len + 1 < cap) {
        int64_t now = mono_ms();
        if (now >= deadline_ms) return false;
        struct pollfd p = {.fd = fd, .events = POLLIN};
        int pr = poll(&p, 1, (int)(deadline_ms - now));
        if (pr < 0 && errno == EINTR) continue;
        if (pr <= 0) return false;
        char ch = 0;
        ssize_t r = read(fd, &ch, 1);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) return false;
        if (ch == '\n') {
            out[len] = '\0';
            return true;
        }
        out[len++] = ch;
    }
    return false;
}

int backmux_bus_tool_send_ex(const struct backmux_store *store, const char *line, char *err, size_t err_n) {
    char path[BACKMUX_PATH_MAX], hello[96], msg[BUS_LINE_MAX];
    if (err && err_n) err[0] = '\0';
    if (!store || !line || !line[0] || strchr(line, '\n') || backmux_console_fallback_selected() ||
        backmux_checked_snprintf(path, sizeof(path), "%s/bus/sock", store->base) != 0 || !backmux_path_exists(path))
        return 0;

    int hn = snprintf(hello, sizeof(hello), "hello tool pid=%d v=%d\n", (int)getpid(), BUS_VERSION);
    int mn = snprintf(msg, sizeof(msg), "%s\n", line);
    if (hn <= 0 || (size_t)hn >= sizeof(hello) || mn <= 0 || (size_t)mn >= sizeof(msg)) return 0;

    int fd = backmux_connect_console_socket(path);
    if (fd < 0) return 0;
#ifdef SO_NOSIGPIPE
    int one = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof(one));
#endif
    int64_t deadline = mono_ms() + BUS_TOOL_ACK_MS;
    char reply[256] = "";
    if (!send_all_nosig(fd, hello, (size_t)hn) ||
        !read_line_until(fd, reply, sizeof(reply), deadline) ||
        strcmp(reply, "tool_ok") != 0) {
        close(fd);
        return 0;
    }
    if (!send_all_nosig(fd, msg, (size_t)mn)) {
        close(fd);
        return 0;
    }
    if (!strncmp(line, "approval_open ", 14)) {
        reply[0] = '\0';
        if (read_line_until(fd, reply, sizeof(reply), deadline) && !strncmp(reply, "tool_err ", 9)) {
            if (err && err_n) snprintf(err, err_n, "%s", reply + 9);
            close(fd);
            return -1;
        }
    }
    close(fd);
    return 1;
}

bool backmux_bus_tool_send(const struct backmux_store *store, const char *line) {
    return backmux_bus_tool_send_ex(store, line, NULL, 0) == 1;
}
