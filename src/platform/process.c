#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/platform.h"
#include "backmux/core.h"
#include <arpa/inet.h>

#if defined(__APPLE__)
#include <mach/mach.h>
#include <mach/mach_time.h>

static int mac_kinfo_pid(pid_t pid, struct kinfo_proc *kp) {
    int mib[4] = {CTL_KERN, KERN_PROC, KERN_PROC_PID, pid};
    size_t len = sizeof(*kp);
    memset(kp, 0, sizeof(*kp));
    return (sysctl(mib, 4, kp, &len, NULL, 0) != 0 || len == 0) ? -1 : 0;
}

int backmux_proc_read_ids(pid_t pid, pid_t *pgid_out, pid_t *sid_out, char *state_out) {
    struct kinfo_proc kp;
    if (mac_kinfo_pid(pid, &kp) != 0) return -1;
    if (pgid_out) *pgid_out = kp.kp_eproc.e_pgid;
    if (sid_out) { pid_t s = getsid(pid); *sid_out = s > 0 ? s : 0; }
    if (state_out) {
        unsigned char st = kp.kp_proc.p_stat;
        *state_out = st == SZOMB ? 'Z' : st == SSTOP ? 'T' : st == SRUN ? 'R' : 'S';
    }
    return 0;
}
/* CPU time in clock ticks (as /proc gives it, so callers divide by
 * _SC_CLK_TCK alike) and resident memory, from proc_pid_rusage. Its times
 * are Mach absolute time, which is nanoseconds only on Intel: the timebase
 * converts them (on Apple silicon one unit is 125/3 ns). */
int backmux_proc_read_cpu_rss(pid_t pid, uint64_t *cpu, uint64_t *rss) {
    struct rusage_info_v2 ri;
    if (proc_pid_rusage(pid, RUSAGE_INFO_V2, (rusage_info_t *)&ri) != 0) return -1;
    if (cpu) {
        static mach_timebase_info_data_t tb;
        if (tb.denom == 0 && mach_timebase_info(&tb) != KERN_SUCCESS) return -1;
        long hz = sysconf(_SC_CLK_TCK);
        uint64_t ns = (ri.ri_user_time + ri.ri_system_time) * tb.numer / (tb.denom ? tb.denom : 1);
        *cpu = ns / (1000000000ull / (uint64_t)(hz > 0 ? hz : 100));
    }
    if (rss) *rss = ri.ri_resident_size;
    return 0;
}
int backmux_proc_fd_target(pid_t pid, int fd, char *out, size_t n) {
    (void)pid; (void)fd; (void)out; (void)n;
    return -1;
}
int backmux_proc_socket_inodes(pid_t pid, int (*cb)(unsigned long long, void *), void *ctx, bool *denied) {
    (void)pid; (void)cb; (void)ctx; (void)denied;
    return 0;
}
int backmux_scan_listening_sockets(const unsigned long long *inodes, size_t count,
                                int (*cb)(const char *, void *), void *ctx) {
    (void)inodes; (void)count; (void)cb; (void)ctx;
    return 0;
}
#else /* /proc-shaped platforms */

/* Read a small pseudo-file whole; empty reads as EIO (/proc never yields an
 * empty stat for a live process). */
static ssize_t read_small_file(const char *path, char *buf, size_t n) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    ssize_t r;
    do r = read(fd, buf, n - 1); while (r < 0 && errno == EINTR);
    int saved = errno;
    close(fd);
    if (r <= 0) { errno = r < 0 ? saved : EIO; return -1; }
    buf[r] = '\0';
    return r;
}

/* THE /proc/<pid>/stat extractor: load the file and return the fields after
 * "(comm) ", where token 0 is the run state, 2 pgid, 3 sid, 11 utime,
 * 12 stime, 19 starttime. */
