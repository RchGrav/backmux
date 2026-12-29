#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/term.h"

/* The person's terminal, while a backmux client has it: the input mode it is
 * put in and handed back from, and the signals that must not leave it in that
 * mode. One copy, so the attach client and the log follower restore a
 * terminal the same way. */

int backmux_term_input_enter(int fd, enum backmux_term_input_mode mode, struct backmux_term_saved *saved) {
    memset(saved, 0, sizeof(*saved));
    if (mode == BACKMUX_TERM_INPUT_AS_IS || !isatty(fd) || tcgetattr(fd, &saved->t) != 0) return 0;
    struct termios t = saved->t;
    if (mode == BACKMUX_TERM_INPUT_RAW) {
        cfmakeraw(&t);
    } else {
        /* Key by key, for a client that reads keys itself (detach keys,
         * Ctrl-C) but leaves output as it was: no line buffering, no echo, no
         * signals from keys, and no Ctrl-S/Ctrl-Q flow control. Output processing stays, so "\n" still starts a
         * new line. */
        t.c_lflag &= (tcflag_t) ~(ICANON | ECHO | ISIG | IEXTEN);
        t.c_iflag &= (tcflag_t) ~(IXON | ICRNL);
        t.c_cc[VMIN] = 1;
        t.c_cc[VTIME] = 0;
    }
    /* TCSADRAIN, not TCSAFLUSH: keys typed before the client took the
     * terminal are kept and reach the program. */
    if (tcsetattr(fd, TCSADRAIN, &t) != 0) return -1;
    saved->saved = true;
    saved->fd = fd;
    return 0;
}

void backmux_term_input_handoff(const struct backmux_term_saved *saved, bool leaving) {
    /* Input mapping happens when a byte arrives, before the next read. Keep
     * echo and canonical editing off until the console releases the display. */
    struct termios t;
    if (!saved->saved || tcgetattr(saved->fd, &t) != 0) return;
    const tcflag_t mask = ICRNL | INLCR | IGNCR;
    tcflag_t flags = (t.c_iflag & ~mask) | (leaving ? saved->t.c_iflag & mask : 0);
    if (t.c_iflag != flags) {
        t.c_iflag = flags;
        (void)tcsetattr(saved->fd, TCSANOW, &t);
    }
}

void backmux_term_input_restore(struct backmux_term_saved *saved) {
    if (!saved->saved) return;
    /* TCSADRAIN, not TCSAFLUSH: preserve unread input typed for the outer shell. */
    (void)tcsetattr(saved->fd, TCSADRAIN, &saved->t);
    saved->saved = false;
}

/* ---- signals that must not leave the terminal behind ---------------------- */

static volatile sig_atomic_t g_resized = 0;
static volatile sig_atomic_t g_stop_sig = 0;
static volatile sig_atomic_t g_interrupted = 0;
static volatile sig_atomic_t g_sig_wake_fd = -1;

static void wake_signal_pipe(void) {
    int fd = (int)g_sig_wake_fd;
    if (fd >= 0) {
        int saved = errno;
        char b = 1;
        ssize_t n = write(fd, &b, 1);
        (void)n;
        errno = saved;
    }
}

static void on_winch(int signo) {
    (void)signo;
    g_resized = 1;
    wake_signal_pipe();
}

/* SIGTERM or SIGHUP: leave the loop, give the terminal back as it was, then
 * die of the signal as the default action would have. */
static void on_stop(int signo) {
    g_stop_sig = signo;
    wake_signal_pipe();
}

static void on_interrupt(int signo) {
    (void)signo;
    g_interrupted = 1;
    wake_signal_pipe();
}

static bool install(int sig, void (*fn)(int), struct sigaction *old) {
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = fn;
    sigemptyset(&sa.sa_mask); /* no SA_RESTART: poll and read see EINTR */
    return sigaction(sig, &sa, old) == 0;
}

static void set_nonblock(int fd) {
    int fl = fcntl(fd, F_GETFL);
    if (fl >= 0) (void)fcntl(fd, F_SETFL, fl | O_NONBLOCK);
}

void backmux_term_signals_install(struct backmux_term_signals *s, bool want_interrupt) {
    memset(s, 0, sizeof(*s));
    s->sig_pipe[0] = s->sig_pipe[1] = -1;
    s->prev_wake_fd = (int)g_sig_wake_fd;
    if (backmux_cloexec_pipe(s->sig_pipe) == 0) {
        set_nonblock(s->sig_pipe[0]);
        set_nonblock(s->sig_pipe[1]);
        g_sig_wake_fd = s->sig_pipe[1];
    }
    g_resized = 1; /* the first pass reports the starting size */
    g_stop_sig = 0;
    g_interrupted = 0;
    s->have_winch = install(SIGWINCH, on_winch, &s->old_winch);
    s->have_pipe = install(SIGPIPE, SIG_IGN, &s->old_pipe);
    s->have_term = install(SIGTERM, on_stop, &s->old_term);
    s->have_hup = install(SIGHUP, on_stop, &s->old_hup);
    /* A signal the caller ignores (nohup) stays ignored. */
    if (s->have_term && s->old_term.sa_handler == SIG_IGN) sigaction(SIGTERM, &s->old_term, NULL);
    if (s->have_hup && s->old_hup.sa_handler == SIG_IGN) sigaction(SIGHUP, &s->old_hup, NULL);
    if (want_interrupt) s->have_int = install(SIGINT, on_interrupt, &s->old_int);
}

