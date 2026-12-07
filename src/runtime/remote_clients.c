#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "remote_relay.h"

#include <stdarg.h>

/* runtime/remote_clients.c - the relay's side of the console socket: the
 * connections the workspace, backmux attach, peek, send and wait make, as
 * they would to a broker. Each is carried on a channel to the remote broker
 * while the process is reachable. Until then an attach client sees what the
 * relay says (connecting, copying, reconnecting) and what it types goes
 * nowhere; a control request waits for the connection. */

int64_t relay_now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

void clients_init(struct relay *r) {
    for (int i = 0; i < RELAY_CLIENTS; i++) r->c[i].fd = -1;
}

static void drop(struct relay *r, struct relay_client *c, bool tell) {
    if (tell && c->ch && r->live) (void)remote_link_send(&r->link, REMOTE_CLOSE, c->ch, NULL, 0, NULL, 0);
    close(c->fd);
    free(c->held);
    free(c->out);
    memset(c, 0, sizeof(*c));
    c->fd = -1;
}

static void queue_out(struct relay *r, struct relay_client *c, const void *p, size_t n) {
    if (!c->outn) {
        ssize_t w = write(c->fd, p, n);
        if (w < 0 && errno != EAGAIN && errno != EINTR) return drop(r, c, true);
        if (w > 0) p = (const char *)p + w, n -= (size_t)w;
    }
    if (!n) return;
    if (c->outn + n > (8u << 20)) return drop(r, c, true); /* a client that stopped reading */
    unsigned char *grown = realloc(c->out, c->outn + n);
    if (!grown) return drop(r, c, true);
    memcpy(grown + c->outn, p, n);
    c->out = grown, c->outn += n;
}