static int proc_stat_fields(pid_t pid, char *buf, size_t n, char **fields) {
    char path[64];
    snprintf(path, sizeof(path), "/proc/%ld/stat", (long)pid);
    if (read_small_file(path, buf, n) < 0) return -1;
    char *rp = strrchr(buf, ')');
    if (!rp || rp[1] != ' ' || !rp[2]) { errno = EINVAL; return -1; }
    *fields = rp + 2;
    return 0;
}

static const char *nth_field(const char *fields, int idx) {
    for (; idx > 0 && fields; idx--) {
        fields = strchr(fields, ' ');
        if (fields) fields++;
    }
    return fields && *fields ? fields : NULL;
}

static int read_ids(pid_t pid, pid_t *pgid_out, pid_t *sid_out, char *state_out,
                    backmux_relation_fn emit, void *ctx) {
    char buf[4096], *f;
    if (proc_stat_fields(pid, buf, sizeof(buf), &f) != 0) return -1;
    const char *pg = nth_field(f, 2), *sd = nth_field(f, 3);
    if (!pg || !sd) { errno = EINVAL; return -1; }
    if (pgid_out) *pgid_out = (pid_t)strtol(pg, NULL, 10);
    if (sid_out) *sid_out = (pid_t)strtol(sd, NULL, 10);
    if (state_out) *state_out = f[0];
    if (emit && f[0] != 'Z') {
        char *lp = strchr(buf, '(');
        if (!lp || lp >= f - 2) { errno = EINVAL; return -1; }
        f[-2] = '\0';
        emit(ctx, pid, (pid_t)strtol(nth_field(f, 1), NULL, 10), *pgid_out, *sid_out, lp + 1);
    }
    return 0;
}

int backmux_proc_read_ids(pid_t pid, pid_t *pgid_out, pid_t *sid_out, char *state_out) {
    return read_ids(pid, pgid_out, sid_out, state_out, NULL, NULL);
}

int backmux_proc_read_cpu_rss(pid_t pid, uint64_t *cpu_ticks_out, uint64_t *rss_bytes_out) {
    char buf[4096];
    if (cpu_ticks_out) {
        char *f;
        if (proc_stat_fields(pid, buf, sizeof(buf), &f) != 0) return -1;
        const char *ut = nth_field(f, 11), *st = nth_field(f, 12);
        if (!ut || !st) return -1;
        *cpu_ticks_out = strtoull(ut, NULL, 10) + strtoull(st, NULL, 10);
    }
    if (rss_bytes_out) {
        char path[64];
        snprintf(path, sizeof(path), "/proc/%ld/statm", (long)pid);
        if (read_small_file(path, buf, sizeof(buf)) < 0) return -1;
        /* statm: "size resident shared ..." in pages; resident is field 2. */
        unsigned long long size_pages = 0, resident_pages = 0;
        if (sscanf(buf, "%llu %llu", &size_pages, &resident_pages) != 2) return -1;
        long page = sysconf(_SC_PAGESIZE);
        *rss_bytes_out = (uint64_t)resident_pages * (uint64_t)(page > 0 ? page : 4096);
    }
    return 0;
}

int backmux_proc_fd_target(pid_t pid, int fd, char *out, size_t n) {
    char path[64], target[BACKMUX_PATH_MAX];
    snprintf(path, sizeof(path), "/proc/%ld/fd/%d", (long)pid, fd);
    ssize_t got = readlink(path, target, sizeof(target) - 1);
    if (got < 0) return -1;
    target[got] = '\0';
    /* A held process's captured stdout/stderr point at Backmux's own capture pipe;
     * report the plumbing by its role, not its ephemeral inode. */
    snprintf(out, n, "%s", strncmp(target, "pipe:", 5) == 0 ? "pipe:backmux" : target);
    return 0;
}

