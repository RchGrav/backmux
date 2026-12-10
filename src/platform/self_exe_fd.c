/* platform/self_exe_fd.c - capture an O_RDONLY|O_CLOEXEC fd to the running
 * executable at startup on macOS so host-side helper spawns can verify
 * (dev, ino, size, ctime) and copy from the original binary even when running
 * from an agent-writable source tree. */
#include "backmux/config.h"
#include "backmux/platform.h"

#ifdef __APPLE__
#include <errno.h>
#include <fcntl.h>
#include <mach-o/dyld.h>
#include <sys/stat.h>
#include <unistd.h>

static int g_self_exe_fd = -1;
static int g_self_exe_errno = 0;
static struct stat g_self_exe_st;

void backmux_capture_self_exe_fd(void) {
    if (g_self_exe_fd >= 0) return;
    char path[BACKMUX_PATH_MAX];
    uint32_t sz = (uint32_t)sizeof(path);
    if (_NSGetExecutablePath(path, &sz) != 0) {
        g_self_exe_errno = ENAMETOOLONG;
        return;
    }
    int fd = open(path, O_RDONLY | O_CLOEXEC);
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
}

int backmux_get_self_exe_fd(struct stat *startup_st) {
    if (g_self_exe_fd < 0) return -1;
    if (startup_st) *startup_st = g_self_exe_st;
    return g_self_exe_fd;
}

int backmux_get_self_exe_errno(void) {
    return g_self_exe_errno ? g_self_exe_errno : EIO;
}
#else
void backmux_capture_self_exe_fd(void) {}

int backmux_get_self_exe_fd(struct stat *startup_st) {
    (void)startup_st;
    return -1;
}

int backmux_get_self_exe_errno(void) {
    return 0;
}
#endif
