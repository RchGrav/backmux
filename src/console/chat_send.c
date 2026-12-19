/* console/chat_send.c - the helper process of one chat send (chat_send.h). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "chat_send.h"
#include "backmux/remote.h"
#include "backmux/store.h"
#include "backmux_ffi.h"

static void hex_into(char *out, const char *s, size_t n) {
    static const char hx[] = "0123456789abcdef";
    for (size_t i = 0; i < n; i++) {
        out[2 * i] = hx[(unsigned char)s[i] >> 4];
        out[2 * i + 1] = hx[(unsigned char)s[i] & 15];
    }
}

/* The helper process of one send. backmux msg's transport is a blocking
 * request (the receiver answers once the text is typed into its prompt; a
 * busy console is retried for up to 10 s), so it runs beside the broker,
 * which must keep the shell's display alive. It names this process as the
 * sender (self_id), so the reply comes back to this chat. */
_Noreturn void chat_send_helper(const char *sock, const char *self_id, bool op, const char *body, size_t body_len, int wfd) {
    for (int fd = 3; fd < 1024; fd++)
        if (fd != wfd) close(fd);
    signal(SIGTERM, SIG_DFL);
    signal(SIGPIPE, SIG_IGN);
    char head[160 + 2 * ID_STR_LEN];
    /* op=1: from a person's chat name (an inbox), not from a process */
    int hn = snprintf(head, sizeof(head), op ? "msg op=1 from=" : "msg from=");
    size_t idl = strlen(self_id);
    hex_into(head + hn, self_id, idl);
    hn += (int)(2 * idl);
    head[hn++] = '\n';
    size_t req_len = (size_t)hn + 2 * body_len;
    char *req = malloc(req_len + 1);
    char line[CHAT_SEND_RESULT_MAX];
    snprintf(line, sizeof(line), "error out of memory\n");
    if (req) {
        memcpy(req, head, (size_t)hn);
        hex_into(req + hn, body, body_len);
        long delay_ms = 20, waited_ms = 0;
        for (;;) {
            unsigned char *reply = NULL;
            size_t reply_len = 0;
            bool again = false;
            if (backmux_console_request(sock, req, req_len, &reply, &reply_len) != 0) {
                if (errno == ECONNREFUSED && waited_ms < 10000) again = true; /* its accept queue is full */
                else if (errno == ENOENT) snprintf(line, sizeof(line), "error console endpoint not found\n");
                else if (errno == EMSGSIZE) snprintf(line, sizeof(line), "error the message is too large to send\n");
                else snprintf(line, sizeof(line), "error cannot connect to recipient console: %s\n", strerror(errno));
            } else if (!strcmp((const char *)reply, "error busy\n") && waited_ms < 10000) {
                again = true;
            } else {
                snprintf(line, sizeof(line), "%.*s\n", (int)strcspn((const char *)reply, "\n"), (const char *)reply);
            }
            free(reply);
            if (!again) break;
            struct timespec sl = {.tv_sec = delay_ms / 1000, .tv_nsec = (delay_ms % 1000) * 1000000L};
            nanosleep(&sl, NULL);
            waited_ms += delay_ms;
            delay_ms = delay_ms * 2 > 500 ? 500 : delay_ms * 2;
        }
    }
    (void)backmux_write_all(wfd, line, strlen(line));
    _exit(0);
}

/* backmux msg TARGET -- BODY, with self as the sender (BACKMUX_ID, or for
 * a person the chat inbox): it holds the message while the machine cannot be
 * reached. Its exit status gives the line; its last line of standard
 * error, the reason. */