int backmux_proc_socket_inodes(pid_t pid, int (*cb)(unsigned long long, void *), void *ctx, bool *denied) {
    char fd_dir[64];
    snprintf(fd_dir, sizeof(fd_dir), "/proc/%ld/fd", (long)pid);
    DIR *d = opendir(fd_dir);
    if (!d) {
        if (errno == EACCES || errno == EPERM) {
            if (denied) *denied = true;
            return 0;
        }
        return errno == ENOENT ? 0 : -1;
    }
    const struct dirent *e;
    while ((e = readdir(d))) {
        char fd_path[128], target[256];
        unsigned long long inode = 0;
        if (!isdigit((unsigned char)e->d_name[0]) ||
            backmux_checked_snprintf(fd_path, sizeof(fd_path), "%s/%s", fd_dir, e->d_name) != 0) continue;
        ssize_t nr = readlink(fd_path, target, sizeof(target) - 1);
        if (nr < 0) {
            if (errno == ENOENT) continue;
            if (errno == EACCES || errno == EPERM) {
                if (denied) *denied = true;
                continue;
            }
            closedir(d);
            return -1;
        }
        target[nr] = '\0';
        if (sscanf(target, "socket:[%llu]", &inode) == 1 && cb(inode, ctx) != 0) { closedir(d); return -1; }
    }
    closedir(d);
    return 0;
}

/* /proc prints the address's 32-bit word as the host reads it: its bytes in
 * memory are the address in network order, on either endianness. */
static void ipv4_from_proc_hex(const char *hex, char out[48]) {
    uint32_t v = (uint32_t)strtoul(hex, NULL, 16);
    unsigned char b[4];
    memcpy(b, &v, sizeof(b));
    snprintf(out, 48, "%u.%u.%u.%u", b[0], b[1], b[2], b[3]);
}

/* /proc renders an IPv6 address as four 32-bit words, each printed in host
 * byte order. Reassemble the 16 raw bytes and let inet_ntop compress them. */
static void ipv6_from_proc_hex(const char *hex, char out[48]) {
    unsigned char bytes[16] = {0};
    char chunk[9], addr[INET6_ADDRSTRLEN];
    if (strlen(hex) < 32) { snprintf(out, 48, "[::]"); return; }
    for (int w = 0; w < 4; w++) {
        memcpy(chunk, hex + w * 8, 8);
        chunk[8] = '\0';
        uint32_t word = (uint32_t)strtoul(chunk, NULL, 16);
        memcpy(bytes + w * 4, &word, 4);
    }
    snprintf(out, 48, "[%s]", inet_ntop(AF_INET6, bytes, addr, sizeof(addr)) ? addr : "::");
}

static bool inode_listed(const unsigned long long *inodes, size_t count, unsigned long long inode) {
    for (size_t i = 0; i < count; i++)
        if (inodes[i] == inode) return true;
    return false;
}

static int scan_proc_net_file(const char *path, const char *proto, bool is_tcp, bool is_v6,
                              const unsigned long long *inodes, size_t count,
                              int (*cb)(const char *, void *), void *ctx) {
    FILE *f = fopen(path, "r");
    char line[1024];
    if (!f) return is_v6 && errno == ENOENT ? 0 : -1;
    if (!fgets(line, sizeof(line), f)) { fclose(f); return -1; } /* header line */
    while (fgets(line, sizeof(line), f)) {
        char *fields[16] = {0}, *save = NULL;
        int nf = 0;
        for (char *tok = strtok_r(line, " \t\r\n", &save); tok && nf < 16;
             tok = strtok_r(NULL, " \t\r\n", &save))
            fields[nf++] = tok;
        if (nf <= 9) continue;
        /* Include TCP listeners and bound, unconnected UDP sockets. Exclude
         * connected sockets; this view reports local endpoints, not peers. */
        if (is_tcp && strcmp(fields[3], "0A") != 0) continue;
        if (!is_tcp) {
            const char *rem_port = strchr(fields[2], ':');
            if (rem_port && strtoul(rem_port + 1, NULL, 16) != 0) continue;
        }
        if (!inode_listed(inodes, count, strtoull(fields[9], NULL, 10))) continue;
        char addr_hex[64] = {0}, port_hex[16] = {0}, host[48] = {0}, entry[80] = {0};
        if (sscanf(fields[1], "%63[^:]:%15s", addr_hex, port_hex) != 2) continue;
        unsigned long port = strtoul(port_hex, NULL, 16);
        if (port == 0) continue;
        (is_v6 ? ipv6_from_proc_hex : ipv4_from_proc_hex)(addr_hex, host);
        snprintf(entry, sizeof(entry), "%s:%lu/%s", host, port, proto);
        if (cb(entry, ctx) != 0) { fclose(f); return 1; }
    }
    int rc = ferror(f) ? -1 : 0;
    fclose(f);
    return rc;
}

