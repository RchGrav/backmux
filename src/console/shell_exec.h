#ifndef BACKMUX_SHELL_EXEC_H
#define BACKMUX_SHELL_EXEC_H

/* backmux exec in a managed shell: the broker types one command into an
 * idle shell, and the helper it starts (backmux _run) fetches the request
 * and returns the program's output and status (shell_exec.c). */
struct backmux_shell_exec;

struct backmux_shell_result {
    void *client;
    uint64_t generation;
    int status;
    const char *error;
    const char *out, *err;
    size_t out_size, err_size;
};

struct backmux_shell_exec *backmux_shell_exec_prepare(int argc, char **argv, const char *id);
void backmux_shell_exec_free(struct backmux_shell_exec *shell);
void backmux_shell_exec_key(struct backmux_shell_exec *shell, const void *buf, size_t n);
int64_t backmux_shell_exec_timeout(const struct backmux_shell_exec *shell, int64_t timeout);
void backmux_shell_exec_pump(struct backmux_shell_exec *shell);
bool backmux_shell_exec_result(struct backmux_shell_exec *shell, struct backmux_shell_result *result);
const char *backmux_shell_exec_submit(struct backmux_shell_exec *shell, pid_t pid, int master, bool detached,
                                      const char *request, void *client, uint64_t generation);
char *backmux_shell_exec_control(struct backmux_shell_exec *shell, const char *args, const char *body);

#endif