_Noreturn void chat_send_linked(const struct backmux_store *store, const char *target, const char *self, bool person, const char *body, size_t body_len,
                                int wfd) {
    for (int fd = 3; fd < 1024; fd++)
        if (fd != wfd) close(fd);
    signal(SIGTERM, SIG_DFL);
    signal(SIGPIPE, SIG_IGN);
    char exe[BACKMUX_PATH_MAX], line[CHAT_SEND_RESULT_MAX], why[4096] = "";
    char *text = malloc(body_len + 1);
    int err[2] = {-1, -1};
    snprintf(line, sizeof(line), "error cannot run backmux msg\n");
    if (text && (person || backmux_resolve_self_executable_path("backmux", exe, sizeof(exe)) == 0) && pipe(err) == 0) {
        memcpy(text, body, body_len);
        text[body_len] = '\0';
        pid_t pid = fork();
        if (pid == 0) {
            int null = open("/dev/null", O_RDWR);
            if (null >= 0) dup2(null, STDIN_FILENO), dup2(null, STDOUT_FILENO);
            dup2(err[1], STDERR_FILENO);
            if (person) {
                close(err[0]);
                close(err[1]);
                close(wfd);
                _exit(backmux_remote_chat(store, self, target, text));
            }
            (void)unsetenv("BACKMUX_NAME");
            (void)unsetenv("BACKMUX_LINK_SENDER");
            (void)setenv("BACKMUX_ID", self, 1);
            execl(exe, "backmux", "msg", target, "--", text, (char *)NULL);
            _exit(127);
        }
        close(err[1]);
        size_t got = 0;
        for (ssize_t r; pid > 0 && (r = read(err[0], why + got, sizeof(why) - 1 - got)) != 0;) {
            if (r < 0 && errno == EINTR) continue;
            if (r < 0) break;
            got += (size_t)r;
            if (got == sizeof(why) - 1) got = 0; /* only the end matters */
        }
        why[got] = '\0';
        int status = 0;
        while (pid > 0 && waitpid(pid, &status, 0) < 0 && errno == EINTR) continue;
        while (got && (why[got - 1] == '\n' || why[got - 1] == ' ')) why[--got] = '\0';
        char *last = strrchr(why, '\n');
        last = last ? last + 1 : why;
        if (!strncmp(last, "backmux: ", 9)) last += 9;
        if (!strncmp(last, "error: ", 7)) last += 7;
        if (pid > 0 && WIFEXITED(status) && WEXITSTATUS(status) == 0)
            snprintf(line, sizeof(line), "ok%s\n", strstr(why, " is held, ") ? " held" : "");
        else if (pid > 0) snprintf(line, sizeof(line), "error %.*s\n", (int)sizeof(line) - 8, last[0] ? last : "not delivered");
    }
    (void)backmux_write_all(wfd, line, strlen(line));
    _exit(0);
}

/* ACP brokers are services. Their message endpoint is independent of a terminal console. */
bool chat_record_live(const struct backmux_run_record *r) {
    if (r->has_exit_code || r->has_ended_at || !r->has_state || strcmp(r->state, "running")) return false;
    if (backmux_record_is_acp_broker(r)) {
        char boot[128];
        const char *now = backmux_boot_id_or_null(boot);
        if (r->has_boot && now && strcmp(r->boot_id, now)) return false;
        return r->pid > 1 && (kill(r->pid, 0) == 0 || errno == EPERM);
    }
    return r->has_console && backmux_path_exists(r->console_sock) && backmux_console_record_alive(r);
}


_Noreturn void chat_send_acp(const char *store, const char *target, const char *person, const char *run_id,
                             const char *body, size_t len, int wfd) {
    for (int fd = 3; fd < 1024; fd++)
        if (fd != wfd) close(fd);
    signal(SIGTERM, SIG_DFL);
    signal(SIGPIPE, SIG_IGN);
    bm_acp_msg_req_t req = {
        .store_dir = store, .id = target, .text = body, .text_len = len,
        .from = person ? person : run_id, .from_id = person ? NULL : run_id,
        .is_operator = person != NULL, .want_reply = 1,
    };
    bm_acp_msg_res_t res = {0};
    char err[CHAT_SEND_RESULT_MAX] = "";
    int rc = bm_acp_msg_send(&req, &res, err, sizeof(err));
    if (rc != BM_OK || res.status == BM_ACP_MSG_QUEUE_FULL)
        dprintf(wfd, "error %.240s\n", err[0] ? err : "ACP message delivery failed");
    else
        dprintf(wfd, "ok %s\n", res.status == BM_ACP_MSG_SENT ? "delivered" : "queued");
    _exit(0);
}