int backmux_scan_listening_sockets(const unsigned long long *inodes, size_t count,
                                int (*cb)(const char *, void *), void *ctx) {
    static const struct { const char *path, *proto; bool tcp, v6; } tables[4] = {
        {"/proc/net/tcp", "tcp", true, false},   {"/proc/net/tcp6", "tcp", true, true},
        {"/proc/net/udp", "udp", false, false},  {"/proc/net/udp6", "udp", false, true},
    };
    int result = 0;
    for (size_t i = 0; i < 4; i++) {
        int rc = scan_proc_net_file(tables[i].path, tables[i].proto, tables[i].tcp, tables[i].v6,
                                    inodes, count, cb, ctx);
        if (rc > 0) return rc;
        if (rc < 0) result = -1;
    }
    return result;
}

#endif

int backmux_read_proc_stat_tokens(pid_t pid, char *state_out, uint64_t *starttime_out) {
#if defined(__APPLE__)
    struct kinfo_proc kp;
    if (mac_kinfo_pid(pid, &kp) != 0) return -1;
    if (starttime_out) {
        struct timeval tv = kp.kp_proc.p_starttime;
        if (tv.tv_sec == 0 && tv.tv_usec == 0) return -1;
        *starttime_out = (uint64_t)tv.tv_sec * 1000000ULL + (uint64_t)tv.tv_usec;
    }
    if (state_out) *state_out = kp.kp_proc.p_stat == SZOMB ? 'Z' : '?';
#else
    char buf[4096], *f;
    if (proc_stat_fields(pid, buf, sizeof(buf), &f) != 0) return -1;
    if (starttime_out) {
        const char *tok = nth_field(f, 19);
        char *end = NULL;
        errno = 0;
        unsigned long long parsed = tok ? strtoull(tok, &end, 10) : 0;
        if (!tok || end == tok || errno != 0) return -1;
        *starttime_out = parsed;
    }
    if (state_out) *state_out = f[0];
#endif
    return 0;
}

int backmux_proc_exe_path(pid_t pid, char *out, size_t size) {
#if defined(__APPLE__)
    char path[PROC_PIDPATHINFO_MAXSIZE];
    if (proc_pidpath(pid, path, sizeof(path)) <= 0) return -1;
    return backmux_checked_snprintf(out, size, "%s", path);
#else
    char link[64];
    snprintf(link, sizeof(link), "/proc/%ld/exe", (long)pid);
    ssize_t count = readlink(link, out, size);
    if (count < 0) return -1;
    if ((size_t)count == size) {
        errno = ENAMETOOLONG;
        return -1;
    }
    out[count] = '\0';
    return 0;
#endif
}

int backmux_read_proc_exe(pid_t pid, uint64_t *dev, uint64_t *ino) {
    struct stat st;
#if defined(__APPLE__)
    char path[PROC_PIDPATHINFO_MAXSIZE];
    if (proc_pidpath(pid, path, sizeof(path)) <= 0) return -1;
#else
    char path[64];
    snprintf(path, sizeof(path), "/proc/%ld/exe", (long)pid);
#endif
    if (stat(path, &st) != 0) return -1;
    *dev = (uint64_t)st.st_dev;
    *ino = (uint64_t)st.st_ino;
    return 0;
}

