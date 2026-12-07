#include "shim.h"

/* shim/main.c - the link: what the connection from the relay starts
 * (shim.h). It reads the relay's hello, goes to the process's folder,
 * connects to its holder (starting one when the hello asks to start the
 * process and none is there), passes the hello on, and then relays bytes
 * both ways until either side closes. With no holder and no start asked
 * for, it answers that no process is there (SHIM_STATE, run 0). */

#define HELLO_WAIT_MS 60000

static _Noreturn void gone(const char *why) {
    struct remote_link out;
    remote_link_init(&out, -1, STDOUT_FILENO);
    (void)remote_link_send(&out, SHIM_GONE, 0, why, strlen(why), NULL, 0);
    (void)remote_link_flush(&out);
    _exit(0);
}

/* The NUL-ended strings at *p, up to an empty one or the end. */
static int strings(const unsigned char **p, const unsigned char *end, char ***out, bool to_empty) {
    int n = 0;
    char **v = NULL;
    while (*p < end) {
        const unsigned char *nul = memchr(*p, '\0', (size_t)(end - *p));
        if (!nul) return -1;
        if (to_empty && nul == *p) {
            *p = nul + 1;
            break;
        }
        char **grown = realloc(v, (size_t)(n + 2) * sizeof(*v));
        if (!grown) return -1;
        v = grown;
        v[n++] = (char *)*p;
        v[n] = NULL;
        *p = nul + 1;
    }
    *out = v;
    return n;
}

/* The hello: its ID, and what to start when it asks to start the process. */
static bool parse_hello(const struct remote_frame *f, char *id, size_t idn, struct shim_start *s) {
    const unsigned char *p = f->payload, *end = f->payload + f->len;
    if (f->type != SHIM_HELLO || f->len < SHIM_HELLO_HEAD + 1) return false;
    if (p[0] != SHIM_PROTOCOL) gone("the shim there speaks another protocol");
    uint64_t session = remote_get_u64(p + 1);
    p += SHIM_HELLO_HEAD;
    const unsigned char *nul = memchr(p, '\0', (size_t)(end - p));
    if (!nul || nul == p || (size_t)(nul - p) >= idn) return false;
    for (const unsigned char *c = p; c < nul; c++)
        if (!isxdigit(*c)) return false;
    memcpy(id, p, (size_t)(nul - p));
    id[nul - p] = '\0';
    p = nul + 1;
    memset(s, 0, sizeof(*s));
    s->session = session;
    if (end - p < 12) return true; /* not asked to start it */
    s->cols = remote_get_u16(p), s->rows = remote_get_u16(p + 2);
    s->not_before_ns = remote_get_u64(p + 4);
    p += 12;
    if ((s->envc = strings(&p, end, &s->env, true)) < 0 || (s->argc = strings(&p, end, &s->argv, false)) <= 0)
        return false;
    return true;
}

/* No holder, and the hello did not ask to start the process. */
static _Noreturn void none_here(void) {
    struct remote_link out;
    unsigned char st[17] = {0};
    remote_link_init(&out, -1, STDOUT_FILENO);
    (void)remote_link_send(&out, SHIM_STATE, 0, st, sizeof(st), NULL, 0);
    (void)remote_link_flush(&out);
    _exit(0);
}

static int connect_here(void) {
    struct sockaddr_un a = {.sun_family = AF_UNIX};
    snprintf(a.sun_path, sizeof(a.sun_path), "sock");
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd >= 0 && connect(fd, (struct sockaddr *)&a, sizeof(a)) == 0) return fd;
    int saved = errno;
    if (fd >= 0) close(fd);
    errno = saved;
    return -1;
}

/* Starts the holder in a session of its own, so it outlives the
 * connection, and waits until it listens. */