void clients_accept(struct relay *r) {
    int fd = accept(r->listener, NULL, NULL);
    if (fd < 0) return;
    uid_t uid;
    if (backmux_console_peer_uid(fd, &uid) != 0 || (uid != geteuid() && uid != 0)) {
        close(fd);
        return;
    }
    for (int i = 0; i < RELAY_CLIENTS; i++) {
        if (r->c[i].fd >= 0) continue;
        (void)fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
        (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
        r->c[i].fd = fd;
        r->c[i].since = relay_now();
        return;
    }
    close(fd);
}

static void open_channel(struct relay *r, struct relay_client *c) {
    c->ch = ++r->next_ch;
    (void)remote_link_send(&r->link, REMOTE_OPEN, c->ch, NULL, 0, NULL, 0);
    if (c->kind == CL_ATTACH) {
        /* The attach starts again there: its magic, then its size. */
        (void)remote_link_send(&r->link, REMOTE_DATA, c->ch, CONSOLE_ATTACH_MAGIC, CONSOLE_ATTACH_MAGIC_LEN,
                               c->has_resize ? c->resize : NULL, c->has_resize ? sizeof(c->resize) : 0);
    } else if (c->kind == CL_CONTROL || c->kind == CL_RAW) {
        (void)remote_link_send(&r->link, REMOTE_DATA, c->ch, c->head, c->hlen, c->held, c->heldn);
        free(c->held);
        c->held = NULL, c->heldn = 0;
    }
}

/* An attach client's bytes, read frame by frame for its size: what it says
 * the size is now is what a later connection starts with. */
static void note_frames(struct relay_client *c, const unsigned char *p, size_t n) {
    while (n) {
        if (c->fhn < 3) {
            c->fh[c->fhn++] = *p++, n--;
            if (c->fhn == 3) c->fleft = (size_t)c->fh[1] << 8 | c->fh[2], c->rzn = 0;
            if (c->fhn == 3 && !c->fleft) c->fhn = 0;
            continue;
        }
        size_t take = n < c->fleft ? n : c->fleft;
        if (c->fh[0] == CONSOLE_FRAME_RESIZE)
            for (size_t i = 0; i < take && c->rzn < 4; i++) c->rz[c->rzn++] = p[i];
        p += take, n -= take, c->fleft -= take;
        if (c->fleft) continue;
        if (c->fh[0] == CONSOLE_FRAME_RESIZE && c->rzn == 4) {
            memcpy(c->resize, c->fh, 3);
            memcpy(c->resize + 3, c->rz, 4);
            c->has_resize = true;
        }
        c->fhn = 0;
    }
}

static void hold(struct relay *r, struct relay_client *c, const unsigned char *p, size_t n) {
    if (c->heldn + n > RELAY_HELD) return drop(r, c, false);
    unsigned char *grown = realloc(c->held, c->heldn + n);
    if (!grown) return drop(r, c, false);
    memcpy(grown + c->heldn, p, n);
    c->held = grown, c->heldn += n;
}

/* The first bytes say what a client is: the control magic, the attach
 * magic, or anything else (a raw attach), as the broker decides. */
static void sniff(struct relay *r, struct relay_client *c, const unsigned char *p, size_t n) {
    while (n && c->hlen < sizeof(c->head)) c->head[c->hlen++] = *p++, n--;
    if (c->hlen < sizeof(c->head)) {
        bool control = !memcmp(c->head, CONSOLE_CONTROL_MAGIC, c->hlen), attach = !memcmp(c->head, CONSOLE_ATTACH_MAGIC, c->hlen);
        if (control || attach) return;
    }
    c->kind = !memcmp(c->head, CONSOLE_CONTROL_MAGIC, sizeof(c->head)) ? CL_CONTROL
            : !memcmp(c->head, CONSOLE_ATTACH_MAGIC, sizeof(c->head)) ? CL_ATTACH : CL_RAW;
    if (c->kind == CL_ATTACH) c->hlen = 0;
    if (r->live) {
        if (c->kind == CL_ATTACH) open_channel(r, c);
        else {
            open_channel(r, c);
            if (n) (void)remote_link_send(&r->link, REMOTE_DATA, c->ch, p, n, NULL, 0);
            return;
        }
    } else if (c->kind != CL_ATTACH) {
        hold(r, c, p, n);
        return;
    }
    note_frames(c, p, n);
    if (r->live && n) (void)remote_link_send(&r->link, REMOTE_DATA, c->ch, p, n, NULL, 0);
}

static void client_bytes(struct relay *r, struct relay_client *c, const unsigned char *p, size_t n) {
    if (c->kind == CL_SNIFF) return sniff(r, c, p, n);
    if (c->kind == CL_ATTACH) note_frames(c, p, n);
    if (r->live && c->ch) (void)remote_link_send(&r->link, REMOTE_DATA, c->ch, p, n, NULL, 0);
    else if (c->kind != CL_ATTACH) hold(r, c, p, n);
}

int clients_poll(struct relay *r, struct pollfd *p, int *idx, bool room) {
    int n = 0;
    for (int i = 0; i < RELAY_CLIENTS; i++) {
        idx[i] = -1;
        if (r->c[i].fd < 0) continue;
        idx[i] = n;
        p[n++] = (struct pollfd){.fd = r->c[i].fd, .events = (short)((room ? POLLIN : 0) | (r->c[i].outn ? POLLOUT : 0))};
    }
    return n;
}

void clients_pump(struct relay *r, const struct pollfd *p, const int *idx) {
    for (int i = 0; i < RELAY_CLIENTS; i++) {
        struct relay_client *c = &r->c[i];
        if (c->fd < 0 || idx[i] < 0) continue;
        short re = p[idx[i]].revents;
        if ((re & POLLOUT) && c->outn) {
            ssize_t w = write(c->fd, c->out, c->outn);
            if (w > 0) {
                memmove(c->out, c->out + w, c->outn - (size_t)w);
                c->outn -= (size_t)w;
            } else if (w < 0 && errno != EAGAIN && errno != EINTR) {
                drop(r, c, true);
                continue;
            }
        }
        if (re & (POLLIN | POLLHUP | POLLERR)) {
            unsigned char buf[32768];
            ssize_t n = read(c->fd, buf, sizeof(buf));
            if (n > 0) client_bytes(r, c, buf, (size_t)n);
            else if (n == 0 || (errno != EAGAIN && errno != EINTR)) drop(r, c, true);
        }
    }
}

void clients_link_up(struct relay *r) {
    for (int i = 0; i < RELAY_CLIENTS; i++)
        if (r->c[i].fd >= 0 && r->c[i].kind != CL_SNIFF) open_channel(r, &r->c[i]);
}

/* A client let go: what is queued for it first, then, for a control client
 * given why, the error that answers its request. */
static void refuse(struct relay *r, struct relay_client *c, const char *why) {
    if (c->kind == CL_CONTROL && why) {
        char reply[300];
        int n = snprintf(reply + 4, sizeof(reply) - 4, "error %s\n", why);
        console_store_be32((unsigned char *)reply, (uint32_t)n);
        queue_out(r, c, reply, (size_t)n + 4);
        if (c->fd < 0) return;
    }
    if (c->outn) {
        (void)fcntl(c->fd, F_SETFL, fcntl(c->fd, F_GETFL) & ~O_NONBLOCK);
        (void)backmux_write_all(c->fd, c->out, c->outn);
    }
    drop(r, c, false);
}

void clients_link_down(struct relay *r) {
    char why[200];
    snprintf(why, sizeof(why), "the connection to %s was lost before the answer came; reconnecting", r->launch->host);
    for (int i = 0; i < RELAY_CLIENTS; i++) {
        struct relay_client *c = &r->c[i];
        if (c->fd < 0) continue;
        bool carried = c->ch != 0;
        c->ch = 0;
        /* A request carried on the lost connection has no answer; one still
         * waiting for a connection goes on waiting. */
        if (carried && (c->kind == CL_CONTROL || c->kind == CL_RAW)) {
            refuse(r, c, why);
            continue;
        }
        c->since = relay_now();
    }
}

void clients_expire(struct relay *r, int64_t now) {
    if (r->live || !r->started) return; /* before the first connection, requests wait for it */
    char why[200];
    snprintf(why, sizeof(why), "the connection to %s is lost; reconnecting", r->launch->host);
    for (int i = 0; i < RELAY_CLIENTS; i++) {
        struct relay_client *c = &r->c[i];
        if (c->fd >= 0 && (c->kind == CL_CONTROL || c->kind == CL_RAW) && now - c->since >= RELAY_HOLD_MS) refuse(r, c, why);
    }
}

static struct relay_client *by_channel(struct relay *r, uint32_t ch) {
    for (int i = 0; i < RELAY_CLIENTS; i++)
        if (r->c[i].fd >= 0 && r->c[i].ch == ch) return &r->c[i];
    return NULL;
}

void clients_data(struct relay *r, uint32_t ch, const unsigned char *p, size_t n) {
    struct relay_client *c = by_channel(r, ch);
    if (c) queue_out(r, c, p, n);
}

void clients_closed(struct relay *r, uint32_t ch) {
    struct relay_client *c = by_channel(r, ch);
    if (!c) return;
    /* What is still queued for it goes out first. */
    if (c->outn) {
        (void)fcntl(c->fd, F_SETFL, fcntl(c->fd, F_GETFL) & ~O_NONBLOCK);
        (void)backmux_write_all(c->fd, c->out, c->outn);
    }
    drop(r, c, false);
}

void clients_say(struct relay *r, const char *fmt, ...) {
    char text[600];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(text, sizeof(text), fmt, ap);
    va_end(ap);
    if (n <= 0) return;
    if ((size_t)n >= sizeof(text)) n = (int)sizeof(text) - 1;
    for (int i = 0; i < RELAY_CLIENTS; i++)
        if (r->c[i].fd >= 0 && (r->c[i].kind == CL_ATTACH || r->c[i].kind == CL_RAW)) queue_out(r, &r->c[i], text, (size_t)n);
}

void clients_finish(struct relay *r, const char *why) {
    for (int i = 0; i < RELAY_CLIENTS; i++) {
        struct relay_client *c = &r->c[i];
        if (c->fd < 0) continue;
        refuse(r, c, c->kind == CL_CONTROL && !c->ch ? why : NULL);
    }
}
