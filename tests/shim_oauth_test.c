#include "backmux/config.h"
#include "backmux/link.h"
#include "shim_relay.h"
#include <arpa/inet.h>
#include <assert.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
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

    printf("shim_oauth_test: PASS (split-chunk port, ANSI SGR/OSC, non-loopback rejection, EOF flush, backmux_open_url)\n");
    return 0;
}
