#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/store.h"

void backmux_unlink_log_artifacts(const char *log_path) {
    static const char *const suffixes[] = {
        ".log", ".screen", ".altscreen", ".msgs", ".thst", ".th5", ".th5.tail",
        ".th5.closing", ".output", ".history", ".acp.queue", ".acp.queue.lock"
    };
    size_t len = strlen(log_path);
    if (len < 5 || strcmp(log_path + len - 4, ".log")) return;
    char path[BACKMUX_PATH_MAX];
    for (size_t i = 0; i < sizeof(suffixes) / sizeof(suffixes[0]); i++)
        if (backmux_checked_snprintf(path, sizeof(path), "%.*s%s", (int)(len - 4), log_path, suffixes[i]) == 0)
            unlink(path);
}

/* st_blocks reports allocated space in 512-byte units. */
int backmux_recording_disk_bytes(const struct backmux_store *store, uint64_t *bytes) {
    DIR *dir = opendir(store->log_dir);
    if (!dir) return -1;
    int fd = dirfd(dir);
    uint64_t total = 0;
    for (;;) {
        errno = 0;
        struct dirent *entry = readdir(dir);
        if (!entry) break;
        const char *name = entry->d_name;
        /* The archive, and the screens beside it. */
        if (strlen(name) <= ID_HEX_LEN || (strcmp(name + ID_HEX_LEN, ".thst") && strcmp(name + ID_HEX_LEN, ".th5"))) continue;
        char id[ID_STR_LEN];
        memcpy(id, name, ID_HEX_LEN);
        id[ID_HEX_LEN] = '\0';
        if (!backmux_valid_id(id)) continue;
        struct stat st;
        if (fstatat(fd, name, &st, AT_SYMLINK_NOFOLLOW) != 0) {
            if (errno == ENOENT) continue;
            break;
        }
        if (!S_ISREG(st.st_mode) || st.st_blocks <= 0) continue;
        uint64_t blocks = (uint64_t)st.st_blocks;
        if (blocks > (UINT64_MAX - total) / 512) {
            errno = EOVERFLOW;
            break;
        }
        total += blocks * 512;
    }
    int error = errno;
    closedir(dir);
    if (error) { errno = error; return -1; }
    *bytes = total;
    return 0;
}
