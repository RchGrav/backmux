#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/remote.h"
#include "backmux/app.h"
#include "backmux/approvals.h"
#include <limits.h>
#include "backmux/platform.h"
#include "remote_internal.h"
#include "shim_relay.h"
#include "backmux_core.h"

/* runtime/remote_agent.c - backmux remote agent-install and agent-auth.
 * agent-install probes and deploys an ACP harness in user space over the
 * machine's configured transport command. agent-auth runs a harness login
 * command through backmux-shim (SHIM_PROTOCOL 3), scans SHIM_REC_OUTPUT for
 * valid loopback OAuth URLs, and tunnels callbacks over SHIM_TCP_*. */

#define AUTH_INPUT_CHUNK 16384u

static int g_auth_sig[2] = {-1, -1};

static void auth_on_signal(int sig) {
    int saved = errno;
    unsigned char b = (unsigned char)sig;
    (void)!write(g_auth_sig[1], &b, 1);
    errno = saved;
}

static int64_t mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static bool buf_put(unsigned char **buf, size_t *len, size_t *cap, const void *p, size_t n) {
    if (*len + n > *cap) {
        size_t next = *cap ? *cap * 2 : 1024;
        while (next < *len + n) next *= 2;
        unsigned char *g = realloc(*buf, next);
        if (!g) return false;
        *buf = g, *cap = next;
    }
    memcpy(*buf + *len, p, n);
    *len += n;
    return true;
}

static int saved_transport(const char *home, const char *host, char ***words, int *nw) {
    struct backmux_remote m;
    int found = backmux_remote_find(home, host, &m);
    if (found) return found < 0 ? 1 : 6;
    if (backmux_split_words(m.command, words, nw) != 0 || *nw <= 0) return 1;
    return 0;
}

int bm_machine_transport(const char *name, bm_transport_emit emit, void *context) {
    char buf[BACKMUX_PATH_MAX], **words = NULL;
    const char *home = backmux_home_dir(buf, sizeof(buf));
    int nw = 0;
    if (!name || !emit || !home || !*home) return 1;
    int rc = saved_transport(home, name, &words, &nw);
    if (!rc) {
        emit(context, nw, (const char *const *)words);
        backmux_free_argv_alloc(words, nw);
    }
    return rc;
}

int remote_agent_install(const char *home, const char *host, const char *harness) {
    char **words = NULL;
    int nw = 0;
    int selected = saved_transport(home, host, &words, &nw);
    if (selected) {
        if (selected == 6) fprintf(stderr, "backmux: error: no remote machine is named %s\n", host);
        else fprintf(stderr, "backmux: error: cannot read the command of %s\n", host);
        return selected;
    }
    if (!bm_acp_has_harness(harness)) {
        fprintf(stderr, "backmux: error: unknown harness %s (supported: claude, codex, agy, opencode, gemini)\n",
                harness);
        backmux_free_argv_alloc(words, nw);
        return BACKMUX_EXIT_USAGE;
    }
    bm_acp_deploy_result_t res;
    memset(&res, 0, sizeof(res));
    char err[512] = "";
    int rc = bm_acp_remote_install((const char *const *)words, (size_t)nw, harness, &res, err, sizeof(err));
    backmux_free_argv_alloc(words, nw);
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: error: %s: %s\n", host, err[0] ? err : "failed to install harness");
        return 1;
    }
    if (res.status == BM_DEPLOY_ALREADY_INSTALLED)
        printf("%s: %s already installed (%s %s): %s\n", host, harness, res.os, res.arch, res.acp_path);
    else
        printf("%s: installed %s (%s %s): %s\n", host, harness, res.os, res.arch, res.acp_path);
    return 0;
}

