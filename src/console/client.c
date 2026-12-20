#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/term.h"

/* Shared event loop for console attachment and log following. The caller
 * supplies the output source and input hooks, and owns terminal modes. */

/* Fallback poll interval when OS/filesystem event watches are unavailable, or
 * when a process leader exited while background children still hold its
 * process group alive (neither Linux pidfd nor macOS EVFILT_PROC provides a
 * kernel event for arbitrary process-group exit). */
#define CLIENT_FILE_FALLBACK_POLL_MS 100
/* macOS poll() never reports end-of-file on a FIFO: probe this often. */
#define CLIENT_FIFO_PROBE_MS 250

struct key_sink_ctx {
    const struct backmux_client *c;
};

static int key_sink(void *vctx, const unsigned char *bytes, size_t n) {
    const struct backmux_client *c = ((struct key_sink_ctx *)vctx)->c;
    return c->on_input ? (c->on_input(c->ctx, bytes, n) < 0 ? -1 : 0) : 0;
}

static int deliver_output(const struct backmux_client *c, const char *buf, size_t n) {
    if (c->on_output) return c->on_output(c->ctx, buf, n);
    return backmux_write_all(STDOUT_FILENO, buf, n) == 0 ? 0 : -1;
}

/* A hook's answer: <0 error, >0 stop the loop, 0 go on. */
static bool hook_stops(int rc, enum backmux_client_end *end) {
    if (rc < 0) {
        *end = BACKMUX_CLIENT_ERROR;
        return true;
    }
    if (rc > 0) {
        *end = BACKMUX_CLIENT_STOPPED;
        return true;
    }
    return false;
}

static int drain_file(const struct backmux_client *c, bool *ended) {
    char buf[4096];
    for (;;) {
        ssize_t n = read(c->out_fd, buf, sizeof(buf));
        if (n > 0) {
            int rc = deliver_output(c, buf, (size_t)n);
            if (rc != 0) return rc;
            continue;
        }
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) return -1;
        *ended = true; /* at the end of what is there so far */
        return 0;
    }
}

/* Shift-PgUp, or PgUp after the lead key, at bytes b: its length, or 0.
 * Only for a client that hands commands to the compositor. Why here and not
 * in the lead-key matcher: these are escape sequences, and the matcher
 * passes a sequence through whole to the program; a terminal sends either
 * key in one read. */
static size_t scrollback_key(const struct backmux_client *c, const unsigned char *b, size_t n) {
    if (!c->on_command || !c->keys || !c->keys->ncommands) return 0;
    bool lead = c->keys->nkeys == 2 && c->keys->pending_len == 1;
    if (!lead && n >= 6 && memcmp(b, "\x1b[5;2~", 6) == 0) return 6;
    if (lead && n >= 6 && !memcmp(b, "\033[5;5~", 6)) return 6;
    if (lead && n >= 4 && memcmp(b, "\x1b[5~", 4) == 0) return 4;
    return 0;
}

/* Plain attach reads the prefix before handing a shortcut to the mux.
 * A bare Ctrl key belongs to the program outside a command sequence. */
static size_t attach_shortcut(const struct backmux_term_detach *keys, const unsigned char *s, size_t n,
                              unsigned char *key) {
    *key = *s;
    if (!keys->ncommands || keys->nkeys != 2 || keys->esc_pass) return 1;
    bool lead = keys->pending_len == 1;
    if (*s == keys->keys[0] || (lead && *s == keys->keys[1])) return 1;
    size_t len = 1;
    if (*s == 27 && n >= 2 && s[1] == '[') {
        len = 2;
        while (len < n && len < 12 && s[len] < 0x40) len++;
        if (len >= n) return 1;
        len++;
    } else if (!lead) return 1;
    int cb = backmux_term_ctrl_chord_byte(s, len);
    if (!lead) {
        if (cb < 0 || (unsigned char)cb != keys->keys[0]) return 1;
        *key = keys->keys[0];
        return len;
    }
    if (cb >= 0 && (unsigned char)cb == keys->keys[0]) {
        *key = keys->keys[0];
        return len;
    }
    int ctrl = backmux_term_ctrl_key(s, len);
    if (ctrl < 0) return 1;
    *key = (unsigned char)ctrl;
    return len;
}

