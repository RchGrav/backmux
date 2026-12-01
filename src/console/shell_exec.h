#ifndef BACKMUX_SHELL_EXEC_H
#define BACKMUX_SHELL_EXEC_H

struct backmux_term_spawn;
struct backmux_shell_exec;

struct backmux_shell_result {
    void *client;
    uint64_t generation;
    int status;
    const char *error;
    const char *out, *err;
    size_t out_size, err_size;
};

struct backmux_shell_exec *backmux_shell_exec_prepare(struct backmux_term_spawn *spawn, int argc, char **argv);
void backmux_shell_exec_parent(struct backmux_shell_exec *shell);
void backmux_shell_exec_free(struct backmux_shell_exec *shell);
void backmux_shell_exec_key(struct backmux_shell_exec *shell);
int backmux_shell_exec_poll(const struct backmux_shell_exec *shell, struct pollfd *fds);
void backmux_shell_exec_pump(struct backmux_shell_exec *shell);
bool backmux_shell_exec_result(struct backmux_shell_exec *shell, struct backmux_shell_result *result);
const char *backmux_shell_exec_submit(struct backmux_shell_exec *shell, pid_t pid, int master, bool detached,
                                   const char *request, void *client, uint64_t generation);

#endif