static const char *default_login_script(const char *harness) {
    if (!strcasecmp(harness, "claude"))
        return "if [ -x \"$HOME/.local/bin/claude\" ]; then exec \"$HOME/.local/bin/claude\" auth login; "
               "elif [ -x \"$HOME/.cache/backmux/agents/claude/node_modules/.bin/claude\" ]; then exec \"$HOME/.cache/backmux/agents/claude/node_modules/.bin/claude\" auth login; "
               "elif command -v claude >/dev/null 2>&1; then exec claude auth login; "
               "else echo 'backmux: claude CLI is not installed on this machine; install it or pass a login command after --' >&2; exit 127; fi";
    if (!strcasecmp(harness, "codex"))
        return "if [ -x \"$HOME/.local/bin/codex\" ]; then exec \"$HOME/.local/bin/codex\" login; "
               "elif [ -x \"$HOME/.cache/backmux/agents/codex/node_modules/.bin/codex\" ]; then exec \"$HOME/.cache/backmux/agents/codex/node_modules/.bin/codex\" login; "
               "elif command -v codex >/dev/null 2>&1; then exec codex login; "
               "else echo 'backmux: codex CLI is not installed on this machine; install it or pass a login command after --' >&2; exit 127; fi";
    if (!strcasecmp(harness, "agy"))
        return "if [ -x \"$HOME/.local/bin/agy\" ]; then exec \"$HOME/.local/bin/agy\" login; "
               "elif command -v agy >/dev/null 2>&1; then exec agy login; "
               "else echo 'backmux: agy CLI is not installed on this machine; install it or pass a login command after --' >&2; exit 127; fi";
    if (!strcasecmp(harness, "opencode"))
        return "if [ -x \"$HOME/.local/bin/opencode\" ]; then exec \"$HOME/.local/bin/opencode\" auth login; "
               "elif [ -x \"$HOME/.opencode/bin/opencode\" ]; then exec \"$HOME/.opencode/bin/opencode\" auth login; "
               "elif [ -x \"$HOME/.cache/backmux/agents/opencode/opencode\" ]; then exec \"$HOME/.cache/backmux/agents/opencode/opencode\" auth login; "
               "elif command -v opencode >/dev/null 2>&1; then exec opencode auth login; "
               "else echo 'backmux: opencode CLI is not installed on this machine; install it or pass a login command after --' >&2; exit 127; fi";
    if (!strcasecmp(harness, "gemini"))
        return "if [ -x \"$HOME/.local/bin/gemini\" ]; then exec \"$HOME/.local/bin/gemini\"; "
               "elif [ -x \"$HOME/.cache/backmux/agents/gemini/node_modules/.bin/gemini\" ]; then exec \"$HOME/.cache/backmux/agents/gemini/node_modules/.bin/gemini\"; "
               "elif command -v gemini >/dev/null 2>&1; then exec gemini; "
               "else echo 'backmux: gemini CLI is not installed on this machine; install it or pass a login command after --' >&2; exit 127; fi";
    return NULL;
}

static bool auth_env_pass(const char *entry) {
    return !strncmp(entry, "TERM=", 5) || !strncmp(entry, "COLORTERM=", 10) ||
           !strncmp(entry, "LANG=", 5) || !strncmp(entry, "LC_", 3);
}

static int send_hello(struct remote_link *link, uint64_t session, const char *id, int argc, char **argv) {
    extern char **environ;
    unsigned char *b = NULL, head[SHIM_HELLO_HEAD], size[12];
    size_t len = 0, cap = 0;
    head[0] = SHIM_PROTOCOL;
    remote_put_u64(head + 1, session);
    remote_put_u64(head + 9, 0);
    remote_put_u64(head + 17, 0);
    struct winsize ws = {.ws_col = 80, .ws_row = 24};
    if (ioctl(STDIN_FILENO, TIOCGWINSZ, &ws) != 0 || !ws.ws_col || !ws.ws_row) ws.ws_col = 80, ws.ws_row = 24;
    remote_put_u16(size, ws.ws_col), remote_put_u16(size + 2, ws.ws_row);
    remote_put_u64(size + 4, 0);

    bool ok = buf_put(&b, &len, &cap, head, sizeof(head)) &&
              buf_put(&b, &len, &cap, id, strlen(id) + 1) &&
              buf_put(&b, &len, &cap, size, sizeof(size));
    for (char **e = environ; ok && e && *e; e++)
        if (auth_env_pass(*e)) ok = buf_put(&b, &len, &cap, *e, strlen(*e) + 1);
    ok = ok && buf_put(&b, &len, &cap, "", 1);
    for (int i = 0; ok && i < argc; i++) ok = buf_put(&b, &len, &cap, argv[i], strlen(argv[i]) + 1);
    int rc = ok ? remote_link_send(link, SHIM_HELLO, 0, b, len, NULL, 0) : -1;
    free(b);
    return rc;
}