/* THE process-table walk. cb sees every visible process (zombie flagged) and
 * a nonzero return stops the walk (and is returned). rc -1: the table itself
 * was unreadable. *denied is set when a process's ids were unreadable. */
typedef int (*process_fn)(pid_t, pid_t, pid_t, bool, void *);
static int walk_processes(process_fn cb, backmux_relation_fn emit, void *ctx, bool *denied) {
    int rc = 0;
#if defined(__APPLE__)
    int mib[3] = {CTL_KERN, KERN_PROC, KERN_PROC_ALL};
    size_t len = 0;
    (void)denied;
    if (sysctl(mib, 3, NULL, &len, NULL, 0) != 0) return -1;
    struct kinfo_proc *procs = malloc(len ? len : sizeof(*procs));
    if (!procs) return -1;
    if (sysctl(mib, 3, procs, &len, NULL, 0) != 0) { free(procs); return -1; }
    size_t nprocs = len / sizeof(procs[0]);
    for (size_t i = 0; rc == 0 && i < nprocs; i++) {
        pid_t pid = procs[i].kp_proc.p_pid;
        if (pid <= 0) continue;
        pid_t sid = getsid(pid);
        bool zombie = procs[i].kp_proc.p_stat == SZOMB;
        if (cb) rc = cb(pid, procs[i].kp_eproc.e_pgid, sid, zombie, ctx);
        else if (!zombie) {
            if (sid < 0 && denied) *denied = true;
            emit(ctx, pid, procs[i].kp_eproc.e_ppid, procs[i].kp_eproc.e_pgid, sid, procs[i].kp_proc.p_comm);
        }
    }
    free(procs);
#else
    DIR *d = opendir("/proc");
    if (!d) return -1;
    const struct dirent *e;
    while (rc == 0 && (e = readdir(d))) {
        char *end = NULL;
        long pid = strtol(e->d_name, &end, 10);
        if (end == e->d_name || *end != '\0' || pid <= 0) continue;
        pid_t pgid = 0, sid = 0;
        char state = 0;
        if (read_ids((pid_t)pid, &pgid, &sid, &state, emit, ctx) != 0) {
            if (errno == EACCES && denied) *denied = true;
            continue;
        }
        if (cb) rc = cb((pid_t)pid, pgid, sid, state == 'Z', ctx);
    }
    closedir(d);
#endif
    return rc;
}

static int for_each_process(process_fn cb, void *ctx, bool *denied) {
    return walk_processes(cb, NULL, ctx, denied);
}

int backmux_process_relations(backmux_relation_fn emit, void *ctx, bool *denied) {
    return walk_processes(NULL, emit, ctx, denied);
}

struct group_scan { pid_t pgid, sid; bool any, live; int count; };

static int liveness_cb(pid_t pid, pid_t pgid, pid_t sid, bool zombie, void *ctx) {
    struct group_scan *g = ctx;
    (void)pid;
    if (pgid != g->pgid || sid != g->sid) return 0;
    g->any = true;
    if (!zombie) g->live = true;
    return g->live ? 1 : 0;
}

enum group_liveness backmux_group_session_liveness(pid_t pgid, pid_t sid) {
    if (pgid <= 1 || sid <= 0) return GROUP_SCAN_ERROR;
    struct group_scan g = {pgid, sid, false, false, 0};
    if (for_each_process(liveness_cb, &g, NULL) < 0) return GROUP_SCAN_ERROR;
    if (g.live) return GROUP_LIVE;
    return g.any ? GROUP_ZOMBIE_ONLY : GROUP_EMPTY;
}

struct session_scan { pid_t sid, self; bool any, live; };

