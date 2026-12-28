#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/platform.h"
#include "backmux/core.h"
#include "backmux/app.h"

#if defined(BACKMUX_STATIC_LINK) && defined(__GLIBC__)
#include <nss.h>
#endif

/* A host NSS plug-in can load a second, incompatible libc into a static
 * program. Only the glibc static object needs explicit built-in providers.
 * Configure once, before Rust workers or libc lookups start. */
int backmux_platform_init_resolver(void) {
#if defined(BACKMUX_STATIC_LINK) && defined(__GLIBC__)
    if (__nss_configure_lookup("hosts", "files dns") != 0 ||
        __nss_configure_lookup("services", "files") != 0 ||
        __nss_configure_lookup("passwd", "files") != 0 ||
        __nss_configure_lookup("group", "files") != 0) return -1;
#endif
    return 0;
}

static int realpath_copy(const char *path, char *out, size_t n) {
    char *resolved = realpath(path, NULL);
    if (!resolved) return -1;
    int rc = backmux_checked_snprintf(out, n, "%s", resolved);
    free(resolved);
    return rc;
}

/* Copy a passwd field iff present; truncation is fatal (ENAMETOOLONG). */
static int copy_field(char *dst, size_t n, const char *src) {
    return (src && *src) ? backmux_checked_snprintf(dst, n, "%s", src) : 0;
}

int backmux_resolve_env_or_passwd_home(char *out, size_t cap) {
    if (!out || cap == 0) { errno = EINVAL; return -1; }
    out[0] = '\0';
    const char *env_home = getenv("HOME");
    if (env_home != NULL) {
        if (env_home[0] != '/') { errno = EINVAL; return -1; }
        return backmux_checked_snprintf(out, cap, "%s", env_home) == 0 ? 0 : -1;
    }
    struct backmux_passwd_entry pw;
    if (backmux_lookup_passwd_by_uid(geteuid(), &pw) == 0 && pw.home[0] == '/') {
        return backmux_checked_snprintf(out, cap, "%s", pw.home) == 0 ? 0 : -1;
    }
    errno = ENOENT;
    return -1;
}

const char *backmux_home_dir(char *out, size_t cap) {
    return backmux_resolve_env_or_passwd_home(out, cap) == 0 ? out : NULL;
}

int backmux_lookup_passwd_by_uid(uid_t uid, struct backmux_passwd_entry *out) {
    if (!out) { errno = EINVAL; return -1; }
    memset(out, 0, sizeof(*out));

    /* Query the platform account database, which can contain users absent
     * from /etc/passwd. Static builds use the file parser below. */
#if !defined(BACKMUX_STATIC_LINK)
    /* A statically linked glibc binary cannot load NSS modules reliably (and
     * the linker warns about it); that build reads /etc/passwd only. */
    struct passwd *pw = getpwuid(uid);
    if (pw && pw->pw_name && *pw->pw_name) {
        if (copy_field(out->name, sizeof(out->name), pw->pw_name) != 0 ||
            copy_field(out->home, sizeof(out->home), pw->pw_dir) != 0 ||
            copy_field(out->shell, sizeof(out->shell), pw->pw_shell) != 0) return -1;
        return 0;
    }
#endif

    FILE *fp = fopen("/etc/passwd", "r");
    if (!fp) return -1;
    char line[8192];
    while (fgets(line, sizeof(line), fp)) {
        line[strcspn(line, "\n")] = '\0';
        /* name:passwd:uid:gid:gecos:home:shell — require all seven fields. */
        char *fields[7] = {0}, *p = line;
        for (int i = 0; i < 7 && p; i++) {
            fields[i] = p;
            if ((p = strchr(p, ':'))) *p++ = '\0';
        }
        if (!fields[6] || !*fields[0] || !*fields[2]) continue;
        errno = 0;
        char *end = NULL;
        uintmax_t v = strtoumax(fields[2], &end, 10);
        if (errno != 0 || !end || *end != '\0' || (uintmax_t)(uid_t)v != v || (uid_t)v != uid) continue;
        int rc = copy_field(out->name, sizeof(out->name), fields[0]) |
                 copy_field(out->home, sizeof(out->home), fields[5]) |
                 copy_field(out->shell, sizeof(out->shell), fields[6]);
        fclose(fp);
        if (rc != 0) errno = ENAMETOOLONG;
        return rc != 0 ? -1 : 0;
    }
    fclose(fp);
    errno = ENOENT;
    return -1;
}

int backmux_resolve_binary_path(const char *argv0, char *out, size_t n) {
    if (!argv0 || !*argv0) { errno = EINVAL; return -1; }
    if (strchr(argv0, '/')) return realpath_copy(argv0, out, n);
    const char *path = getenv("PATH");
    if (!path || !*path) path = "/usr/local/bin:/usr/bin:/bin";
    for (const char *p = path;; p = strchr(p, ':') + 1) {
        const char *colon = strchr(p, ':');
        size_t len = colon ? (size_t)(colon - p) : strlen(p);
        if (len >= BACKMUX_PATH_MAX) { errno = ENAMETOOLONG; return -1; }
        char candidate[BACKMUX_PATH_MAX];
        if (len > 0 &&
            backmux_checked_snprintf(candidate, sizeof(candidate), "%.*s/%s", (int)len, p, argv0) == 0 &&
            access(candidate, X_OK) == 0 && realpath_copy(candidate, out, n) == 0) return 0;
        if (!colon) break;
    }
    errno = ENOENT;
    return -1;
}

/* An absolute spelling of path WITHOUT resolving symlinks: programs that find
 * their environment through their own path (a venv's python, busybox-style
 * multi-process binaries) must run under the name they were given. Leading
 * "./" segments are dropped; ".." stays for the kernel to resolve. */
