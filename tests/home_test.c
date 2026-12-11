#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/platform.h"

#include <assert.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void test_env_or_passwd_home(void) {
    char out[BACKMUX_PATH_MAX];

    /* Absolute HOME succeeds. */
    assert(setenv("HOME", "/tmp/bm-home-test", 1) == 0);
    assert(backmux_resolve_env_or_passwd_home(out, sizeof(out)) == 0);
    assert(strcmp(out, "/tmp/bm-home-test") == 0);

    /* Empty HOME is refused. */
    assert(setenv("HOME", "", 1) == 0);
    assert(backmux_resolve_env_or_passwd_home(out, sizeof(out)) == -1);
    assert(errno == EINVAL);

    /* Relative HOME is refused. */
    assert(setenv("HOME", "relative/path", 1) == 0);
    assert(backmux_resolve_env_or_passwd_home(out, sizeof(out)) == -1);
    assert(errno == EINVAL);
    assert(setenv("HOME", ".", 1) == 0);
    assert(backmux_resolve_env_or_passwd_home(out, sizeof(out)) == -1);
    assert(errno == EINVAL);

    /* Unset HOME falls back to passwd entry for geteuid(). */
    assert(unsetenv("HOME") == 0);
    struct backmux_passwd_entry pw;
    if (backmux_lookup_passwd_by_uid(geteuid(), &pw) == 0 && pw.home[0] == '/') {
        assert(backmux_resolve_env_or_passwd_home(out, sizeof(out)) == 0);
        assert(strcmp(out, pw.home) == 0);
    }
}

int main(void) {
    test_env_or_passwd_home();
    puts("home_test: PASS");
    return 0;
}