struct auth_log_state {
    unsigned char *rec;
    size_t rec_len, rec_cap;
    uint64_t received, applied, acked;
    bool live_run;
    bool exited;
    int status;
};

static int auth_apply_log(struct auth_log_state *s, struct shim_oauth *oauth, struct remote_link *link,
                          uint64_t offset, const unsigned char *p, size_t n) {
    if (offset > s->received) return -1;
    if (offset + n <= s->received) return 0;
    p += s->received - offset, n -= (size_t)(s->received - offset);
    s->received += n;
    while (n) {
        if (s->rec_len < SHIM_REC_HEAD) {
            size_t take = SHIM_REC_HEAD - s->rec_len < n ? SHIM_REC_HEAD - s->rec_len : n;
            if (!buf_put(&s->rec, &s->rec_len, &s->rec_cap, p, take)) return -1;
            p += take, n -= take;
            if (s->rec_len < SHIM_REC_HEAD) break;
        }
        uint32_t rlen = remote_get_u32(s->rec + 1);
        if (rlen > SHIM_REC_MAX) return -1;
        size_t need = SHIM_REC_HEAD + (size_t)rlen;
        size_t take = need - s->rec_len < n ? need - s->rec_len : n;
        if (!buf_put(&s->rec, &s->rec_len, &s->rec_cap, p, take)) return -1;
        p += take, n -= take;
        if (s->rec_len < need) break;
        unsigned char rtype = s->rec[0];
        const unsigned char *rp = s->rec + SHIM_REC_HEAD;
        if (rtype == SHIM_REC_OUTPUT && rlen > 0) {
            if (oauth && s->live_run) shim_oauth_scan_output(oauth, link, rp, rlen);
            /* Login transcripts can contain callback parameters and credentials. */
            if (!getenv("BACKMUX_MCP_AUTH")) (void)backmux_write_all(STDOUT_FILENO, rp, rlen);
        } else if (rtype == SHIM_REC_EXIT && rlen >= 4) {
            if (oauth && s->live_run) shim_oauth_scan_flush(oauth, link);
            s->exited = true;
            s->status = (int)remote_get_u32(rp);
        }
        s->applied += need;
        s->rec_len = 0;
    }
    return 0;
}

static int connect_shim(struct transport *t, char **words, char *why, size_t wn) {
    char script[4096], os[16], arch[16];
    why[0] = '\0';
    for (int copies = 0; copies < 2; copies++) {
        if (transport_shim_script(script, sizeof(script)) != 0 ||
            transport_start(t, words, script, true) != 0) {
            snprintf(why, wn, "cannot run %s: %s", words[0], strerror(errno));
            return -1;
        }
        int got = transport_preamble(t, why, wn, os, arch);
        if (got == 1) return 0;
        transport_stop(t);
        if (got < 0 || transport_upload(words, os, arch, why, wn) != 0) return -1;
    }
    if (!why[0]) snprintf(why, wn, "failed to start backmux-shim on remote host");
    return -1;
}

static void flush_final_ack(struct remote_link *link, struct transport *t, uint64_t applied) {
    unsigned char at[8];
    remote_put_u64(at, applied);
    if (remote_link_send(link, SHIM_ACK, 0, at, sizeof(at), NULL, 0) != 0) return;
    int64_t until = mono_ms() + 1500;
    while (remote_link_queued(link)) {
        if (remote_link_flush(link) != 0 || !remote_link_queued(link)) break;
        int64_t left = until - mono_ms();
        if (left <= 0) break;
        struct pollfd p = {.fd = t->in, .events = POLLOUT};
        int ready = poll(&p, 1, (int)left);
        if (ready == 0 || (ready < 0 && errno != EINTR)) break;
    }
}

