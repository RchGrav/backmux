#include "../src/runtime/msg_sender_policy.h"
#include <assert.h>
#include <stdio.h>

int main(void) {
    char *native[] = {"/opt/codex", "app-server", "--listen", "unix://", "--managed-daemon"};
    char *script[] = {"/usr/bin/python3", "/tmp/codex", "app-server", "--managed-daemon", "--listen=unix:///tmp/codex.sock"};
    char *normal[] = {"codex", "--dangerously-bypass-approvals-and-sandbox", "--listen", "unix://", "--managed-daemon"};
    char *maintenance[] = {"codex", "app-server", "daemon", "pid-update-loop"};
    char *unmanaged[] = {"codex", "app-server", "--listen", "unix://"};
    char *tcp[] = {"codex", "app-server", "--listen=tcp://localhost:9000", "--managed-daemon"};
    char *other[] = {"other", "app-server", "--listen=unix://", "--managed-daemon"};
    char *quoted[] = {"sh", "-c", "codex", "app-server", "--listen=unix://", "--managed-daemon"};
    assert(sender_shared_daemon_argv(5, native));
    assert(sender_shared_daemon_argv(5, script));
    script[0] = "/Applications/Python.app/Contents/MacOS/Python";
    assert(sender_shared_daemon_argv(5, script));
    script[4] = "--listen=unix:/";
    assert(!sender_shared_daemon_argv(5, script));
    assert(!sender_shared_daemon_argv(5, normal));
    assert(!sender_shared_daemon_argv(4, maintenance));
    assert(!sender_shared_daemon_argv(4, unmanaged));
    assert(!sender_shared_daemon_argv(4, tcp));
    assert(!sender_shared_daemon_argv(4, other));
    assert(!sender_shared_daemon_argv(6, quoted));
    assert(!sender_shared_daemon_argv(0, NULL));
    for (int n = 0; n < 4; n++) assert(!sender_shared_daemon_argv(n, native));
    puts("msg_sender_policy_test: PASS");
    return 0;
}
