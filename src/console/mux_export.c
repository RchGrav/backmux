#include "mux.h"
#include "mux_export.h"
#include "mux_self.h"

struct mux_export_job {
    pid_t pid;
    FILE *errors, *progress;
    unsigned percent;
};

void mux_export_forget(struct mux *m) {
    struct mux_export_job *job = m->export_job;
    if (!job) return;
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
    job->errors = mux_tmpfile();
    job->progress = mux_tmpfile();
    if (job->errors && job->progress &&
        (job->pid = mux_spawn_self(NULL, -1, args, job->errors, job->progress, true)) > 0) return NULL;
    mux_export_forget(m);
    return "Could not start export.";
}

unsigned mux_export_percent(const struct mux *m) {
    return m->export_job ? m->export_job->percent : 0;
}

void mux_export_tick(struct mux *m) {
    struct mux_export_job *job = m->export_job;
    if (!job) return;
    int status;
    pid_t waited = waitpid(job->pid, &status, WNOHANG);
    if (waited < 0 && errno == EINTR) return;
    if (waited != 0) {
        char error[160];
        bool ok = waited == job->pid && WIFEXITED(status) && WEXITSTATUS(status) == 0;
        mux_read_self_line(job->errors, error, sizeof(error));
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