static int absolute_copy(const char *path, const char *cwd, char *out, size_t n) {
    if (path[0] == '/') return backmux_checked_snprintf(out, n, "%s", path);
    while (path[0] == '.' && path[1] == '/') {
        path += 2;
        while (*path == '/') path++;
    }
    char here[BACKMUX_PATH_MAX];
    if (!cwd || !*cwd) {
        if (!getcwd(here, sizeof(here))) return -1;
        cwd = here;
    }
    size_t cl = strlen(cwd);
    return backmux_checked_snprintf(out, n, "%s%s%s", cwd, cl && cwd[cl - 1] == '/' ? "" : "/", *path ? path : ".");
}

int backmux_find_binary_path(const char *argv0, char *out, size_t n) {
    if (!argv0 || !*argv0) { errno = EINVAL; return -1; }
    if (strchr(argv0, '/')) {
        if (access(argv0, F_OK) != 0) return -1;
        return absolute_copy(argv0, NULL, out, n);
    }
    const char *path = getenv("PATH");
    if (!path || !*path) path = "/usr/local/bin:/usr/bin:/bin";
    /* A name that is on PATH but not executable is "permission denied"
     * (126), not "command not found" (127), when no later entry runs: what
     * a shell and execvp report, and what the same file reports by its
     * absolute path. Why: 127 sends the person looking for a missing
     * program when the fix is chmod. Only a file that is there counts: a
     * PATH directory this user cannot enter also answers EACCES, for a name
     * that is not in it (root's home on another user's PATH), and that is
     * still "not found", as bash reports it. */
    bool denied = false;
    for (const char *p = path;; p = strchr(p, ':') + 1) {
        const char *colon = strchr(p, ':');
        size_t len = colon ? (size_t)(colon - p) : strlen(p);
        if (len >= BACKMUX_PATH_MAX) { errno = ENAMETOOLONG; return -1; }
        char candidate[BACKMUX_PATH_MAX];
        if (len > 0 &&
            backmux_checked_snprintf(candidate, sizeof(candidate), "%.*s/%s", (int)len, p, argv0) == 0) {
            if (access(candidate, X_OK) == 0 && absolute_copy(candidate, NULL, out, n) == 0) return 0;
            struct stat st;
            if (errno == EACCES && stat(candidate, &st) == 0) denied = true;
        }
        if (!colon) break;
    }
    errno = denied ? EACCES : ENOENT;
    return -1;
}

int backmux_absolute_existing_path_from_cwd(const char *token, const char *cwd, char *out, size_t n) {
    if (!token || !*token || !out || n == 0) { errno = EINVAL; return -1; }
    char candidate[BACKMUX_PATH_MAX];
    if (absolute_copy(token, cwd, candidate, sizeof(candidate)) != 0) return -1;
    if (access(candidate, F_OK) != 0) return -1;
    return backmux_checked_snprintf(out, n, "%s", candidate);
}

int backmux_resolve_existing_path_from_cwd(const char *token, const char *cwd, char *out, size_t n) {
    if (!token || !*token || !out || n == 0) { errno = EINVAL; return -1; }
    char candidate[BACKMUX_PATH_MAX];
    if (token[0] != '/' && cwd && *cwd) {
        if (backmux_checked_snprintf(candidate, sizeof(candidate), "%s/%s", cwd, token) != 0) return -1;
        token = candidate;
    }
    return realpath_copy(token, out, n);
}

bool backmux_path_is_within_dir(const char *path, const char *dir) {
    char resolved_dir[BACKMUX_PATH_MAX];
    if (!path || !*path || !dir || !*dir || !realpath(dir, resolved_dir)) return false;
    size_t len = strlen(resolved_dir);
    while (len > 1 && resolved_dir[len - 1] == '/') resolved_dir[--len] = '\0';
    if (len == 1 && resolved_dir[0] == '/') return path[0] == '/'; /* everything is under / */
    return strcmp(path, resolved_dir) == 0 ||
           (strncmp(path, resolved_dir, len) == 0 && path[len] == '/');
}

int backmux_resolve_self_executable_path(const char *argv0, char *out, size_t n) {
    if (!out || n == 0) { errno = EINVAL; return -1; }
    out[0] = '\0';
    char self[BACKMUX_PATH_MAX], resolved[BACKMUX_PATH_MAX];
#if defined(__linux__)
    ssize_t got = readlink("/proc/self/exe", self, sizeof(self) - 1);
    if (got > 0) {
        self[got] = '\0';
        /* Once an install replaces the file under a running backmux, the
         * kernel names the running one "PATH (deleted)": text that runs
         * nothing. The file now at PATH is the one to run. Why that and not
         * the unnamed old file: it is the build the person just installed,
         * and a path that names nothing cannot be written into a process
         * record for a later recall. Nothing runnable at PATH: argv0, below. */
        static const char gone[] = " (deleted)";
        size_t len = (size_t)got, mark = sizeof(gone) - 1;
        bool replaced = len > mark && strcmp(self + len - mark, gone) == 0;
        if (replaced) self[len - mark] = '\0';
        if (!replaced || access(self, X_OK) == 0) return backmux_checked_snprintf(out, n, "%s", self);
    }
#elif defined(__APPLE__)
    uint32_t size = (uint32_t)sizeof(self);
    if (_NSGetExecutablePath(self, &size) == 0 && realpath(self, resolved))
        return backmux_checked_snprintf(out, n, "%s", resolved);
#endif
    if (argv0 && strchr(argv0, '/') && realpath(argv0, resolved))
        return backmux_checked_snprintf(out, n, "%s", resolved);
    errno = ENOENT;
    return -1;
}