static const char *auth_browser_wrap(void) {
    return "d=$(mktemp -d /tmp/bm-oauth.XXXXXX); trap 'rm -rf \"$d\"' EXIT INT TERM; "
           "cat >\"$d/xdg-open\" <<'BMEOF'\n"
           "#!/bin/sh\n"
           "for a in \"$@\"; do\n"
           "  case \"$a\" in\n"
           "    https://*) printf '\\r\\n%s\\r\\n' \"$a\" >/dev/tty 2>/dev/null || printf '\\r\\n%s\\r\\n' \"$a\"; exit 0 ;;\n"
           "  esac\n"
           "done\n"
           "exit 1\n"
           "BMEOF\n"
           "chmod 700 \"$d/xdg-open\"; cp \"$d/xdg-open\" \"$d/open\"; "
           "PATH=\"$d:$PATH\" BROWSER=\"$d/xdg-open\" ";
}

int remote_agent_auth(const struct backmux_store *store, const char *home, const char *host, const char *harness,
                      int extra_argc, char **extra_argv) {
    struct backmux_remote m;
    if (backmux_remote_find(home, host, &m) != 0) {
        fprintf(stderr, "backmux: error: no remote machine is named %s\n", host);
        return 6;
    }
    char wrapped[2048];
    char *default_argv[6] = {"/bin/sh", "-lc", NULL, NULL, NULL, NULL};
    char **alloc_argv = NULL;
    int cmd_argc = extra_argc;
    char **cmd_argv = extra_argv;
    if (cmd_argc <= 0) {
        const char *login = default_login_script(harness);
        if (!login) {
            fprintf(stderr, "backmux: error: unknown harness %s (supported: claude, codex, agy, opencode, gemini)\n",
                    harness);
            return BACKMUX_EXIT_USAGE;
        }
        snprintf(wrapped, sizeof(wrapped), "%s eval \"$1\"", auth_browser_wrap());
        default_argv[2] = wrapped;
        default_argv[3] = "_";
        default_argv[4] = (char *)login;
        cmd_argc = 5;
        cmd_argv = default_argv;
    } else {
        snprintf(wrapped, sizeof(wrapped), "%s \"$@\"", auth_browser_wrap());
        alloc_argv = calloc((size_t)extra_argc + 5, sizeof(*alloc_argv));
        if (!alloc_argv) return 1;
        alloc_argv[0] = "/bin/sh";
        alloc_argv[1] = "-lc";
        alloc_argv[2] = wrapped;
        alloc_argv[3] = "_";
        for (int i = 0; i < extra_argc; i++) alloc_argv[4 + i] = extra_argv[i];
        cmd_argc = extra_argc + 4;
        cmd_argv = alloc_argv;
    }

    char **words = NULL;
    int nw = 0;
    if (backmux_split_words(m.command, &words, &nw) != 0 || nw <= 0) {
        fprintf(stderr, "backmux: error: cannot read the command of %s\n", host);
        return 1;
    }

    struct transport t = {.pid = -1, .in = -1, .out = -1, .err = -1};
    char why[400] = "";
    if (connect_shim(&t, words, why, sizeof(why)) != 0) {
        fprintf(stderr, "backmux: error: %s: %s\n", host, why);
        backmux_free_argv_alloc(words, nw);
        return 1;
    }
    backmux_free_argv_alloc(words, nw);

    char proc_id[LINKED_TOKEN_LEN + 1];
    if (linked_random_hex(proc_id, LINKED_TOKEN_LEN) != 0) {
        transport_stop(&t);
        return 1;
    }
    uint64_t session = 0;
    int ufd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (ufd < 0 || read(ufd, &session, sizeof(session)) != (ssize_t)sizeof(session))
        session = ((uint64_t)getpid() << 32) ^ (uint64_t)mono_ms();
    if (ufd >= 0) close(ufd);

    struct remote_link link;
    remote_link_init(&link, t.out, t.in);
    struct shim_oauth oauth;
    shim_oauth_init(&oauth);
    struct auth_log_state log;
    memset(&log, 0, sizeof(log));

    if (send_hello(&link, session, proc_id, cmd_argc, cmd_argv) != 0) {
        fprintf(stderr, "backmux: error: %s: failed to send shim hello\n", host);
        shim_oauth_destroy(&oauth);
        remote_link_free(&link);
        transport_stop(&t);
        return 1;
    }

    if (getenv("BACKMUX_MCP_AUTH")) (void)backmux_write_all(STDOUT_FILENO, "starting\n", 9);
    struct termios saved_tty;
    bool tty_raw = false;
    if (isatty(STDIN_FILENO) && tcgetattr(STDIN_FILENO, &saved_tty) == 0) {
        struct termios raw = saved_tty;
        cfmakeraw(&raw);
        if (tcsetattr(STDIN_FILENO, TCSANOW, &raw) == 0) tty_raw = true;
    }

    if (pipe(g_auth_sig) == 0) {
        (void)fcntl(g_auth_sig[0], F_SETFD, FD_CLOEXEC);
        (void)fcntl(g_auth_sig[1], F_SETFD, FD_CLOEXEC);
        (void)fcntl(g_auth_sig[0], F_SETFL, O_NONBLOCK);
        (void)fcntl(g_auth_sig[1], F_SETFL, O_NONBLOCK);
    }
    struct remote_auth_approval appr = {
        .store = store, .home = home, .host = host, .harness = harness,
    };
    shim_oauth_set_approval(&oauth, remote_auth_approve_start, &appr);
    signal(SIGPIPE, SIG_IGN);
    struct sigaction sa = {.sa_handler = auth_on_signal};
    sigemptyset(&sa.sa_mask);
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGWINCH, &sa, NULL);

    uint64_t in_off = 0;
    bool stdin_eof = !isatty(STDIN_FILENO);
    int exit_rc = 255;
    bool approval_failed = false;
    int64_t cancel_deadline = 0;
    bool forced = false;
    struct backmux_event_watch decisions;
    backmux_event_watch_init(&decisions);
    bool watching = false, attempted = false;
    char lost_why[360] = "";
    for (;;) {
        if (log.exited) {
            if (WIFEXITED(log.status)) {
                exit_rc = WEXITSTATUS(log.status);
            } else if (WIFSIGNALED(log.status)) {
                exit_rc = 128 + WTERMSIG(log.status);
            } else {
                log.exited = false;
                snprintf(lost_why, sizeof(lost_why), "remote login ended with unexpected wait status %d", log.status);
                exit_rc = 255;
            }
            break;
        }
        if (cancel_deadline && mono_ms() >= cancel_deadline) {
            if (forced) {
                snprintf(lost_why, sizeof(lost_why), "no remote exit after sign-in cancellation");
                break;
            }
            unsigned char sig[4];
            remote_put_u32(sig, SIGKILL);
            (void)remote_link_send(&link, SHIM_SIGNAL, 0, sig, sizeof(sig), NULL, 0);
            forced = true;
            cancel_deadline = mono_ms() + 1500;
        }
        int64_t wait = shim_oauth_next_ms(&oauth);
        if (cancel_deadline || appr.pending) {
            int64_t left = (cancel_deadline ? cancel_deadline : appr.deadline_ms) - mono_ms();
            if (left < 0) left = 0;
            /* Some filesystems cannot notify us about decision files. */
            if (appr.pending && !watching && left > 50) left = 50;
            if (wait < 0 || left < wait) wait = left;
        }
        struct pollfd pfds[6] = {
            {.fd = stdin_eof ? -1 : STDIN_FILENO, .events = POLLIN},
            {.fd = g_auth_sig[0], .events = POLLIN},
            {.fd = t.out, .events = POLLIN},
            {.fd = remote_link_queued(&link) ? t.in : -1, .events = POLLOUT},
            {.fd = shim_oauth_wake_fd(&oauth), .events = POLLIN},
            {.fd = watching ? decisions.watch_fd : -1, .events = POLLIN},
        };
        if (poll(pfds, 6, wait > INT_MAX ? INT_MAX : (int)wait) < 0) {
            if (errno == EINTR) continue;
            snprintf(lost_why, sizeof(lost_why), "poll failed: %s", strerror(errno));
            break;
        }

        if (pfds[5].revents) {
            (void)backmux_event_watch_drain(&decisions);
            if (decisions.paths_changed || (pfds[5].revents & (POLLERR | POLLHUP | POLLNVAL))) {
                backmux_event_watch_close(&decisions);
                watching = false;
            }
        }
        if (pfds[1].revents & POLLIN) {
            unsigned char sigs[16];
            ssize_t sn = read(g_auth_sig[0], sigs, sizeof(sigs));
            for (ssize_t i = 0; i < sn; i++) {
                if (sigs[i] == SIGWINCH) {
                    struct winsize ws;
                    unsigned char p[4];
                    if (ioctl(STDIN_FILENO, TIOCGWINSZ, &ws) == 0 && ws.ws_col && ws.ws_row) {
                        remote_put_u16(p, ws.ws_col), remote_put_u16(p + 2, ws.ws_row);
                        (void)remote_link_send(&link, SHIM_WINDOW, 0, p, sizeof(p), NULL, 0);
                    }
                } else {
                    if (sigs[i] == SIGTERM && getenv("BACKMUX_MCP_AUTH") && !cancel_deadline) {
                        remote_auth_approve_cancel(&appr);
                        cancel_deadline = mono_ms() + 1500;
                    }
                    unsigned char s[4];
                    remote_put_u32(s, (uint32_t)sigs[i]);
                    (void)remote_link_send(&link, SHIM_SIGNAL, 0, s, sizeof(s), NULL, 0);
                }
            }
        }
        if (pfds[0].revents & (POLLIN | POLLHUP | POLLERR)) {
            unsigned char buf[AUTH_INPUT_CHUNK];
            ssize_t n = read(STDIN_FILENO, buf, sizeof(buf));
            if (n > 0) {
                unsigned char head[8];
                remote_put_u64(head, in_off);
                (void)remote_link_send(&link, SHIM_INPUT, 0, head, sizeof(head), buf, (size_t)n);
                in_off += (uint64_t)n;
            } else if (n == 0 || (errno != EINTR && errno != EAGAIN)) {
                stdin_eof = true;
            }
        }
        if (pfds[4].revents & POLLIN) shim_oauth_drain(&oauth, &link);
        if (pfds[2].revents & (POLLIN | POLLHUP | POLLERR)) {
            remote_link_read(&link);
            struct remote_frame f;
            while (remote_link_next(&link, &f)) {
                if (f.type == SHIM_STATE && f.len >= 17) {
                    uint64_t run = remote_get_u64(f.payload);
                    unsigned flags = f.payload[16];
                    log.live_run = (run != 0 && (flags & SHIM_STATE_STARTED) != 0);
                } else if (f.type == SHIM_LOG && f.len >= 8) {
                    if (auth_apply_log(&log, cancel_deadline ? NULL : &oauth, &link, remote_get_u64(f.payload), f.payload + 8, f.len - 8) != 0) {
                        snprintf(lost_why, sizeof(lost_why), "damaged or out-of-order log stream from shim");
                        link.closed = true;
                        break;
                    }
                } else if (f.type == SHIM_OAUTH_PORT && f.len >= 2) {
                    shim_oauth_on_port(&oauth, &link, remote_get_u16(f.payload));
                } else if (f.type == SHIM_TCP_OPEN || f.type == SHIM_TCP_DATA || f.type == SHIM_TCP_CLOSE) {
                    shim_oauth_on_tcp(&oauth, &link, &f);
                } else if (f.type == SHIM_GONE) {
                    snprintf(lost_why, sizeof(lost_why), "%.*s", (int)(f.len < 300 ? f.len : 300),
                             (const char *)f.payload);
                    link.closed = true;
                    break;
                }
            }
        }
        shim_oauth_tick(&oauth, &link);
        char appr_err[256] = "";
        if (appr.pending && !attempted) {
            char dir[BACKMUX_PATH_MAX];
            attempted = true;
            watching = !backmux_approval_dir(store, dir, sizeof(dir)) &&
                       backmux_event_watch_add_dir(&decisions, dir);
        }
        if (appr.pending) {
            enum shim_oauth_decision pd = remote_auth_approve_poll(&appr, appr_err, sizeof(appr_err));
            if (pd == SHIM_OAUTH_ALLOW) {
                shim_oauth_approve_pending(&oauth, &link);
            } else if (pd == SHIM_OAUTH_DENY) {
                unsigned char s[4];
                remote_put_u32(s, (uint32_t)SIGTERM);
                (void)remote_link_send(&link, SHIM_SIGNAL, 0, s, sizeof(s), NULL, 0);
                (void)remote_link_flush(&link);
                approval_failed = true;
                snprintf(lost_why, sizeof(lost_why), "%s", appr_err[0] ? appr_err : "sign-in approval failed");
                exit_rc = 1;
                break;
            }
        }
        if (shim_oauth_failed(&oauth, appr_err, sizeof(appr_err))) {
            unsigned char s[4];
            remote_put_u32(s, (uint32_t)SIGTERM);
            (void)remote_link_send(&link, SHIM_SIGNAL, 0, s, sizeof(s), NULL, 0);
            (void)remote_link_flush(&link);
            approval_failed = true;
            snprintf(lost_why, sizeof(lost_why), "%s", appr_err[0] ? appr_err : "sign-in approval failed");
            exit_rc = 1;
            break;
        }
        if (log.applied > log.acked) {
            unsigned char at[8];
            remote_put_u64(at, log.applied);
            if (remote_link_send(&link, SHIM_ACK, 0, at, sizeof(at), NULL, 0) == 0) log.acked = log.applied;
        }
        if (remote_link_flush(&link) != 0 || link.closed) {
            if (log.live_run && !cancel_deadline) shim_oauth_scan_flush(&oauth, NULL);
            if (shim_oauth_failed(&oauth, appr_err, sizeof(appr_err))) {
                approval_failed = true;
                snprintf(lost_why, sizeof(lost_why), "%s", appr_err[0] ? appr_err : "sign-in approval failed");
                exit_rc = 1;
            } else if (!log.exited && !lost_why[0]) {
                snprintf(lost_why, sizeof(lost_why), "connection lost before remote login exited");
            }
            break;
        }
        if (remote_link_queued(&link) < SHIM_OAUTH_QUEUE_MAX) shim_oauth_drain(&oauth, &link);
    }

    backmux_event_watch_close(&decisions);
    remote_auth_approve_cancel(&appr);
    shim_oauth_destroy(&oauth);
    if (log.exited && !approval_failed && getenv("BACKMUX_MCP_AUTH"))
        (void)backmux_write_all(STDOUT_FILENO, "login_exit\n", 11);
    if (log.exited) flush_final_ack(&link, &t, log.applied);
    if (tty_raw) (void)tcsetattr(STDIN_FILENO, TCSANOW, &saved_tty);
    if (approval_failed) {
        if (!strncmp(lost_why, "backmux: error:", 15)) fprintf(stderr, "%s\n", lost_why);
        else fprintf(stderr, "backmux: error: %s: %s\n", host, lost_why);
    } else if (!log.exited) {
        fprintf(stderr, "backmux: error: %s: %s (exit status unknown)\n", host,
                lost_why[0] ? lost_why : "connection lost before remote login exited");
    }
    if (g_auth_sig[0] >= 0) close(g_auth_sig[0]), g_auth_sig[0] = -1;
    if (g_auth_sig[1] >= 0) close(g_auth_sig[1]), g_auth_sig[1] = -1;
    free(alloc_argv);
    free(log.rec);
    remote_link_free(&link);
    transport_stop(&t);
    return exit_rc;
}
