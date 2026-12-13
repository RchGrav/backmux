#ifndef BACKMUX_SHELL_EXEC_H
#define BACKMUX_SHELL_EXEC_H

/* backmux exec in a managed shell: the broker types one command into an
 * idle shell, and the helper it starts (backmux _run) fetches the request
 * and returns the program's output and status (shell_exec.c). */
struct backmux_shell_exec;
struct backmux_screen;

/* Borrow the screen for this call. The returned reset sequence is static. */
const char *backmux_shell_restore(struct backmux_shell_exec *shell, int master, pid_t pid,
                                  const struct backmux_screen *screen);
bool backmux_shell_stale_mouse(const struct backmux_shell_exec *shell, int master, pid_t pid,
                               const struct backmux_screen *screen, const unsigned char *data, size_t len);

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
/* Keys for the shell's line: counted only while the shell (pid) has the
 * terminal (master); keys a foreground program reads are its own. */
void backmux_shell_exec_key(struct backmux_shell_exec *shell, int master, pid_t pid, const void *buf, size_t n);
int64_t backmux_shell_exec_timeout(const struct backmux_shell_exec *shell, int64_t timeout);
void backmux_shell_exec_pump(struct backmux_shell_exec *shell);
bool backmux_shell_exec_result(struct backmux_shell_exec *shell, struct backmux_shell_result *result);
/* type(ctx, line, n) puts the command line into the shell's input; nonzero
 * when it could not. */
typedef int (*backmux_shell_type_fn)(void *ctx, const char *line, size_t n);
const char *backmux_shell_exec_submit(struct backmux_shell_exec *shell, pid_t pid, int master,
                                      backmux_shell_type_fn type, void *type_ctx, bool detached,
                                      const char *request, void *client, uint64_t generation);
char *backmux_shell_exec_control(struct backmux_shell_exec *shell, const char *args, const char *body);

#endif