static int session_liveness_cb(pid_t pid, pid_t pgid, pid_t sid, bool zombie, void *ctx) {
    struct session_scan *s = ctx;
    (void)pgid;
    if (sid != s->sid || pid == s->self) return 0;
    s->any = true;
    if (!zombie) s->live = true;
    return s->live ? 1 : 0;
}

enum group_liveness backmux_session_liveness(pid_t sid) {
    if (sid <= 0) return GROUP_SCAN_ERROR;
    struct session_scan s = {sid, getpid(), false, false};
    if (for_each_process(session_liveness_cb, &s, NULL) < 0) return GROUP_SCAN_ERROR;
    if (s.live) return GROUP_LIVE;
    return s.any ? GROUP_ZOMBIE_ONLY : GROUP_EMPTY;
}

static int escapee_cb(pid_t pid, pid_t pgid, pid_t sid, bool zombie, void *ctx) {
    struct group_scan *g = ctx;
    if (sid == g->sid && pgid != g->pgid && !zombie && pid != getpid()) g->count++;
    return 0;
}

int backmux_count_session_escapees(pid_t sid, pid_t expected_pgid) {
    struct group_scan g = {expected_pgid, sid, false, false, 0};
    if (for_each_process(escapee_cb, &g, NULL) < 0) return -1;
    return g.count;
}

struct group_walk { pid_t pgid, sid; int (*cb)(pid_t, void *); void *ctx; };

static int group_walk_cb(pid_t pid, pid_t pgid, pid_t sid, bool zombie, void *ctx) {
    struct group_walk *g = ctx;
    if (pgid != g->pgid || sid != g->sid || zombie) return 0;
    return g->cb(pid, g->ctx) != 0;
}

int backmux_for_each_group_process(pid_t pgid, pid_t sid, int (*cb)(pid_t, void *), void *ctx, bool *denied) {
    struct group_walk g = {pgid, sid, cb, ctx};
    return for_each_process(group_walk_cb, &g, denied) != 0 ? -1 : 0;
}

static int session_walk_cb(pid_t pid, pid_t pgid, pid_t sid, bool zombie, void *ctx) {
    struct group_walk *g = ctx;
    (void)pgid;
    if (sid != g->sid || zombie) return 0;
    return g->cb(pid, g->ctx) != 0;
}

int backmux_for_each_session_process(pid_t sid, int (*cb)(pid_t, void *), void *ctx, bool *denied) {
    if (sid <= 0) return 0;
    struct group_walk g = {0, sid, cb, ctx};
    return for_each_process(session_walk_cb, &g, denied) > 0 ? -1 : 0;
}

struct signal_session_ctx { pid_t sid, skip_pgid, self; int sig, signaled, eperm; };

static int signal_session_cb(pid_t pid, pid_t pgid, pid_t sid, bool zombie, void *ctx) {
    struct signal_session_ctx *k = ctx;
    if (sid != k->sid || zombie || pid <= 1 || pid == k->self) return 0;
    if (k->skip_pgid > 0 && pgid == k->skip_pgid) return 0;
    if (kill(pid, k->sig) == 0) k->signaled++;
    else if (errno == EPERM) k->eperm++;
    return 0;
}

int backmux_signal_session(pid_t sid, pid_t skip_pgid, int sig, int *eperm_out) {
    if (eperm_out) *eperm_out = 0;
    if (sid <= 0) return 0;
    struct signal_session_ctx k = {sid, skip_pgid, getpid(), sig, 0, 0};
    (void)for_each_process(signal_session_cb, &k, NULL);
    if (eperm_out) *eperm_out = k.eperm;
    return k.signaled;
}

int backmux_kill_session_remaining(pid_t sid) {
    return backmux_signal_session(sid, 0, SIGKILL, NULL);
}

bool backmux_leader_present(pid_t pid) {
#if defined(__APPLE__)
    struct kinfo_proc kp;
    if (mac_kinfo_pid(pid, &kp) == 0) return kp.kp_proc.p_stat != SZOMB;
#else
    char state = 0;
    if (backmux_read_proc_stat_tokens(pid, &state, NULL) == 0) return state != 'Z';
#endif
    return kill(pid, 0) == 0 || errno == EPERM;
}

