/* Shared file adapter for local capture and remote spool replay. */
#include "record_internal.h"

static int io_append(void *ctx, const void *data, size_t len, uint64_t *offset_out) {
    int fd = *(int *)ctx;
    off_t at = lseek(fd, 0, SEEK_END);
    if (at < 0 || backmux_write_all(fd, data, len) != 0) return -1;
    *offset_out = (uint64_t)at;
    return 0;
}

static int io_read_at(void *ctx, uint64_t offset, void *data, size_t len) {
    int fd = *(int *)ctx;
    size_t got = 0;
    while (got < len) {
        ssize_t n = pread(fd, (char *)data + got, len - got, (off_t)(offset + got));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1; /* a short read is a failure: the bytes asked for are not there */
        got += (size_t)n;
    }
    return 0;
}

static int io_truncate(void *ctx, uint64_t new_size) { return ftruncate(*(int *)ctx, (off_t)new_size); }

static int io_size(void *ctx, uint64_t *size_out) {
    struct stat st;
    if (fstat(*(int *)ctx, &st) != 0) return -1;
    *size_out = (uint64_t)st.st_size;
    return 0;
}

static int io_flush(void *ctx) {
    (void)ctx; /* every append is a write(): nothing is held back here */
    return 0;
}

static int io_sync(void *ctx) { return fsync(*(int *)ctx); }

static th_io io_of(int *fd) {
    return (th_io){.ctx = fd, .append = io_append, .read_at = io_read_at, .truncate = io_truncate,
                   .size = io_size, .flush = io_flush, .sync = io_sync};
}

/* Preserve the entire set before releasing any name. The archive goes
 * last so an interrupted transfer cannot pair old screens with a fresh
 * timeline. The broker has exclusive ownership of this process record. */
static int preserve_recording(const char *path, const struct stat *archive) {
    static const char *const parts[] = {
        ".th6.tail", ".th6.closing", ".th6", ".th6.gap", ".pinot.gap", ".runs.gap", ".runs"
    };
    char dir[BACKMUX_PATH_MAX], saved[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s", path) != 0) return -1;
    char *slash = strrchr(dir, '/');
    const char *name = slash ? slash + 1 : dir;
    if (slash) *slash = 0;
    size_t len = strlen(name);
    if (len <= 5 || strcmp(name + len - 5, ".runs")) return -1;
    const char *parent = slash ? (*dir ? dir : "/") : ".";
    if (backmux_checked_snprintf(saved, sizeof(saved), "%s.saved.XXXXXX", path) != 0) return -1;
    int base = open(parent, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (base < 0) return -1;
    char files[sizeof(parts) / sizeof(parts[0])][ID_STR_LEN + 16];
    size_t count = 0;
    bool durable = false, moved = false;
    char chunks[ID_STR_LEN + 16];
    if (backmux_checked_snprintf(chunks, sizeof(chunks), "%.*s.pinot", (int)len - 5, name) != 0)
        return -1;
    int result = -1, dest = -1;
    if (!mkdtemp(saved)) goto done;
    dest = open(saved, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (dest < 0) goto done;

    for (size_t i = 0; i < sizeof(parts) / sizeof(parts[0]); ++i) {
        char *file = files[count];
        if (backmux_checked_snprintf(file, sizeof(files[0]), "%.*s%s", (int)len - 5, name, parts[i]) != 0)
            goto done;
        struct stat st;
        if (fstatat(base, file, &st, AT_SYMLINK_NOFOLLOW) < 0) {
            if (errno == ENOENT && strcmp(file, name)) continue;
            goto done;
        }
        if (!S_ISREG(st.st_mode)) goto done;
        if (!strcmp(file, name) && (st.st_dev != archive->st_dev || st.st_ino != archive->st_ino)) goto done;
        if (linkat(base, file, dest, file, 0) < 0) goto done;
        count++;
    }
    // Directories cannot be hard-linked. Keep the original run index linked
    // until the chunks and their saved index are durable in the same parent.
    if (renameat(base, chunks, dest, chunks) == 0) moved = true;
    else if (errno != ENOENT) goto done;
    if (fsync(dest) || fsync(base)) goto done;
    durable = true;
    for (size_t i = 0; i < count; ++i) {
        if (unlinkat(base, files[i], 0)) goto done;
    }
    result = fsync(base);
done:
    if (dest >= 0) {
        if (!durable && moved && renameat(dest, chunks, base, chunks) != 0) {
            // Leave the saved copy with its matching index intact.
            durable = true;
        }
        if (!durable) {
            while (count) {
                if (unlinkat(dest, files[--count], 0)) break;
            }
        } else if (geteuid() == 0 && archive->st_uid != 0 &&
            fchown(dest, archive->st_uid, archive->st_gid) != 0) result = -1;
        close(dest);
        if (!durable) (void)rmdir(saved);
    }
    close(base);
    return result;
}

int backmux_record_archive_open(const char *path, int *fd, struct th_writer **w, uint64_t *through, bool new_run) {
    *through = 0;
    *fd = open(path, O_RDWR | O_NONBLOCK | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    struct stat st;
    if (*fd < 0 || fstat(*fd, &st) != 0 || !S_ISREG(st.st_mode)) goto fail;
    th_io io = io_of(fd);
    int preserved = 0;
    if (st.st_size) {
        th_reader *reader = NULL;
        th_status status = th_reader_open(&reader, &io);
        if (status == TH_ERR_UNSUPPORTED) {
            if (!new_run || preserve_recording(path, &st)) goto fail;
            close(*fd);
            *fd = open(path, O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
            if (*fd < 0) goto fail;
            preserved = 1;
        } else if (status == TH_OK) {
            uint64_t first;
            if (th_reader_time_range(reader, &first, through) != TH_OK) *through = 0;
            th_reader_close(reader);
        }
    }
    if (th_runs_open(w, &io) == TH_OK) return preserved;
fail:
    if (*fd >= 0) close(*fd);
    *fd = -1;
    return -1;
}
