#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/mount.h>

/* Pin every layer through the mount call. Paths may contain overlay option
 * delimiters. The mount lives only in the caller's private namespace. */
int backmux_sandbox_stage_mount(const char *source, const char *dir, const char *dst,
                                char *err, size_t cap) {
    int flags = O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC | O_PATH;
    int root = open(dir, flags);
    int lower = open(source, flags);
    int upper = openat(root, "upper", flags);
    int work = openat(root, "work", flags);
    int rc = -1;
    if (root >= 0 && lower >= 0 && upper >= 0 && work >= 0 &&
        backmux_sandbox_mkdir_p(dst, 0700) == 0) {
        char opts[256];
        snprintf(opts, sizeof(opts),
                 "lowerdir=/proc/self/fd/%d,upperdir=/proc/self/fd/%d,workdir=/proc/self/fd/%d,"
                 "userxattr,index=off,metacopy=off,redirect_dir=nofollow,xino=off",
                 lower, upper, work);
        rc = mount("overlay", dst, "overlay", MS_NOSUID | MS_NODEV, opts);
    }
    if (rc) backmux_sandbox_set_err(err, cap, "Cannot mount the project overlay: %s", strerror(errno));
    if (root >= 0) close(root);
    if (lower >= 0) close(lower);
    if (upper >= 0) close(upper);
    if (work >= 0) close(work);
    return rc;
}
#else
typedef int backmux_stage_unused_t;
#endif