int backmux_group_exists(pid_t pgid) {
    if (kill(-pgid, 0) == 0 || errno == EPERM) return 1;
    return errno == ESRCH ? 0 : -1;
}

bool backmux_pid_has_file_open(pid_t pid, uint64_t dev, uint64_t ino) {
    if (pid <= 0) return false;
#if defined(__APPLE__)
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (bytes <= 0) return false;
    struct proc_fdinfo *fds = malloc((size_t)bytes);
    if (!fds) return false;
    bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, bytes);
    bool found = false;
    for (int i = 0; bytes > 0 && i < bytes / (int)sizeof(*fds) && !found; i++) {
        if (fds[i].proc_fdtype != PROX_FDTYPE_VNODE) continue;
        struct vnode_fdinfo vi;
        if (proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDVNODEINFO, &vi, sizeof(vi)) == (int)sizeof(vi) &&
            (uint64_t)vi.pvi.vi_stat.vst_dev == dev && (uint64_t)vi.pvi.vi_stat.vst_ino == ino)
            found = true;
    }
    free(fds);
    return found;
#elif defined(__linux__)
    char dir[64];
    snprintf(dir, sizeof(dir), "/proc/%ld/fd", (long)pid);
    DIR *d = opendir(dir);
    if (!d) return false;
    bool found = false;
    struct dirent *e;
    while (!found && (e = readdir(d))) {
        if (e->d_name[0] == '.') continue;
        char path[96];
        struct stat st;
        if (snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) < (int)sizeof(path) && stat(path, &st) == 0 &&
            (uint64_t)st.st_dev == dev && (uint64_t)st.st_ino == ino)
            found = true;
    }
    closedir(d);
    return found;
#else
    (void)dev;
    (void)ino;
    return false;
#endif
}

uint64_t backmux_current_pid_ns(void) {
#if defined(__linux__)
    /* A process never changes PID namespace; backmux list asks once per record. */
    static uint64_t cached;
    static bool known;
    if (!known) {
        struct stat st;
        cached = stat("/proc/self/ns/pid", &st) == 0 ? (uint64_t)st.st_ino : 0;
        known = true;
    }
    return cached;
#else
    return 0;
#endif
}

/* A process's parent and short name (comm: at most 15 characters on Linux,
 * cut to 15 on macOS too, so names line up the same everywhere). Used to name
 * the harness that runs a sender outside any process (runtime/inbox.c). */
int backmux_proc_parent_and_name(pid_t pid, pid_t *ppid_out, char *name, size_t n) {
    if (pid <= 0 || !ppid_out || !name || n == 0) {
        errno = EINVAL;
        return -1;
    }
#if defined(__APPLE__)
    struct kinfo_proc kp;
    if (mac_kinfo_pid(pid, &kp) != 0) return -1;
    *ppid_out = kp.kp_eproc.e_ppid;
    snprintf(name, n, "%.15s", kp.kp_proc.p_comm);
    return 0;
#else
    char buf[4096], *f;
    if (proc_stat_fields(pid, buf, sizeof(buf), &f) != 0) return -1;
    const char *lp = strchr(buf, '(');
    const char *rp = strrchr(buf, ')');
    if (!lp || !rp || rp < lp) {
        errno = EINVAL;
        return -1;
    }
    snprintf(name, n, "%.*s", (int)(rp - lp - 1 > 15 ? 15 : rp - lp - 1), lp + 1);
    const char *pp = nth_field(f, 1); /* fields after ")": state, ppid, ... */
    if (!pp) {
        errno = EINVAL;
        return -1;
    }
    *ppid_out = (pid_t)strtol(pp, NULL, 10);
    return 0;
#endif
}
