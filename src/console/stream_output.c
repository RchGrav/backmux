#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/console_internal.h"
#include "backmux/output.h"

static int64_t now_ms(void) {
    struct timespec now = {0};
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (int64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

int backmux_console_write_wait(int fd, const void *buf, size_t n) {
    const char *p = buf;
    int64_t deadline = now_ms() + 5000;
    while (n > 0) {
        ssize_t written = write(fd, p, n);
        if (written > 0) {
            p += written;
            n -= (size_t)written;
        } else if (written < 0 && errno == EINTR) {
            continue;
        } else if (written < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            int64_t left = deadline - now_ms();
            if (left <= 0) {
                errno = ETIMEDOUT;
                return -1;
            }
            struct pollfd pfd = {.fd = fd, .events = POLLOUT};
            (void)poll(&pfd, 1, (int)left);
        } else {
            if (written == 0) errno = EIO;
            return -1;
        }
    }
    return 0;
}

int backmux_console_emit_output(int fd, bool framed, unsigned stream, const char *buf, size_t size) {
    if (!framed) return backmux_console_write_wait(fd, buf, size);
    unsigned char frame[CONSOLE_FRAME_HEADER_LEN];
    frame[0] = stream == BACKMUX_OUTPUT_STDERR ? CONSOLE_OUTPUT_STDERR : CONSOLE_OUTPUT_STDOUT;
    while (size) {
        uint16_t n = (uint16_t)(size < UINT16_MAX ? size : UINT16_MAX);
        console_store_be16(frame + 1, n);
        if (backmux_console_write_wait(fd, frame, sizeof(frame)) != 0 || backmux_console_write_wait(fd, buf, n) != 0)
            return -1;
        size -= n;
        buf += n;
    }
    return 0;
}

int backmux_console_decode_output(struct backmux_console_output_decoder *decoder, const char *buf, size_t size) {
    decoder->started = true;
    while (size) {
        if (!decoder->remaining) {
            size_t n = sizeof(decoder->header) - decoder->used;
            if (n > size) n = size;
            memcpy(decoder->header + decoder->used, buf, n);
            decoder->used += n;
            buf += n;
            size -= n;
            if (decoder->used < sizeof(decoder->header)) continue;
            decoder->used = 0;
            decoder->remaining = console_load_be16(decoder->header + 1);
            unsigned char stream = decoder->header[0];
            if ((stream != CONSOLE_OUTPUT_STDOUT && stream != CONSOLE_OUTPUT_STDERR) || !decoder->remaining) {
                errno = EPROTO;
                return -1;
            }
            decoder->fd = stream == CONSOLE_OUTPUT_STDOUT ? STDOUT_FILENO : STDERR_FILENO;
        }
        size_t n = decoder->remaining < size ? decoder->remaining : size;
        if (backmux_write_all(decoder->fd, buf, n) != 0) return -1;
        decoder->remaining -= n;
        buf += n;
        size -= n;
    }
    return 0;
}

static int emit_span(int fd, bool framed, int log, off_t *pos, off_t end, unsigned stream) {
    while (*pos < end) {
        char buf[4096];
        size_t size = end - *pos < (off_t)sizeof(buf) ? (size_t)(end - *pos) : sizeof(buf);
        ssize_t n = pread(log, buf, size, *pos);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) return -1;
        if (n == 0) return 0;
        if (backmux_console_emit_output(fd, framed, stream, buf, (size_t)n) != 0) return -1;
        *pos += n;
    }
    return 0;
}

int backmux_console_replay_output(int fd, bool framed, const char *path, off_t start) {
    int log = backmux_open_owned_file_no_symlink(path, NULL);
    if (log < 0) return -1;
    int index = backmux_output_index_open(path, false);
    int rc = 0;
    unsigned char buf[BACKMUX_OUTPUT_EVENT_SIZE];
    ssize_t size;
    while (index >= 0 && (size = read(index, buf, sizeof(buf))) == (ssize_t)sizeof(buf)) {
        struct backmux_output_event event;
        if (!backmux_output_event_decode(buf, &event)) break;
        off_t end = (off_t)(event.offset + event.length);
        if (end <= start) continue;
        if (start < (off_t)event.offset)
            rc = emit_span(fd, framed, log, &start, (off_t)event.offset, BACKMUX_OUTPUT_STDOUT);
        if (!rc && event.compressed) {
            char decoded[BACKMUX_OUTPUT_BLOCK_SIZE];
            size_t len;
            rc = backmux_output_read_compressed(log, &event, decoded, &len);
            if (!rc) rc = backmux_console_emit_output(fd, framed, event.stream, decoded, len);
            start = end;
        } else if (!rc) rc = emit_span(fd, framed, log, &start, end, event.stream);
        if (rc != 0) break;
    }
    if (index >= 0) close(index);
    close(log);
    return rc;
}
