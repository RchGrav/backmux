#include "mux.h"
#include "mux_export.h"
#include "mux_self.h"
#include "backmux/store.h"

struct mux_export_job {
    pid_t pid;
    struct backmux_event_watch events;
    FILE *errors, *progress;
    unsigned percent;
    bool has_prefs, save_html_opts;
    struct backmux_export_prefs prefs;
};

void mux_export_forget(struct mux *m) {
    struct mux_export_job *job = m->export_job;
    if (!job) return;
    backmux_event_watch_close(&job->events);
    if (job->errors) fclose(job->errors);
    if (job->progress) fclose(job->progress);
    free(job);
    m->export_job = NULL;
}

const char *mux_export_start(struct mux *m, char *const args[]) {
    if (m->export_job) return "An export is already running.";
    struct mux_export_job *job = calloc(1, sizeof(*job));
    if (!job) return "Could not start export.";
    m->export_job = job;
    backmux_event_watch_init(&job->events);
    job->errors = mux_tmpfile();
    job->progress = mux_tmpfile();
    if (job->errors && job->progress) {
        /* The worker can finish after the manager closes its copy of the file. */
        (void)backmux_event_watch_add_file(&job->events, fileno(job->progress), NULL);
        job->pid = mux_spawn_self(NULL, -1, args, job->errors, job->progress, true);
        if (job->pid > 0) {
            (void)backmux_event_watch_add_pid(&job->events, job->pid);
            return NULL;
        }
    }
    mux_export_forget(m);
    return "Could not start export.";
}

void mux_export_set_prefs(struct mux *m, const struct backmux_export_prefs *prefs, bool save_html_opts) {
    if (!m->export_job || !prefs) return;
    m->export_job->prefs = *prefs;
    m->export_job->save_html_opts = save_html_opts;
    m->export_job->has_prefs = true;
}

unsigned mux_export_percent(const struct mux *m) {
    return m->export_job ? m->export_job->percent : 0;
}

void mux_export_fds(const struct mux *m, struct pollfd *pair) {
    const struct mux_export_job *job = m->export_job;
    pair[0] = (struct pollfd){.fd = job ? job->events.watch_fd : -1, .events = POLLIN};
    pair[1] = (struct pollfd){.fd = job ? job->events.pid_fd : -1, .events = POLLIN};
}

bool mux_export_needs_probe(const struct mux *m) {
    const struct mux_export_job *job = m->export_job;
    /* Older kernels may lack pidfds. Some filesystems do not report writes. */
    return job && (!job->events.watching_pid || !job->events.watching_path);
}

void mux_export_ready(struct mux *m, const struct pollfd *pair) {
    struct mux_export_job *job = m->export_job;
    if (!job || (!pair[0].revents && !pair[1].revents && !mux_export_needs_probe(m))) return;
    if (pair[0].revents) (void)backmux_event_watch_drain(&job->events);
    int status;
    pid_t waited;
    do { waited = waitpid(job->pid, &status, WNOHANG); } while (waited < 0 && errno == EINTR);
    if (waited != 0) {
        char error[160];
        bool ok = waited == job->pid && WIFEXITED(status) && WEXITSTATUS(status) == 0;
        mux_read_self_line(job->errors, error, sizeof(error));
        if (ok && job->has_prefs)
            backmux_export_prefs_save(backmux_console_home(), &job->prefs, job->save_html_opts);
        mux_export_forget(m);
        mux_manager_export_result(m, ok, error);
        return;
    }
    /* The worker appends four-byte lines. Use pread to preserve its write offset. */
    int fd = fileno(job->progress);
    struct stat st;
    char line[4];
    if (fstat(fd, &st) != 0 || st.st_size < 4 ||
        pread(fd, line, 4, st.st_size - st.st_size % 4 - 4) != 4) return;
    if (line[0] < '0' || line[0] > '9' || line[1] < '0' || line[1] > '9' ||
        line[2] < '0' || line[2] > '9' || line[3] != '\n') return;
    unsigned percent = (unsigned)(100 * (line[0] - '0') + 10 * (line[1] - '0') + line[2] - '0');
    if (percent > job->percent && percent < 100) {
        job->percent = percent;
        m->dirty = true;
    }
}
