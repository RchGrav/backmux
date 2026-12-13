/* The log viewer: the terminal the viewer draws on, its keys, and the bars it draws.
 */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/log_viewer.h"
#include "viewer.h"

static int read_byte(unsigned char *out);
static enum viewer_key arrow_final_key(unsigned char f);
static void put_bar_text(char *bar, size_t width, size_t pos, const char *text);

/* A frame being put together. While one is open, what is written to the
 * terminal is kept here, and viewer_frame_end writes it in one piece. Why:
 * the page was written in hundreds of small writes, and a terminal shows
 * whatever has arrived; at sixty frames a second that is tearing. The
 * viewer is one per process, so the buffer is too. */
static struct {
    char *bytes;
    size_t len, cap;
    bool open;
} frame;

static int write_now(int fd, const char *buf, size_t n);

void viewer_frame_begin(void) {
    frame.open = true;
    frame.len = 0;
}

int viewer_frame_end(void) {
    frame.open = false;
    int rc = write_now(STDOUT_FILENO, frame.bytes, frame.len);
    frame.len = 0;
    return rc;
}

int viewer_write_all(int fd, const char *buf, size_t n) {
    if (frame.open && fd == STDOUT_FILENO) {
        if (frame.len + n > frame.cap) {
            size_t cap = frame.cap ? frame.cap : 16384;
            while (cap < frame.len + n) cap *= 2;
            char *grown = realloc(frame.bytes, cap);
            if (!grown) return -1;
            frame.bytes = grown;
            frame.cap = cap;
        }
        memcpy(frame.bytes + frame.len, buf, n);
        frame.len += n;
        return 0;
    }
    return write_now(fd, buf, n);
}

static int write_now(int fd, const char *buf, size_t n) {
    while (n > 0) {
        ssize_t w = write(fd, buf, n);
        if (w < 0) { if (errno == EINTR) continue; return -1; }
        buf += w;
        n -= (size_t)w;
    }
    return 0;
}

int viewer_puts(const char *s) {
    return viewer_write_all(STDOUT_FILENO, s, strlen(s));
}

int viewer_raw_terminal_enter(struct raw_terminal *raw) {
    memset(raw, 0, sizeof(*raw));
    if (tcgetattr(STDIN_FILENO, &raw->original) != 0) return -1;
    struct termios t = raw->original;
    /* ISIG off: Ctrl-C reaches the viewer as a byte and quits through the
     * cleanup path, and Ctrl-Z suspends deliberately (terminal restored)
     * instead of stopping the group inside the alternate screen. */
    t.c_lflag &= (tcflag_t)~(ICANON | ECHO | IEXTEN | ISIG);
    t.c_iflag &= (tcflag_t)~(IXON | ICRNL | BRKINT | INPCK | ISTRIP);
    t.c_oflag &= (tcflag_t)~(OPOST);
    t.c_cflag |= CS8;
    t.c_cc[VMIN] = 1;
    t.c_cc[VTIME] = 0;
    if (tcsetattr(STDIN_FILENO, TCSANOW, &t) != 0) return -1;
    raw->active = true;
    /* SGR coordinates and button motion for wheel scrolling and scrubbing. */
    if (viewer_puts("\033[?1049h\033[?25l\033[?1006h\033[?1002h") != 0) return -1;
    return 0;
}

void viewer_raw_terminal_leave(struct raw_terminal *raw) {
    viewer_puts("\033[?1002l\033[?1006l\033[?25h\033[?1049l");
    if (raw->active) {
        tcsetattr(STDIN_FILENO, TCSAFLUSH, &raw->original);
        raw->active = false;
    }
}

static int read_byte(unsigned char *out) {
    while (1) {
        ssize_t n = read(STDIN_FILENO, out, 1);
        if (n == 1) return 0;
        if (n < 0 && errno == EINTR) continue;
        return -1;
    }
}

bool viewer_byte_ready(int timeout_ms) {
    struct pollfd pfd = { .fd = STDIN_FILENO, .events = POLLIN, .revents = 0 };
    int ready;
    do {
        ready = poll(&pfd, 1, timeout_ms);
    } while (ready < 0 && errno == EINTR);
    return ready > 0;
}

/* Ctrl-C and Ctrl-D close the viewer. The escape parser handles lone Esc. */
static const struct { unsigned char byte; enum viewer_key key; } viewer_ctrl_keys[] = {
    {3, VIEWER_KEY_QUIT},        {4, VIEWER_KEY_QUIT},           /* Ctrl-C, Ctrl-D */
    {26, VIEWER_KEY_SUSPEND},    {7, VIEWER_KEY_JUMP},           /* Ctrl-Z, Ctrl-G */
    {8, VIEWER_KEY_HELP},        {12, VIEWER_KEY_LINE_NUMBERS},  /* Ctrl-H, Ctrl-L */
    {18, VIEWER_KEY_RESET},      {20, VIEWER_KEY_TS_CYCLE},      /* Ctrl-R, Ctrl-T */
    {21, VIEWER_KEY_TZ_TOGGLE},  {23, VIEWER_KEY_WRAP_TOGGLE},   /* Ctrl-U, Ctrl-W */
    {25, VIEWER_KEY_SOURCE_COL}, {127, VIEWER_KEY_BACKSPACE},
    {6, VIEWER_KEY_PAGE_DOWN},   {2, VIEWER_KEY_PAGE_UP},        /* Ctrl-F, Ctrl-B */
    {16, VIEWER_KEY_CTRL_P},                                     /* attach return */
    {22, VIEWER_KEY_QUOTE},                                      /* Ctrl-V */
};

