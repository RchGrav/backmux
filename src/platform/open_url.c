/* platform/open_url.c - open a web address in the person's browser: a link
 * clicked in a pane, and a sign-in page.
 *
 * WSL: Windows opens it, through interop, by the full path of rundll32's
 * URL handler under /mnt/c. Windows is not looked up on PATH: it is often
 * kept out of it (appendWindowsPath=false). rundll32 takes the address as one
 * argument, so the & of a sign-in address reaches the browser as it is; cmd's
 * start would read it as a command separator. macOS: /usr/bin/open. Other
 * systems: xdg-open from PATH. No shell runs in any case. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/platform.h"
#include <sys/wait.h>

#define WSL_OPENER "/mnt/c/Windows/System32/rundll32.exe"

static bool on_wsl(void) {
    bool has_interop = getenv("WSL_INTEROP") != NULL ||
                       access("/proc/sys/fs/binfmt_misc/WSLInterop", F_OK) == 0 ||
                       access("/proc/sys/fs/binfmt_misc/WSLInterop-late", F_OK) == 0;
    if (!has_interop) return false;
    char buf[256] = "";
    FILE *f = fopen("/proc/version", "re");
    if (!f) f = fopen("/proc/sys/kernel/osrelease", "re");
    if (!f) return false;
    bool wsl = fgets(buf, sizeof(buf), f) && (strstr(buf, "microsoft") || strstr(buf, "Microsoft") || strstr(buf, "WSL"));
    fclose(f);
    return wsl;
}

bool backmux_url_openable(const char *url) {
    if (!url || (strncmp(url, "https://", 8) != 0 && strncmp(url, "http://", 7) != 0)) return false;
    size_t n = strlen(url);
    if (n > 8192 || n < 9) return false;
    for (const unsigned char *c = (const unsigned char *)url; *c; c++)
        if (*c <= ' ' || *c == 0x7f || *c == '"' || *c == '\'' || *c == '<' || *c == '>' || *c == '`') return false;
    return true;
}

int backmux_open_url(const char *url) {
    if (!backmux_url_openable(url)) {
        errno = EINVAL;
        return -1;
    }
#ifdef BACKMUX_TESTING
    /* the suite opens no browser: the address goes to a file it reads, unless
     * BACKMUX_TEST_OPENER_EXEC=1 exercises the production fork+exec opener path
     * against a stub xdg-open on PATH (never opening a real browser). */
    bool exec_stub = getenv("BACKMUX_TEST_OPENER_EXEC") != NULL;
    if (!exec_stub) {
        const char *log = getenv("BACKMUX_TEST_OPENED");
        if (!log) return 0;
        FILE *f = fopen(log, "ae");
        if (!f) return -1;
        fprintf(f, "%s\n", url);
        return fclose(f);
    }
#endif
    const char *argv[4] = {NULL, NULL, NULL, NULL};
    bool use_wsl = on_wsl();
#ifdef BACKMUX_TESTING
    if (exec_stub) use_wsl = false;
#endif
    if (use_wsl) {
        if (access(WSL_OPENER, X_OK) != 0) {
            errno = ENOENT; /* no Windows interop */
            return -1;
        }
        argv[0] = WSL_OPENER, argv[1] = "url.dll,FileProtocolHandler", argv[2] = url;
    } else {
#if defined(__APPLE__)
        argv[0] = "/usr/bin/open", argv[1] = url;
#else
        argv[0] = "xdg-open", argv[1] = url;
#endif
    }
    /* exec's failure comes back over a close-on-exec pipe; the opener runs
     * as a grandchild, in a session of its own, so nothing waits for it */
    int report[2];
    if (pipe(report) != 0) return -1;
    (void)fcntl(report[0], F_SETFD, FD_CLOEXEC);
    (void)fcntl(report[1], F_SETFD, FD_CLOEXEC);
    pid_t pid = fork();
    if (pid < 0) {
        close(report[0]), close(report[1]);
        return -1;
    }
    if (pid == 0) {
        close(report[0]);
        if (fork() != 0) _exit(0);
        setsid();
        /* Clear BROWSER so xdg-open cannot loop back into a browser shim. */
        unsetenv("BROWSER");
        int null = open("/dev/null", O_RDWR);
        if (null >= 0) dup2(null, STDIN_FILENO), dup2(null, STDOUT_FILENO), dup2(null, STDERR_FILENO);
        execvp(argv[0], (char *const *)argv);
        int e = errno;
        (void)!write(report[1], &e, sizeof(e));
        _exit(127);
    }
    close(report[1]);
    int status;
    while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
    int e = 0;
    ssize_t got;
    do got = read(report[0], &e, sizeof(e)); while (got < 0 && errno == EINTR);
    close(report[0]);
    if (got == (ssize_t)sizeof(e)) {
        errno = e;
        return -1;
    }
    return 0;
}
