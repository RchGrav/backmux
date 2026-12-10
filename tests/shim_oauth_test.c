#include "backmux/config.h"
#include "backmux/link.h"
#include "shim_relay.h"
#include <arpa/inet.h>
#include <assert.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

static uint16_t pick_free_port(void) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    assert(fd >= 0);
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = 0;
    assert(bind(fd, (struct sockaddr *)&addr, sizeof(addr)) == 0);
    socklen_t len = sizeof(addr);
    assert(getsockname(fd, (struct sockaddr *)&addr, &len) == 0);
    uint16_t port = ntohs(addr.sin_port);
    close(fd);
    assert(port >= 1024);
    return port;
}

static void feed(struct shim_oauth *o, const char *s) {
    shim_oauth_scan_output(o, NULL, (const unsigned char *)s, strlen(s));
}

int main(void) {
    assert(setenv("BACKMUX_OAUTH_NO_BROWSER", "1", 1) == 0);
    char buf[320];

    /* 1. Split chunks across port digits must not trigger prematurely on tick. */
    uint16_t p1 = pick_free_port();
    struct shim_oauth o;
    shim_oauth_init(&o);
    snprintf(buf, sizeof(buf), "Visit https://auth.example.test/oauth?redirect_uri=http%%3A%%2F%%2F127.0.0.1%%3A%u",
             p1 / 10);
    feed(&o, buf);
    assert(shim_oauth_active_port(&o) == 0);
    shim_oauth_tick(&o, NULL);
    assert(shim_oauth_active_port(&o) == 0);
    snprintf(buf, sizeof(buf), "%u%%2Fcb\n", p1 % 10);
    feed(&o, buf);
    assert(shim_oauth_active_port(&o) == p1);
    shim_oauth_destroy(&o);

    /* 2. Embedded ANSI SGR sequences inside a URL must be skipped without splitting it. */
    uint16_t p2 = pick_free_port();
    shim_oauth_init(&o);
    snprintf(buf, sizeof(buf),
             "\x1b[4;34mhttps://auth.example.test/oauth?\x1b[0m\x1b[32mredirect_uri=http%%3A%%2F%%2F127.0.0.1%%3A%u%%2Fcb\x1b[0m\n",
             p2);
    feed(&o, buf);
    assert(shim_oauth_active_port(&o) == p2);
    shim_oauth_destroy(&o);

    /* 3. Embedded OSC sequences (BEL and ST terminated) around a URL must not break it. */
    uint16_t p3 = pick_free_port();
    shim_oauth_init(&o);
    snprintf(buf, sizeof(buf),
             "\x1b]8;;https://ignored.example\x07https://auth.example.test/oauth?redirect_uri=http%%3A%%2F%%2F127.0.0.1%%3A%u%%2Fcb\x1b]8;;\x1b\\\n",
             p3);
    feed(&o, buf);
    assert(shim_oauth_active_port(&o) == p3);
    shim_oauth_destroy(&o);

    /* 4. Ordinary URLs without a loopback redirect_uri must never open a listener. */
    shim_oauth_init(&o);
    feed(&o, "See https://example.com/docs and https://auth.example.test/?redirect_uri=https%3A%2F%2Fevil.example%2Fcb\n");
    assert(shim_oauth_active_port(&o) == 0);
    shim_oauth_destroy(&o);

    /* 5. Valid OAuth URL at EOF without trailing newline is detected on flush. */
    uint16_t p5 = pick_free_port();
    shim_oauth_init(&o);
    snprintf(buf, sizeof(buf), "Open https://auth.example.test/oauth?redirect_uri=http%%3A%%2F%%2F127.0.0.1%%3A%u%%2Fcb",
             p5);
    feed(&o, buf);
    assert(shim_oauth_active_port(&o) == 0);
    shim_oauth_scan_flush(&o, NULL);
    assert(shim_oauth_active_port(&o) == p5);
    shim_oauth_destroy(&o);

    /* 6. When BACKMUX_OAUTH_NO_BROWSER is unset, backmux_open_url logs the URL to BACKMUX_TEST_OPENED. */
    char opened_path[128];
    snprintf(opened_path, sizeof(opened_path), "/tmp/backmux_oauth_opened_%d.txt", (int)getpid());
    unlink(opened_path);
    assert(unsetenv("BACKMUX_OAUTH_NO_BROWSER") == 0);
    assert(setenv("BACKMUX_TEST_OPENED", opened_path, 1) == 0);
    uint16_t p6 = pick_free_port();
    char expected[256];
    snprintf(expected, sizeof(expected),
             "https://auth.example.test/oauth?redirect_uri=http%%3A%%2F%%2F127.0.0.1%%3A%u%%2Fcb", p6);
    shim_oauth_init(&o);
    snprintf(buf, sizeof(buf), "Visit %s\n", expected);
    feed(&o, buf);
    assert(shim_oauth_active_port(&o) == p6);
    shim_oauth_destroy(&o);
    FILE *of = fopen(opened_path, "r");
    assert(of != NULL);
    char got[256] = "";
    assert(fgets(got, sizeof(got), of) != NULL);
    fclose(of);
    unlink(opened_path);
    size_t glen = strlen(got);
    if (glen > 0 && got[glen - 1] == '\n') got[glen - 1] = '\0';
    assert(strcmp(got, expected) == 0);

    /* 7. Sign-in completion wakes shim_oauth_wake_fd promptly so shim_relay does not wait for PING_MS. */
    assert(setenv("BACKMUX_OAUTH_NO_BROWSER", "1", 1) == 0);
    uint16_t p7 = pick_free_port();
    shim_oauth_init(&o);
    snprintf(buf, sizeof(buf), "Visit https://auth.example.test/oauth?redirect_uri=http%%3A%%2F%%2F127.0.0.1%%3A%u%%2Fcb\n",
             p7);
    feed(&o, buf);
    assert(shim_oauth_active_port(&o) == p7);

    int pair[2];
    assert(pipe(pair) == 0);
    struct remote_link link;
    remote_link_init(&link, pair[0], pair[1]);

    int cli = socket(AF_INET, SOCK_STREAM, 0);
    assert(cli >= 0);
    struct sockaddr_in sa;
    memset(&sa, 0, sizeof(sa));
    sa.sin_family = AF_INET;
    sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    sa.sin_port = htons(p7);
    assert(connect(cli, (struct sockaddr *)&sa, sizeof(sa)) == 0);
    const char *req = "GET /cb?code=1 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
    assert(write(cli, req, strlen(req)) == (ssize_t)strlen(req));

    /* Wait for SHIM_TCP_OPEN + SHIM_TCP_DATA over wake_fd and read the assigned channel id. */
    uint32_t conn_id = 0;
    bool saw_data = false;
    int wfd = shim_oauth_wake_fd(&o);
    assert(wfd >= 0);
    while (!saw_data) {
        struct pollfd p = {.fd = wfd, .events = POLLIN};
        assert(poll(&p, 1, 2000) == 1);
        shim_oauth_drain(&o, &link);
        assert(remote_link_flush(&link) == 0);
        remote_link_read(&link);
        struct remote_frame f;
        while (remote_link_next(&link, &f)) {
            if (f.type == SHIM_TCP_OPEN) conn_id = f.channel;
            if (f.type == SHIM_TCP_DATA && f.len > 0) saw_data = true;
        }
    }
    assert(conn_id != 0);

    /* Send response + close, then time wakeup from completion on background write_loop. */
    const unsigned char resp[] = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    struct remote_frame fd_frame = {.type = SHIM_TCP_DATA, .channel = conn_id, .len = sizeof(resp) - 1, .payload = resp};
    struct remote_frame fc_frame = {.type = SHIM_TCP_CLOSE, .channel = conn_id, .len = 0, .payload = NULL};
    shim_oauth_on_tcp(&o, &link, &fd_frame);
    shim_oauth_on_tcp(&o, &link, &fc_frame);

    /* Read the HTTP response on client; write_loop shuts down and marks completed -> cb_on_complete. */
    char rbuf[128];
    size_t rtot = 0;
    while (rtot < sizeof(rbuf)) {
        ssize_t n = read(cli, rbuf + rtot, sizeof(rbuf) - rtot);
        if (n <= 0) break;
        rtot += (size_t)n;
    }
    close(cli);
    assert(rtot == sizeof(resp) - 1);

    struct timespec t0, t1;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    struct pollfd wp = {.fd = wfd, .events = POLLIN};
    assert(poll(&wp, 1, 2000) == 1);
    clock_gettime(CLOCK_MONOTONIC, &t1);
    int64_t wake_ms = (t1.tv_sec - t0.tv_sec) * 1000 + (t1.tv_nsec - t0.tv_nsec) / 1000000;
    assert(wake_ms < 20);
    shim_oauth_drain(&o, &link);
    assert(shim_oauth_next_ms(&o) == 0);
    shim_oauth_tick(&o, &link);
    assert(shim_oauth_active_port(&o) == 0);

    remote_link_free(&link);
    close(pair[0]);
    close(pair[1]);
    shim_oauth_destroy(&o);

    printf("shim_oauth_test: PASS (split-chunk port, ANSI SGR/OSC, non-loopback rejection, EOF flush, backmux_open_url, completion wakeup)\n");
    return 0;
}
