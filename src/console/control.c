#include "backmux/config.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/console_internal.h"

/* Client side of the broker's control protocol (see console_internal.h):
 * magic, one be32-length request, one be32-length reply. Reads block until
 * the broker replies or the connection closes. A wait without a timeout
 * can remain pending indefinitely. */

static int read_full(int fd, void *buf, size_t n) {
    unsigned char *p = buf;
    while (n > 0) {
        ssize_t r = read(fd, p, n);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) {
            if (r == 0) errno = ECONNRESET;
            return -1;
        }
        p += r;
        n -= (size_t)r;
    }
    return 0;
}

int backmux_console_request(const char *sock_path, const char *request, size_t request_len,
                         unsigned char **reply, size_t *reply_len) {
    *reply = NULL;
    *reply_len = 0;
    if (request_len > BACKMUX_CONSOLE_MAX_REQUEST) {
        /* The broker would refuse it mid-write (a bare EPIPE here); say why. */
        errno = EMSGSIZE;
        return -1;
    }
    int output = -1;
    int fd = backmux_open_channel(sock_path, 'C', &output);
    if (fd < 0 && errno == EBUSY) {
        *reply = (unsigned char *)strdup("error busy\n");
        if (!*reply) return -1;
        *reply_len = strlen((const char *)*reply);
        return 0;
    }
    if (fd < 0) return -1;
    struct sigaction ign, old;
    memset(&ign, 0, sizeof(ign));
    ign.sa_handler = SIG_IGN;
    sigemptyset(&ign.sa_mask);
    sigaction(SIGPIPE, &ign, &old);
    unsigned char hdr[CONSOLE_CONTROL_MAGIC_LEN + 4];
    memcpy(hdr, CONSOLE_CONTROL_MAGIC, CONSOLE_CONTROL_MAGIC_LEN);
    console_store_be32(hdr + CONSOLE_CONTROL_MAGIC_LEN, (uint32_t)request_len);
    int rc = -1;
    unsigned char lenbuf[4];
    size_t skip = (fd == output) ? 0 : CONSOLE_CONTROL_MAGIC_LEN;
    /* A broker with every slot taken answers "error busy" and closes at once,
     * possibly while we are still writing: the write then fails (EPIPE) with
     * that answer already waiting. Read it, so the caller retries as for any
     * busy reply; nothing was acted on. */
    int write_errno = 0;
    if (backmux_write_all(output, hdr + skip, sizeof(hdr) - skip) != 0 ||
        backmux_write_all(output, request, request_len) != 0) {
        write_errno = errno;
        if (write_errno != EPIPE && write_errno != ECONNRESET) goto out;
    }
    if (read_full(fd, lenbuf, 4) != 0) {
        if (write_errno) errno = write_errno;
        goto out;
    }
    uint32_t n = console_load_be32(lenbuf);
    if (n > (64u << 20)) {
        errno = EPROTO;
        goto out;
    }
    *reply = malloc((size_t)n + 1);
    if (!*reply) goto out;
    if (read_full(fd, *reply, n) != 0) {
        free(*reply);
        *reply = NULL;
        goto out;
    }
    (*reply)[n] = '\0';
    *reply_len = n;
    rc = 0;
out:
    {
        int saved = errno;
        sigaction(SIGPIPE, &old, NULL);
        if (fd != output) close(output);
        close(fd);
        errno = saved;
    }
    return rc;
}