enum backmux_client_end backmux_client_run(const struct backmux_client *c) {
    struct backmux_term_signals sig;
    backmux_term_signals_install(&sig, c->want_sigint);
    enum backmux_client_end end = BACKMUX_CLIENT_OUTPUT_ENDED;
    bool input_open = c->in_fd >= 0;
    int sig_fd = backmux_term_signal_fd(&sig);
    struct key_sink_ctx ks = {c};
    struct backmux_event_watch watch;
    backmux_event_watch_init(&watch);
    int notify_slot = -1, in_slot = -1, sig_slot = -1;
    bool watch_out = false, watch_dir = false;
    bool watching = c->out_is_file && (c->file_done != NULL || (c->file_events && c->file_events->notify_fd >= 0));
    /* Arm kernel watches BEFORE the first drain/check so events between the
     * initial check and poll() stay queued and are never lost. */
    if (watching) {
        const struct backmux_file_events *ev = c->file_events;
        if (ev && ev->notify_fd >= 0) notify_slot = backmux_event_watch_add_fd(&watch, ev->notify_fd);
        if (ev && (ev->out_path || c->out_fd >= 0))
            watch_out = backmux_event_watch_add_file(&watch, c->out_fd, ev->out_path);
        if (notify_slot < 0 && ev && ev->record_dir)
            watch_dir = backmux_event_watch_add_dir(&watch, ev->record_dir);
        if (notify_slot < 0 && ev && ev->pid > 1) (void)backmux_event_watch_add_pid(&watch, ev->pid);
        if (input_open) in_slot = backmux_event_watch_add_fd(&watch, c->in_fd);
        if (sig_fd >= 0) sig_slot = backmux_event_watch_add_fd(&watch, sig_fd);
    }

