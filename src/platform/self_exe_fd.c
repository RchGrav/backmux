/* platform/self_exe_fd.c - capture an O_RDONLY|O_CLOEXEC fd and startup stat
 * of the running executable on macOS and Linux so host-side helper spawns and
 * broker launches detect in-place or rename replacements immediately. */
#include "backmux/config.h"
#include "backmux/platform.h"

#if defined(__APPLE__) || defined(__linux__)
#include <errno.h>
#include <fcntl.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#ifdef __APPLE__
#include <mach-o/dyld.h>
#endif

static int g_self_exe_fd = -1;
static int g_self_exe_errno = 0;
static struct stat g_self_exe_st;
static char g_self_exe_path[BACKMUX_PATH_MAX];

static bool stat_matches_startup(const struct stat *cur) {
    if (!S_ISREG(cur->st_mode)) return false;
    if (cur->st_dev != g_self_exe_st.st_dev ||
        cur->st_ino != g_self_exe_st.st_ino ||
        cur->st_size != g_self_exe_st.st_size) {
        return false;
    }
#ifdef __APPLE__
    return cur->st_ctimespec.tv_sec == g_self_exe_st.st_ctimespec.tv_sec &&
           cur->st_ctimespec.tv_nsec == g_self_exe_st.st_ctimespec.tv_nsec;
#else
    return cur->st_ctim.tv_sec == g_self_exe_st.st_ctim.tv_sec &&
           cur->st_ctim.tv_nsec == g_self_exe_st.st_ctim.tv_nsec;
#endif
}

void backmux_capture_self_exe_fd(void) {
    if (g_self_exe_fd >= 0) return;
    char path[BACKMUX_PATH_MAX];
#ifdef __APPLE__
    uint32_t sz = (uint32_t)sizeof(path);
    if (_NSGetExecutablePath(path, &sz) != 0) {
        g_self_exe_errno = ENAMETOOLONG;
        return;
    }
    int fd = open(path, O_RDONLY | O_CLOEXEC);
#else
    ssize_t n = readlink("/proc/self/exe", path, sizeof(path) - 1);
    if (n <= 0 || (size_t)n >= sizeof(path)) {
        g_self_exe_errno = errno ? errno : ENAMETOOLONG;
        return;
    }
    path[n] = '\0';
    int fd = open("/proc/self/exe", O_RDONLY | O_CLOEXEC);
#endif
    if (fd < 0) {
        g_self_exe_errno = errno ? errno : EACCES;
        return;
    }
    struct stat st;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode)) {
        g_self_exe_errno = errno ? errno : EINVAL;
        close(fd);
        return;
    }
    g_self_exe_fd = fd;
    g_self_exe_st = st;
    g_self_exe_errno = 0;
    snprintf(g_self_exe_path, sizeof(g_self_exe_path), "%s", path);
}

int backmux_get_self_exe_fd(struct stat *startup_st) {
    if (g_self_exe_fd < 0) return -1;
    if (startup_st) *startup_st = g_self_exe_st;
    return g_self_exe_fd;
}

int backmux_get_self_exe_errno(void) {
    return g_self_exe_errno ? g_self_exe_errno : EIO;
}

bool backmux_self_exe_unchanged(void) {
    if (g_self_exe_fd < 0 || !g_self_exe_path[0]) return true;
    struct stat st;
    if (stat(g_self_exe_path, &st) != 0 || !stat_matches_startup(&st)) return false;
    if (fstat(g_self_exe_fd, &st) != 0 || !stat_matches_startup(&st)) return false;
    return true;
}
#else
void backmux_capture_self_exe_fd(void) {}
int backmux_get_self_exe_fd(struct stat *startup_st) { (void)startup_st; return -1; }
int backmux_get_self_exe_errno(void) { return 0; }
bool backmux_self_exe_unchanged(void) { return true; }
#endif
