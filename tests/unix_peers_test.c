/* Focused macOS libproc verification; no broker, network or timing sleeps. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/platform.h"
#include <assert.h>

#if defined(__APPLE__)
struct sockets {
    unsigned long long first, second, unrelated;
    bool saw_first, saw_second;
    int count;
};
static int collect(unsigned long long socket, void *ctx) {
    struct sockets *s = ctx;
    if (socket == s->first) s->saw_first = true;
    if (socket == s->second) s->saw_second = true;
    s->count++;
    return 0;
}
static int stop_socket(unsigned long long socket, void *ctx) {
    (void)socket;
    (*(int *)ctx)++;
    return 1;
}
static int peers(unsigned long long socket, unsigned long long peer, void *ctx) {
    struct sockets *s = ctx;
    assert(socket != s->unrelated && peer != s->unrelated);
    if (socket == s->first) {
        assert(peer == s->second);
        s->saw_first = true;
    }
    if (socket == s->second) {
        assert(peer == s->first);
        s->saw_second = true;
    }
    return 0;
}
static int stop_peer(unsigned long long socket, unsigned long long peer, void *ctx) {
    assert(socket && peer);
    (*(int *)ctx)++;
    return 1;
}
static unsigned long long socket_id(int fd) {
    struct socket_fdinfo info = {0};
    assert(proc_pidfdinfo(getpid(), fd, PROC_PIDFDSOCKETINFO, &info, sizeof(info)) == sizeof(info));
    assert(info.psi.soi_kind == SOCKINFO_UN && info.psi.soi_so);
    return info.psi.soi_so;
}
struct pids { pid_t child; bool parent_seen, child_seen; };
static int find_pid(pid_t pid, void *ctx) {
    struct pids *p = ctx;
    if (pid == getpid()) p->parent_seen = true;
    if (pid == p->child) p->child_seen = true;
    return 0;
}
static int stop_pid(pid_t pid, void *ctx) {
    assert(pid > 0);
    (*(int *)ctx)++;
    return 7;
}

int main(void) {
    int pair[2], ready[2], done[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    int unrelated = socket(AF_UNIX, SOCK_STREAM, 0);
    assert(unrelated >= 0);
    struct sockets s = {socket_id(pair[0]), socket_id(pair[1]), socket_id(unrelated), false, false, 0};
    assert(pipe(ready) == 0 && pipe(done) == 0);
    pid_t child = fork();
    assert(child >= 0);
    if (!child) {
        close(pair[0]); close(unrelated); close(ready[0]); close(done[1]);
        char byte = 'x';
        if (write(ready[1], &byte, 1) != 1) _exit(1);
        (void)read(done[0], &byte, 1);
        _exit(0);
    }
    close(pair[1]); close(ready[1]); close(done[0]);
    char byte;
    assert(read(ready[0], &byte, 1) == 1);
    bool denied = false;
    assert(backmux_proc_socket_inodes(getpid(), collect, &s, &denied) == 0);
    assert(!denied && s.saw_first && !s.saw_second);
    s.saw_first = s.saw_second = false;
    assert(backmux_proc_socket_inodes(child, collect, &s, &denied) == 0);
    assert(!denied && !s.saw_first && s.saw_second);
    s.saw_first = s.saw_second = false;
    assert(backmux_unix_socket_peers(peers, &s) == 0);
    assert(s.saw_first && s.saw_second);
    struct pids p = {child, false, false};
    assert(backmux_for_each_pid(find_pid, &p) == 0);
    assert(p.parent_seen && p.child_seen);
    int callbacks = 0;
    assert(backmux_for_each_pid(stop_pid, &callbacks) == 7 && callbacks == 1);
    callbacks = 0;
    assert(backmux_proc_socket_inodes(getpid(), stop_socket, &callbacks, NULL) == -1 && callbacks == 1);
    callbacks = 0;
    assert(backmux_unix_socket_peers(stop_peer, &callbacks) == -1 && callbacks == 1);
    struct sockets protected = {0};
    bool protected_denied = false;
    assert(backmux_proc_socket_inodes(1, collect, &protected, &protected_denied) == 0);
    if (protected_denied) assert(protected.count == 0);
    callbacks = 0;
    assert(backmux_proc_socket_inodes(INT_MAX, stop_socket, &callbacks, &denied) == 0);
    assert(!denied && callbacks == 0);
    errno = 0;
    assert(backmux_proc_socket_inodes(0, stop_socket, &callbacks, NULL) == -1 && errno == EINVAL);
    close(done[1]);
    int status;
    assert(waitpid(child, &status, 0) == child && WIFEXITED(status) && WEXITSTATUS(status) == 0);
    close(ready[0]); close(pair[0]); close(unrelated);
    printf("unix_peers_test: PASS (macOS socket ownership, cross-process peer handles, denied=%s)\n",
           protected_denied ? "verified" : "privileged host");
    return 0;
}
#else
int main(void) { puts("unix_peers_test: SKIP (macOS libproc)"); return 0; }
#endif