int backmux_term_signal_fd(const struct backmux_term_signals *s) {
    return s ? s->sig_pipe[0] : -1;
}

void backmux_term_signal_drain(const struct backmux_term_signals *s) {
    if (!s || s->sig_pipe[0] < 0) return;
    char buf[64];
    for (;;) {
        ssize_t n = read(s->sig_pipe[0], buf, sizeof(buf));
        if (n > 0) continue;
        if (n < 0 && errno == EINTR) continue;
        break;
    }
}

bool backmux_term_take_resized(void) {
    if (!g_resized) return false;
    g_resized = 0;
    return true;
}

int backmux_term_stop_signal(void) {
    return g_stop_sig;
}

bool backmux_term_take_interrupt(void) {
    if (!g_interrupted) return false;
    g_interrupted = 0;
    return true;
}

void backmux_term_signals_restore(struct backmux_term_signals *s) {
    if (s->have_winch) sigaction(SIGWINCH, &s->old_winch, NULL);
    if (s->have_pipe) sigaction(SIGPIPE, &s->old_pipe, NULL);
    if (s->have_term) sigaction(SIGTERM, &s->old_term, NULL);
    if (s->have_hup) sigaction(SIGHUP, &s->old_hup, NULL);
    if (s->have_int) sigaction(SIGINT, &s->old_int, NULL);
    g_sig_wake_fd = s->prev_wake_fd;
    if (s->sig_pipe[0] >= 0) close(s->sig_pipe[0]);
    if (s->sig_pipe[1] >= 0) close(s->sig_pipe[1]);
    memset(s, 0, sizeof(*s));
    s->sig_pipe[0] = s->sig_pipe[1] = -1;
    s->prev_wake_fd = -1;
}

void backmux_term_reraise_stop(void) {
    int sig = g_stop_sig;
    if (!sig) return;
    /* The terminal is restored; now end as the signal meant us to. */
    signal(sig, SIG_DFL);
    raise(sig);
}

int backmux_term_size(struct winsize *ws) {
    memset(ws, 0, sizeof(*ws));
    if (ioctl(STDIN_FILENO, TIOCGWINSZ, ws) == 0 && ws->ws_row > 0 && ws->ws_col > 0) return 0;
    if (ioctl(STDOUT_FILENO, TIOCGWINSZ, ws) == 0 && ws->ws_row > 0 && ws->ws_col > 0) return 0;
    return -1;
}

/* Where the person's cursor is (1-based), asked of their terminal (DSR 6):
 * 0 when it does not answer within a moment. Keys typed meanwhile are
 * dropped with the answer - it takes a few milliseconds. */
void backmux_term_ask_cursor(unsigned short *row, unsigned short *col) {
    *row = *col = 0;
    struct backmux_term_saved saved;
    memset(&saved, 0, sizeof(saved));
    if (backmux_term_input_enter(STDIN_FILENO, BACKMUX_TERM_INPUT_RAW, &saved) != 0 || !saved.saved) return;
    if (backmux_write_all(STDOUT_FILENO, "\033[6n", 4) == 0) {
        char buf[64];
        size_t n = 0;
        int64_t until = backmux_monotonic_ms() + 300;
        while (n < sizeof(buf) - 1) {
            int64_t left = until - backmux_monotonic_ms();
            if (left <= 0) break;
            struct pollfd p = {.fd = STDIN_FILENO, .events = POLLIN};
            int ready = poll(&p, 1, (int)left);
            if (ready < 0) {
                if (errno == EINTR) continue;
                break;
            }
            if (ready == 0) break;
            ssize_t k = read(STDIN_FILENO, buf + n, sizeof(buf) - 1 - n);
            if (k <= 0) break;
            n += (size_t)k;
            buf[n] = '\0';
            if (memchr(buf, 'R', n)) break;
        }
        buf[n] = '\0';
        const char *esc = strstr(buf, "\033[");
        unsigned r = 0, c = 0;
        if (esc && sscanf(esc + 2, "%u;%uR", &r, &c) == 2 && r > 0 && c > 0 && r < 10000 && c < 10000) {
            *row = (unsigned short)r;
            *col = (unsigned short)c;
        }
    }
    backmux_term_input_restore(&saved);
}