    for (;;) {
        if (backmux_term_stop_signal()) {
            end = BACKMUX_CLIENT_SIGNALED;
            break;
        }
        if (backmux_term_take_resized() && c->on_resize) {
            struct winsize ws;
            if (backmux_term_size(&ws) == 0 && hook_stops(c->on_resize(c->ctx, &ws), &end)) break;
        }
        if (backmux_term_take_interrupt()) {
            if (!c->on_interrupt) {
                end = BACKMUX_CLIENT_STOPPED;
                break;
            }
            if (hook_stops(c->on_interrupt(c->ctx), &end)) break;
        }

        int file_status = BACKMUX_FILE_RUNNING;
        int deadline_ms = -1;
        if (c->out_is_file) {
            bool at_end = false;
            int rc = drain_file(c, &at_end);
            if (rc != 0 && hook_stops(rc, &end)) break;
            if (!watching) {
                end = BACKMUX_CLIENT_OUTPUT_ENDED; /* not following: what is there is all */
                break;
            }
            /* When notify_fd is active, the waiter closes it only after
             * draining output and stamping the record; do not stop early. */
            if (notify_slot < 0 && c->file_done) {
                file_status = c->file_done(c->ctx, &deadline_ms);
                if (file_status == BACKMUX_FILE_DONE) {
                    /* One final drain: output written between the last read and
                     * the end still lands. */
                    rc = drain_file(c, &at_end);
                    if (rc != 0 && hook_stops(rc, &end)) break;
                    end = BACKMUX_CLIENT_OUTPUT_ENDED;
                    break;
                }
            }
        }

        short in_revents = 0, notify_revents = 0, out_revents = 0;
        if (c->out_is_file) {
            bool have_event;
            if (notify_slot >= 0) {
                have_event = watch_out && watch.watching_path;
            } else if (file_status == BACKMUX_FILE_STAMPING) {
                /* Leader exited; rely on record_dir inotify/EVFILT_VNODE for
                 * the atomic exit-stamp rename without polling. */
                have_event = watch_dir && watch.watching_path;
            } else {
                /* Process is running. If watching_pid is false (leader exited
                 * while background children still hold the process group alive,
                 * or pidfd/EVFILT_PROC is unavailable), the OS provides no
                 * kernel event for arbitrary process-group death, so fall back
                 * to CLIENT_FILE_FALLBACK_POLL_MS. */
                have_event = watch_out && watch.watching_path && watch.watching_pid;
            }
            int timeout = have_event ? -1 : CLIENT_FILE_FALLBACK_POLL_MS;
            if (deadline_ms >= 0 && (timeout < 0 || deadline_ms < timeout)) timeout = deadline_ms;
            unsigned fired = backmux_event_watch_wait(&watch, timeout);
            if (sig_slot >= 0 && watch.extra_revents[sig_slot]) {
                backmux_term_signal_drain(&sig);
                continue;
            }
            if (fired & BACKMUX_EVENT_SIGNAL) continue;
            if (fired & BACKMUX_EVENT_ERROR) {
                end = BACKMUX_CLIENT_ERROR;
                break;
            }
            if (in_slot >= 0) in_revents = watch.extra_revents[in_slot];
            if (notify_slot >= 0) notify_revents = watch.extra_revents[notify_slot];
        } else {
            struct pollfd pfds[3];
            nfds_t nfds = 0;
            int out_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = c->out_fd, .events = POLLIN};
            int in_idx = -1, sig_idx = -1;
            if (input_open) {
                in_idx = (int)nfds;
                pfds[nfds++] = (struct pollfd){.fd = c->in_fd, .events = POLLIN};
            }
            if (sig_fd >= 0) {
                sig_idx = (int)nfds;
                pfds[nfds++] = (struct pollfd){.fd = sig_fd, .events = POLLIN};
            }
            int timeout = c->probe_fifo ? CLIENT_FIFO_PROBE_MS : -1;
            int sr = poll(pfds, nfds, timeout);
            if (sr < 0) {
                if (errno == EINTR) continue;
                end = BACKMUX_CLIENT_ERROR;
                break;
            }
            if (sig_idx >= 0 && pfds[sig_idx].revents) {
                backmux_term_signal_drain(&sig);
                continue;
            }
            out_revents = pfds[out_idx].revents;
            if (in_idx >= 0) in_revents = pfds[in_idx].revents;
        }