/* Arrow/Home/End final bytes shared by the SS3 (ESC O) and CSI (ESC [) forms. */
static enum viewer_key arrow_final_key(unsigned char f) {
    if (f == 'A') return VIEWER_KEY_UP;
    if (f == 'B') return VIEWER_KEY_DOWN;
    if (f == 'H') return VIEWER_KEY_TOP;
    if (f == 'F') return VIEWER_KEY_BOTTOM;
    return VIEWER_KEY_NONE;
}

enum viewer_key viewer_read_key(unsigned char *printable, int timeout_ms, struct viewer_pointer *pointer) {
    unsigned char c = 0;
    *printable = 0;
    if (timeout_ms >= 0 && !viewer_byte_ready(timeout_ms)) return VIEWER_KEY_NONE;
    if (read_byte(&c) != 0) return VIEWER_KEY_QUIT;
    if (c == '\r' || c == '\n') *printable = c;
    if (c == ' ' || c == '\r' || c == '\n') return c == ' ' ? VIEWER_KEY_TOGGLE : VIEWER_KEY_DOWN;
    for (size_t i = 0; i < sizeof(viewer_ctrl_keys) / sizeof(viewer_ctrl_keys[0]); i++) {
        if (viewer_ctrl_keys[i].byte == c) return viewer_ctrl_keys[i].key;
    }
    if (c == 27) {
        /* A lone Esc is the quit key; an Esc with bytes right behind it is
         * the start of an arrow/page/home/end sequence. */
        if (!viewer_byte_ready(50)) return VIEWER_KEY_QUIT;
        unsigned char a = 0;
        if (read_byte(&a) != 0) return VIEWER_KEY_QUIT;
        if (a == 'O') {
            unsigned char b = 0;
            if (read_byte(&b) != 0) return VIEWER_KEY_QUIT;
            return arrow_final_key(b);
        }
        /* Esc followed by anything that is not a recognized sequence keeps
         * Esc's meaning: quit. (This also covers Esc immediately chased by
         * the pty EOF byte when piped input closes.) */
        if (a != '[') return VIEWER_KEY_QUIT;
        unsigned char seq[32];
        size_t n = 0;
        while (n + 1 < sizeof(seq)) {
            if (read_byte(&seq[n]) != 0) return VIEWER_KEY_QUIT;
            unsigned char ch = seq[n++];
            if (ch >= 0x40 && ch <= 0x7e) break;
        }
        if (n == 0) return VIEWER_KEY_NONE;
        unsigned char final = seq[n - 1];
        if (seq[0] == '<') {
            unsigned btn, col, row;
            seq[n] = '\0';
            if ((final != 'M' && final != 'm') ||
                sscanf((const char *)seq, "<%3u;%9u;%9u", &btn, &col, &row) != 3 || !col || !row)
                return VIEWER_KEY_NONE;
            if (btn & 64) return (btn & 1) ? VIEWER_KEY_WHEEL_DOWN : VIEWER_KEY_WHEEL_UP;
            if (!pointer || (btn & 3)) return VIEWER_KEY_NONE;
            *pointer = (struct viewer_pointer){.col = col, .row = row, .motion = (btn & 32) != 0, .release = final == 'm'};
            return VIEWER_KEY_POINTER;
        }
        if (final != '~') return arrow_final_key(final);
        {
            long param = 0;
            for (size_t i = 0; i + 1 < n && isdigit(seq[i]); i++) param = param * 10 + (long)(seq[i] - '0');
            if (param == 5) return VIEWER_KEY_PAGE_UP;
            if (param == 6) return VIEWER_KEY_PAGE_DOWN;
            if (param == 1 || param == 7) return VIEWER_KEY_TOP;
            if (param == 4 || param == 8) return VIEWER_KEY_BOTTOM;
        }
        return VIEWER_KEY_NONE;
    }
    if (isprint(c) || c >= 0x80) {
        *printable = c;
        return VIEWER_KEY_PRINTABLE;
    }
    return VIEWER_KEY_NONE;
}

const char *viewer_run_label(const struct viewer_state *state) {
    if (state->context.run_id && *state->context.run_id) return state->context.run_id;
    return state->title && *state->title ? state->title : "-";
}

static void put_bar_text(char *bar, size_t width, size_t pos, const char *text) {
    if (!bar || !text || pos >= width) return;
    size_t room = width - pos;
    size_t n = strlen(text);
    if (n <= room) { memcpy(bar + pos, text, n); return; }
    if (room >= 4) {
        memcpy(bar + pos, text, room - 3);
        memcpy(bar + pos + room - 3, "...", 3);
    } else {
        memcpy(bar + pos, text, room);
    }
}

/* A chrome bar: left text at column 0, right text flush to the edge. */
char *viewer_make_bar(size_t width, const char *left, const char *right) {
    char *bar = malloc(width + 1);
    if (!bar) return NULL;
    memset(bar, ' ', width);
    bar[width] = '\0';
    put_bar_text(bar, width, 0, left);
    size_t rlen = strlen(right);
    if (rlen < width) put_bar_text(bar, width, width - rlen, right);
    return bar;
}

/* Sanitized bounded emit: printable bytes and tabs pass, the rest blank;
 * stops at the record's newline. */
int viewer_put_capped(const char *s, size_t max) {
    size_t n = 0;
    for (const unsigned char *p = (const unsigned char *)s; *p && *p != '\n' && n < max; p++, n++) {
        char out = (isprint(*p) || *p == '\t') ? (char)*p : ' ';
        if (viewer_write_all(STDOUT_FILENO, &out, 1) != 0) return -1;
    }
    return 0;
}