static int start_holder(const struct shim_start *s) {
    int ready[2];
    if (pipe(ready) != 0) gone("the shim could not start its holder");
    pid_t pid = fork();
    if (pid == 0) {
        close(ready[0]);
        setsid();
        if (fork() != 0) _exit(0);
        int null = open("/dev/null", O_RDWR);
        if (null >= 0) dup2(null, 0), dup2(null, 1), dup2(null, 2);
        if (null > 2) close(null);
        shim_holder_run(s, ready[1]);
    }
    close(ready[1]);
    if (pid < 0) gone("the shim could not start its holder");
    while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) continue;
    char why[512];
    ssize_t n;
    do n = read(ready[0], why, sizeof(why) - 1);
    while (n < 0 && errno == EINTR);
    close(ready[0]);
    if (n != 1 || why[0] != '\0') {
        why[n > 0 ? n : 0] = '\0';
        gone(n > 0 ? why : "the shim's holder stopped as it started");
    }
    int fd = connect_here();
    if (fd < 0) gone("the shim's holder does not answer");
    return fd;
}

/* Copies what one side has to the other: false once a side closed. */
static bool copy(int from, int to) {
    char buf[65536];
    ssize_t n;
    do n = read(from, buf, sizeof(buf));
    while (n < 0 && errno == EINTR);
    return n > 0 && backmux_write_all(to, buf, (size_t)n) == 0;
}

int main(void) {
    signal(SIGPIPE, SIG_IGN);
    if (backmux_write_all(STDOUT_FILENO, SHIM_BANNER, strlen(SHIM_BANNER)) != 0) _exit(1);
    struct remote_link in;
    struct remote_frame f;
    remote_link_init(&in, STDIN_FILENO, -1);
    struct timespec t0, t;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    while (!remote_link_next(&in, &f)) {
        struct pollfd p = {.fd = STDIN_FILENO, .events = POLLIN};
        clock_gettime(CLOCK_MONOTONIC, &t);
        int64_t left = HELLO_WAIT_MS - ((t.tv_sec - t0.tv_sec) * 1000 + (t.tv_nsec - t0.tv_nsec) / 1000000);
        if (in.closed || left <= 0 || poll(&p, 1, (int)left) <= 0) _exit(1);
        remote_link_read(&in);
    }
    char id[65], dir[BACKMUX_PATH_MAX];
    struct shim_start s;
    if (!parse_hello(&f, id, sizeof(id), &s)) gone("the shim there could not read the hello");
    /* $HOME resolved: backmux_mkdir_p_mode refuses a path through a symlink,
     * and $HOME may be reached through one, as /tmp is on macOS. */
    const char *home = getenv("HOME");
    char real[BACKMUX_PATH_MAX];
    if (home && *home && realpath(home, real)) home = real;
    if (!home || !*home || backmux_checked_snprintf(dir, sizeof(dir), "%s/.cache/backmux/remote/spool/%s", home, id) != 0)
        gone("the shim there has no home folder");
    umask(077);
    bool folder = chdir(dir) == 0;
    int fd = folder ? connect_here() : -1;
    if (fd < 0 && folder && errno != ECONNREFUSED && errno != ENOENT) gone("the shim's holder does not answer");
    if (fd < 0 && !s.argc) none_here();
    if (!folder && (backmux_mkdir_p_mode(dir, 0700) != 0 || chdir(dir) != 0)) gone("the shim there cannot make the process's folder");
    if (fd < 0 && folder) {
        /* A folder with no holder: its run ended without one (the machine
         * restarted, or the holder was stopped). What it kept is of a run
         * that cannot be finished; the new run starts clean. */
        DIR *d = opendir(".");
        for (struct dirent *e; d && (e = readdir(d)) != NULL;)
            if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..")) s.lost = true, (void)unlink(e->d_name);
        if (d) closedir(d);
    }
    if (fd < 0) fd = start_holder(&s);
    /* The hello and whatever came after it, as they arrived. */
    if (backmux_write_all(fd, in.ibuf, in.ilen) != 0) _exit(1);
    for (;;) {
        struct pollfd p[2] = {{.fd = STDIN_FILENO, .events = POLLIN}, {.fd = fd, .events = POLLIN}};
        if (poll(p, 2, -1) < 0) {
            if (errno == EINTR) continue;
            _exit(1);
        }
        if ((p[0].revents & (POLLIN | POLLHUP | POLLERR)) && !copy(STDIN_FILENO, fd)) _exit(0);
        if ((p[1].revents & (POLLIN | POLLHUP | POLLERR)) && !copy(fd, STDOUT_FILENO)) _exit(0);
    }
}
