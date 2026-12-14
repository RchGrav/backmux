#include "backmux/config.h"
#include "backmux/core.h"

/* Each stream keeps its first gap until its media are purged. A failed
 * diagnostic must never redirect program output or stop the broker. */
int backmux_capture_gap(const char *log_path, const char *suffix, uint64_t through) {
    char path[BACKMUX_PATH_MAX], value[32];
    size_t len = log_path ? strlen(log_path) : 0;
    if (!len) return 0; /* The remote spool writer has no local store. */
    if (len <= 4 || strcmp(log_path + len - 4, ".log") ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s%s.gap", (int)len - 4, log_path, suffix) != 0) return -1;
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (fd < 0) {
        if (errno != EEXIST) return -1;
        struct stat st;
        return lstat(path, &st) == 0 && S_ISREG(st.st_mode) ? 0 : -1;
    }
    struct stat owner;
    if (geteuid() == 0 && lstat(log_path, &owner) == 0 && S_ISREG(owner.st_mode) && owner.st_uid != 0 &&
        fchown(fd, owner.st_uid, owner.st_gid) != 0) {
        close(fd);
        return -1;
    }
    int n = snprintf(value, sizeof(value), "%" PRIu64 "\n", through);
    int rc = backmux_write_all(fd, value, (size_t)n);
    if (rc == 0) rc = fsync(fd);
    return close(fd) == 0 ? rc : -1;
}