        /* POLLNVAL too: macOS poll() rejects character devices such as
         * /dev/null; reading one then reports its end, instead of spinning. */
        if (input_open && (in_revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL))) {
            unsigned char buf[4096];
            ssize_t n = read(c->in_fd, buf, sizeof(buf));
            bool stop = false;
            if (n > 0) {
                for (ssize_t i = 0; i < n && !stop; i++) {
                    if (!c->keys) {
                        stop = hook_stops(c->on_input ? c->on_input(c->ctx, buf, (size_t)n) : 0, &end);
                        break;
                    }
                    int completed = 0;
                    size_t hot = scrollback_key(c, buf + i, (size_t)(n - i));
                    if (hot) { /* the scrollback's keys: the compositor takes over in it */
                        c->keys->pending_len = 0;
                        stop = hook_stops(c->on_command(c->ctx, BACKMUX_MUX_CMD_SCROLLBACK), &end);
                        if (stop && c->on_rest && i + hot < (size_t)n) c->on_rest(c->ctx, buf + i + hot, (size_t)n - i - hot);
                        i += (ssize_t)hot - 1;
                        continue;
                    }
                    unsigned char key;
                    size_t used = attach_shortcut(c->keys, buf + i, (size_t)(n - i), &key);
                    i += (ssize_t)used - 1;
                    if (backmux_term_detach_feed(c->keys, key, key_sink, &ks, &completed) != 0) {
                        end = BACKMUX_CLIENT_ERROR;
                        stop = true;
                    } else if (completed == 1) {
                        stop = hook_stops(c->on_detach ? c->on_detach(c->ctx) : 1, &end);
                    } else if (completed == 2) {
                        stop = hook_stops(c->on_interrupt ? c->on_interrupt(c->ctx) : 1, &end);
                    } else if (completed == 3) {
                        stop = hook_stops(c->on_command ? c->on_command(c->ctx, c->keys->command) : 0, &end);
                        /* what was typed after the command, in the same read,
                         * is the compositor's now: never dropped */
                        if (stop && c->on_rest && i + 1 < n) c->on_rest(c->ctx, buf + i + 1, (size_t)(n - i - 1));
                    }
                }
            } else if (n == 0 || errno == EBADF) { /* end of input, or none at all */
                if (c->keys && backmux_term_detach_flush(c->keys, key_sink, &ks) != 0) {
                    end = BACKMUX_CLIENT_ERROR;
                    stop = true;
                }
                input_open = false;
                if (in_slot >= 0) {
                    backmux_event_watch_remove_fd(&watch, in_slot);
                    in_slot = -1;
                }
                if (!stop && c->on_input_end) stop = hook_stops(c->on_input_end(c->ctx), &end);
            } else if (errno != EINTR) {
                end = BACKMUX_CLIENT_ERROR;
                stop = true;
            }
            if (stop) break;
        }

        if (notify_slot >= 0 && (notify_revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL))) {
            int probe_deadline = -1;
            int done_status = c->file_done ? c->file_done(c->ctx, &probe_deadline) : BACKMUX_FILE_DONE;
            if (done_status == BACKMUX_FILE_DONE) {
                bool at_end = false;
                int rc = drain_file(c, &at_end);
                if (rc != 0 && hook_stops(rc, &end)) break;
                end = BACKMUX_CLIENT_OUTPUT_ENDED;
                break;
            }
            /* Waiter closed done_pipe without stamping the record (e.g. waiter
             * was SIGKILLed): drop done_pipe and fall back to record_dir +
             * pidfd/EVFILT_PROC watches so we wait for the running program. */
            backmux_event_watch_remove_fd(&watch, notify_slot);
            notify_slot = -1;
            const struct backmux_file_events *ev = c->file_events;
            if (ev && ev->record_dir) watch_dir = backmux_event_watch_add_dir(&watch, ev->record_dir);
            if (ev && ev->pid > 1) (void)backmux_event_watch_add_pid(&watch, ev->pid);
        }

        if (!c->out_is_file) {
            bool probe = c->probe_fifo && !(out_revents & (POLLIN | POLLHUP | POLLERR));
            if ((out_revents & (POLLIN | POLLHUP | POLLERR)) || probe) {
                char buf[4096];
                int flags = probe ? fcntl(c->out_fd, F_GETFL) : -1;
                if (flags >= 0) (void)fcntl(c->out_fd, F_SETFL, flags | O_NONBLOCK);
                ssize_t n = read(c->out_fd, buf, sizeof(buf));
                int read_errno = errno;
                if (flags >= 0) (void)fcntl(c->out_fd, F_SETFL, flags);
                errno = read_errno;
                if (n > 0) {
                    if (hook_stops(deliver_output(c, buf, (size_t)n), &end)) break;
                } else if (n == 0 || errno == ECONNRESET) {
                    /* (a reset is the source closing with our last bytes
                     * unread - it has ended all the same) */
                    end = BACKMUX_CLIENT_OUTPUT_ENDED;
                    break;
                } else if (errno != EINTR && errno != EAGAIN) {
                    end = BACKMUX_CLIENT_ERROR;
                    break;
                }
            }
        }
    }
    if (watching) backmux_event_watch_close(&watch);
    backmux_term_signals_restore(&sig);
    return end;
}
