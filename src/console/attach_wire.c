#include "backmux/config.h"
#include "backmux/console_internal.h"

/* A FIFO broker can paint as soon as it reads the signature. Include the
 * mode and initial size in that atomic write so it reflows before painting. */
int backmux_console_hello(int fd, struct console_hello hello) {
    unsigned char bytes[CONSOLE_ATTACH_MAGIC_LEN + 4 * CONSOLE_FRAME_HEADER_LEN + 1 + 4] = {0};
    memcpy(bytes, hello.split ? CONSOLE_ATTACH_SPLIT : CONSOLE_ATTACH_MAGIC, CONSOLE_ATTACH_MAGIC_LEN);
    size_t n = CONSOLE_ATTACH_MAGIC_LEN;
    if (hello.stream) {
        bytes[n] = CONSOLE_FRAME_STREAM;
        n += CONSOLE_FRAME_HEADER_LEN;
    }
    if (hello.pane || hello.no_terminal) {
        bytes[n] = CONSOLE_FRAME_NO_TERMINAL;
        console_store_be16(bytes + n + 1, hello.pane ? 1 : 0);
        n += CONSOLE_FRAME_HEADER_LEN;
        if (hello.pane) bytes[n++] = CONSOLE_PANE;
    }
    if (hello.pane) {
        bytes[n] = CONSOLE_FRAME_SIZE_V2;
        console_store_be16(bytes + n + 1, 0);
        n += CONSOLE_FRAME_HEADER_LEN;
    }
    if (hello.pane || (hello.rows && hello.cols)) {
        bytes[n] = CONSOLE_FRAME_RESIZE;
        console_store_be16(bytes + n + 1, 4);
        n += CONSOLE_FRAME_HEADER_LEN;
        console_store_be16(bytes + n, hello.rows);
        console_store_be16(bytes + n + 2, hello.cols);
        n += 4;
    }
    return backmux_console_write_wait(fd, bytes, n);
}
