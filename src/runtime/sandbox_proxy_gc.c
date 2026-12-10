/* runtime/sandbox_proxy_gc.c - stale sandbox dir and short socket pointer GC. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/runtime_internal.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#if defined(__linux__) || defined(__APPLE__)

void backmux_sandbox_remove_dir_tree(const char *dir) {
    DIR *d = opendir(dir);
    if (!d) {
        (void)unlink(dir);
        return;
    }
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL) {
        if (!strcmp(ent->d_name, ".") || !strcmp(ent->d_name, "..")) continue;
        char child[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(child, sizeof(child), "%s/%s", dir, ent->d_name) != 0) continue;
        struct stat st;
        if (lstat(child, &st) == 0 && S_ISDIR(st.st_mode)) {
            backmux_sandbox_remove_dir_tree(child);
        } else {
            (void)unlink(child);
        }
    }
    closedir(d);
    (void)rmdir(dir);
}

static bool parse_u64_line(const char *s, unsigned long long *out) {
    if (!s || !s[0] || s[0] < '0' || s[0] > '9') return false;
    char *end = NULL;
    errno = 0;
    unsigned long long v = strtoull(s, &end, 10);
    if (errno != 0 || !end || *end != '\0') return false;
    *out = v;
    return true;
}

static void gc_short_sock_pointer(const char *ptr_path) {
    struct stat st;
    if (lstat(ptr_path, &st) != 0 || !S_ISREG(st.st_mode) ||
        st.st_uid != geteuid() || st.st_size <= 0 || st.st_size >= 256) return;
    int fd = open(ptr_path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return;
    char buf[256];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (n <= 0) return;
    buf[n] = '\0';
    char *nl1 = strchr(buf, '\n');
    if (!nl1) return;
    *nl1 = '\0';
    char *line2 = nl1 + 1;
    char *nl2 = strchr(line2, '\n');
    if (!nl2) return;
    *nl2 = '\0';
    char *line3 = nl2 + 1;
    char *nl3 = strchr(line3, '\n');
    if (nl3) *nl3 = '\0';
    unsigned long long exp_dev = 0, exp_ino = 0;
    if (!parse_u64_line(line2, &exp_dev) || !parse_u64_line(line3, &exp_ino)) return;
    char parent[256];
    snprintf(parent, sizeof(parent), "%s", buf);
    char *sl = strrchr(parent, '/');
    if (!sl || sl == parent) return;
    *sl = '\0';
    char *base = strrchr(parent, '/');
    if (!base || strncmp(base + 1, "bmpx.", 5) != 0) return;
    uid_t me = geteuid();
    struct stat dst, sst;
    if (lstat(parent, &dst) != 0 || !S_ISDIR(dst.st_mode) ||
        dst.st_uid != me || (dst.st_mode & 0777) != 0700) return;
    if (lstat(buf, &sst) != 0 || !S_ISSOCK(sst.st_mode) || sst.st_uid != me ||
        (unsigned long long)sst.st_dev != exp_dev ||
        (unsigned long long)sst.st_ino != exp_ino) return;
    backmux_sandbox_remove_dir_tree(parent);
}

/* Remove stale <store>/sandbox/<id>.* directories whose flock is no longer held
 * and whose mtime is at least 60 seconds old (avoiding concurrent startup races). */
void backmux_sandbox_gc_stale_dirs(const char *store_base) {
    char root[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(root, sizeof(root), "%s/sandbox", store_base) != 0) return;
    DIR *d = opendir(root);
    if (!d) return;
    time_t now = time(NULL);
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL) {
        if (ent->d_name[0] == '.') continue;
        char dir_path[BACKMUX_PATH_MAX], lock_path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dir_path, sizeof(dir_path), "%s/%s", root, ent->d_name) != 0 ||
            backmux_checked_snprintf(lock_path, sizeof(lock_path), "%s/lock", dir_path) != 0) {
            continue;
        }
        struct stat st;
        if (lstat(dir_path, &st) != 0 || !S_ISDIR(st.st_mode)) continue;
        if (now > 0 && (st.st_mtime > now || (now - st.st_mtime) < 60)) continue;
        int lfd = open(lock_path, O_RDWR | O_NOFOLLOW | O_CLOEXEC);
        if (lfd < 0) continue;
        if (flock(lfd, LOCK_EX | LOCK_NB) == 0) {
            char sock_p[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(sock_p, sizeof(sock_p), "%s/bridge/proxy.sock", dir_path) == 0) {
                gc_short_sock_pointer(sock_p);
            }
            if (backmux_checked_snprintf(sock_p, sizeof(sock_p), "%s/ctl.sock", dir_path) == 0) {
                gc_short_sock_pointer(sock_p);
            }
            backmux_sandbox_remove_dir_tree(dir_path);
        }
        close(lfd);
    }
    closedir(d);
}

#else
void backmux_sandbox_remove_dir_tree(const char *dir) { (void)dir; }
void backmux_sandbox_gc_stale_dirs(const char *store_base) { (void)store_base; }
#endif
