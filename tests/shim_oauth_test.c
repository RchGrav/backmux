#include "backmux/config.h"
#include "backmux/link.h"
#include "shim_relay.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void feed(struct shim_oauth *o, const char *s) {
    shim_oauth_scan_output(o, NULL, (const unsigned char *)s, strlen(s));
}

int main(void) {
    assert(setenv("BACKMUX_OAUTH_NO_BROWSER", "1", 1) == 0);

    /* 1. Split chunks across port digits must not trigger prematurely on tick. */
    struct shim_oauth o;
    shim_oauth_init(&o);
    feed(&o, "Visit https://auth.example.test/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A1874");
    assert(shim_oauth_active_port(&o) == 0);
    shim_oauth_tick(&o, NULL);
    assert(shim_oauth_active_port(&o) == 0);
    feed(&o, "9%2Fcb\n");
    assert(shim_oauth_active_port(&o) == 18749);
    shim_oauth_destroy(&o);

    /* 2. Embedded ANSI SGR sequences inside a URL must be skipped without splitting it. */
    shim_oauth_init(&o);
    feed(&o, "\x1b[4;34mhttps://auth.example.test/oauth?\x1b[0m\x1b[32mredirect_uri=http%3A%2F%2F127.0.0.1%3A18750%2Fcb\x1b[0m\n");
    assert(shim_oauth_active_port(&o) == 18750);
    shim_oauth_destroy(&o);

    /* 3. Embedded OSC sequences (BEL and ST terminated) around a URL must not break it. */
    shim_oauth_init(&o);
    feed(&o, "\x1b]8;;https://ignored.example\x07https://auth.example.test/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A18751%2Fcb\x1b]8;;\x1b\\\n");
    assert(shim_oauth_active_port(&o) == 18751);
    shim_oauth_destroy(&o);

    /* 4. Ordinary URLs without a loopback redirect_uri must never open a listener. */
    shim_oauth_init(&o);
    feed(&o, "See https://example.com/docs and https://auth.example.test/?redirect_uri=https%3A%2F%2Fevil.example%2Fcb\n");
    assert(shim_oauth_active_port(&o) == 0);
    shim_oauth_destroy(&o);

    printf("shim_oauth_test: PASS (split-chunk port, ANSI SGR/OSC, non-loopback rejection)\n");
    return 0;
}
