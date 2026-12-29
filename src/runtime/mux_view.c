/* A capture returns a serialized frame through a private file. Open the
 * reader before submitting the request so the compositor can unlink it.
 * Input actions send bounded pointer, key, text, and paste requests to the
 * active compositor view. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/screen.h"
#include <sys/mman.h>

#define MUX_KEYS_CHUNK_MAX 64
#define MUX_PASTE_INLINE_MAX 60

static const char mux_send_usage[] =
    "usage: backmux send --mux [TEXT]... [--text TEXT] [-k KEY]...\n"
    "                 [--keys \"K1 K2\"] [--enter] [--paste TEXT|-] [--stdin]\n"
    "                 [--mouse ACTION,COL,ROW[,END_COL,END_ROW]]\n"
    "                 [--viewport pan,DX,DY|corner|reveal|fit|zoom,keep|zoom,fit]\n"
    "       backmux send --mux --share BROKER_ID|off\n";

static int request_verb(const struct backmux_store *store, const char *action, const char *verb) {
    const char *id = getenv("BACKMUX_VIEW_SESSION");
    if (!id) id = "-";
    char req[240], answer[512];
    if (strlen(action) > 150 || strpbrk(action, " \t\n\r") || !*action ||
        backmux_checked_snprintf(req, sizeof(req), "view %s %s", id, action) != 0) {
        fprintf(stderr, "backmux: invalid --mux action; see backmux help send\n");
        return 1;
    }
    if (backmux_ask_terminal(store, req, 3000, verb, answer, sizeof(answer)) != 0) return 1;
    if (strncmp(answer, "ok", 2)) {
        fprintf(stderr, "backmux: %s\n", answer);
        return 1;
    }
    return 0;
}

enum mux_op_kind { MUX_OP_KEYS, MUX_OP_PASTE_INLINE, MUX_OP_PASTE_START, MUX_OP_PASTE_END, MUX_OP_MOUSE, MUX_OP_VIEWPORT };

struct mux_op {
    enum mux_op_kind kind;
    size_t off, len;
};

struct mux_batch {
    unsigned char *buf;
    size_t len, cap;
    struct mux_op *ops;
    size_t nops, op_cap;
};

static void batch_free(struct mux_batch *b) {
    free(b->buf);
    free(b->ops);
}

static int batch_reserve_bytes(struct mux_batch *b, size_t add) {
    if (b->len + add <= b->cap) return 0;
    size_t cap = b->cap ? b->cap : 256;
    while (cap < b->len + add) cap *= 2;
    unsigned char *p = realloc(b->buf, cap);
    if (!p) return -1;
    b->buf = p;
    b->cap = cap;
    return 0;
}

static int batch_push_op(struct mux_batch *b, enum mux_op_kind kind, const void *data, size_t n) {
    size_t off = b->len;
    if (n && batch_reserve_bytes(b, n) != 0) return -1;
    if (n) {
        memcpy(b->buf + off, data, n);
        b->len += n;
    }
    if (b->nops == b->op_cap) {
        size_t cap = b->op_cap ? b->op_cap * 2 : 16;
        struct mux_op *ops = realloc(b->ops, cap * sizeof(*ops));
        if (!ops) return -1;
        b->ops = ops;
        b->op_cap = cap;
    }
    b->ops[b->nops++] = (struct mux_op){.kind = kind, .off = off, .len = n};
    return 0;
}

/* Append an indivisible encoded key sequence (never split across chunks). */
static int batch_add_key_bytes(struct mux_batch *b, const void *data, size_t n) {
    if (!n) return 0;
    if (b->nops > 0) {
        struct mux_op *last = &b->ops[b->nops - 1];
        if (last->kind == MUX_OP_KEYS && last->off + last->len == b->len &&
            last->len + n <= MUX_KEYS_CHUNK_MAX) {
            if (batch_reserve_bytes(b, n) != 0) return -1;
            memcpy(b->buf + b->len, data, n);
            b->len += n;
            last->len += n;
            return 0;
        }
    }
    while (n > MUX_KEYS_CHUNK_MAX) {
        if (batch_push_op(b, MUX_OP_KEYS, data, MUX_KEYS_CHUNK_MAX) != 0) return -1;
        data = (const unsigned char *)data + MUX_KEYS_CHUNK_MAX;
        n -= MUX_KEYS_CHUNK_MAX;
    }
    return batch_push_op(b, MUX_OP_KEYS, data, n);
}

/* Split literal/paste text on UTF-8 codepoint boundaries so multi-byte UTF-8
 * characters never leave m->esc_len non-zero between chunk requests. */
static size_t utf8_chunk_len(const unsigned char *s, size_t n, size_t limit) {
    if (n <= limit) return n;
    size_t cut = limit;
    while (cut > 0 && cut + 4 > limit && (s[cut] & 0xc0) == 0x80) cut--;
    return cut ? cut : limit;
}

static int batch_add_text(struct mux_batch *b, const void *text, size_t n) {
    const unsigned char *s = text;
    while (n > 0) {
        size_t room = MUX_KEYS_CHUNK_MAX;
        struct mux_op *last = b->nops > 0 ? &b->ops[b->nops - 1] : NULL;
        bool extend = last && last->kind == MUX_OP_KEYS && last->off + last->len == b->len &&
                      last->len < MUX_KEYS_CHUNK_MAX;
        if (extend) room = MUX_KEYS_CHUNK_MAX - last->len;
        size_t take = utf8_chunk_len(s, n, room);
        if (extend && take > 0 && (n <= room || (s[take] & 0xc0) != 0x80)) {
            if (batch_reserve_bytes(b, take) != 0) return -1;
            memcpy(b->buf + b->len, s, take);
            b->len += take;
            last->len += take;
        } else {
            take = utf8_chunk_len(s, n, MUX_KEYS_CHUNK_MAX);
            if (batch_push_op(b, MUX_OP_KEYS, s, take) != 0) return -1;
        }
        s += take;
        n -= take;
    }
    return 0;
}

static int batch_add_paste(struct mux_batch *b, const void *text, size_t n) {
    if (n <= MUX_PASTE_INLINE_MAX) return batch_push_op(b, MUX_OP_PASTE_INLINE, text, n);
    if (batch_push_op(b, MUX_OP_PASTE_START, NULL, 0) != 0) return -1;
    if (batch_add_text(b, text, n) != 0) return -1;
    return batch_push_op(b, MUX_OP_PASTE_END, NULL, 0);
}

static int batch_add_named_key(struct mux_batch *b, struct backmux_screen *probe, const char *name) {
    backmux_screen_discard_output(probe);
    if (backmux_screen_send_key(probe, name) != 0) {
        fprintf(stderr, "backmux: error: unknown key '%s' (try Enter, Tab, Escape, Up, F5, C-c, M-x)\n", name);
        return -1;
    }
    char raw[64];
    size_t len = backmux_screen_take_output(probe, raw, sizeof(raw));
    return batch_add_key_bytes(b, raw, len);
}

static char *mux_slurp_stdin(size_t *out_len) {
    size_t cap = 256, len = 0, r;
    char *buf = malloc(cap);
    if (!buf) return NULL;
    char chunk[4096];
    while ((r = fread(chunk, 1, sizeof(chunk), stdin)) > 0) {
        while (len + r + 1 > cap) {
            cap *= 2;
            char *grown = realloc(buf, cap);
            if (!grown) { free(buf); return NULL; }
            buf = grown;
        }
        memcpy(buf + len, chunk, r);
        len += r;
    }
    buf[len] = '\0';
    *out_len = len;
    return buf;
}

static bool valid_mux_mouse(const char *m) {
    return m && *m && strlen(m) <= 150 && !strpbrk(m, " \t\n\r") && strpbrk(m, ".,") &&
           m[0] != '.' && strncmp(m, "share", 5) && strncmp(m, "keys,", 5) &&
           strncmp(m, "paste,", 6) && strncmp(m, "viewport,", 9);
}

static bool valid_mux_viewport(const char *v) {
    return v && *v && strlen(v) <= 120 && !strpbrk(v, " \t\n\r");
}

static void hex_encode_action(char *out, const char *prefix, const unsigned char *src, size_t n) {
    static const char hx[] = "0123456789abcdef";
    size_t p = strlen(prefix);
    memcpy(out, prefix, p);
    for (size_t i = 0; i < n; i++) {
        out[p + 2 * i] = hx[src[i] >> 4];
        out[p + 2 * i + 1] = hx[src[i] & 15];
    }
    out[p + 2 * n] = '\0';
}

static int need_mux_value(int i, int argc, const char *flag) {
    if (i + 1 >= argc) {
        fprintf(stderr, "backmux: error: %s needs a value\n", flag);
        return -1;
    }
    return 0;
}

int backmux_mux_pointer(const struct backmux_store *store, int argc, char **argv) {
    if (argc == 2 && (!strcmp(argv[1], "-h") || !strcmp(argv[1], "--help")))
        return BACKMUX_RC_SHOW_HELP;
    if (argc == 3 && !strcmp(argv[1], "--share") && !getenv("BACKMUX_VIEW_SESSION")) {
        char action[64];
        if (backmux_checked_snprintf(action, sizeof(action), "share,%s", argv[2]) == 0) {
            int rc = request_verb(store, action, "send --mux");
            if (!rc) {
                if (!strcmp(argv[2], "off")) puts("Terminal access off.");
                else printf("Broker %s can see all panes and control the pointer. Use /view off in the interface to stop access.\n", argv[2]);
            }
            return rc;
        }
        fputs(mux_send_usage, stderr);
        return 1;
    }

    struct mux_batch batch = {0};
    struct backmux_screen *probe = backmux_screen_new(24, 80);
    bool literal = false, any_op = false;
    int rc = 1;
    if (!probe) goto out;

    for (int i = 1; i < argc; i++) {
        const char *a = argv[i];
        if (literal || a[0] != '-' || !a[1]) {
            if (batch_add_text(&batch, a, strlen(a)) != 0) goto out;
            any_op = true;
        } else if (!strcmp(a, "--")) {
            literal = true;
        } else if (!strcmp(a, "-h") || !strcmp(a, "--help")) {
            rc = BACKMUX_RC_SHOW_HELP;
            goto out;
        } else if (!strcmp(a, "-k") || !strcmp(a, "--key")) {
            if (need_mux_value(i, argc, a) != 0 || batch_add_named_key(&batch, probe, argv[++i]) != 0) goto out;
            any_op = true;
        } else if (!strcmp(a, "--keys")) {
            if (need_mux_value(i, argc, a) != 0) goto out;
            char *list = strdup(argv[++i]);
            if (!list) goto out;
            for (char *save = NULL, *k = strtok_r(list, " ,", &save); k; k = strtok_r(NULL, " ,", &save)) {
                if (batch_add_named_key(&batch, probe, k) != 0) { free(list); goto out; }
                any_op = true;
            }
            free(list);
        } else if (!strcmp(a, "--enter")) {
            if (batch_add_named_key(&batch, probe, "Enter") != 0) goto out;
            any_op = true;
        } else if (!strcmp(a, "--text")) {
            if (need_mux_value(i, argc, a) != 0) goto out;
            const char *v = argv[++i];
            if (batch_add_text(&batch, v, strlen(v)) != 0) goto out;
            any_op = true;
        } else if (!strcmp(a, "--paste") || !strcmp(a, "--stdin")) {
            bool paste = a[2] == 'p';
            const char *v = NULL;
            if (paste) {
                if (need_mux_value(i, argc, a) != 0) goto out;
                v = argv[++i];
            }
            size_t n = 0;
            char *owned = (!paste || !strcmp(v, "-")) ? mux_slurp_stdin(&n) : NULL;
            if ((!paste || !strcmp(v, "-")) && !owned) goto out;
            const char *src = owned ? owned : v;
            if (!owned) n = strlen(v);
            int bad = paste ? batch_add_paste(&batch, src, n) : batch_add_text(&batch, src, n);
            free(owned);
            if (bad != 0) goto out;
            any_op = true;
        } else if (!strcmp(a, "--mouse")) {
            if (need_mux_value(i, argc, a) != 0) goto out;
            const char *m = argv[++i];
            if (!valid_mux_mouse(m)) {
                fputs(mux_send_usage, stderr);
                goto out;
            }
            if (batch_push_op(&batch, MUX_OP_MOUSE, m, strlen(m) + 1) != 0) goto out;
            any_op = true;
        } else if (!strcmp(a, "--viewport")) {
            if (need_mux_value(i, argc, a) != 0) goto out;
            const char *vp = argv[++i];
            if (!valid_mux_viewport(vp)) {
                fputs(mux_send_usage, stderr);
                goto out;
            }
            if (batch_push_op(&batch, MUX_OP_VIEWPORT, vp, strlen(vp) + 1) != 0) goto out;
            any_op = true;
        } else {
            fputs(mux_send_usage, stderr);
            goto out;
        }
    }
    if (!any_op) {
        fputs(mux_send_usage, stderr);
        goto out;
    }
    for (size_t i = 0; i < batch.nops; i++) {
        const struct mux_op *op = &batch.ops[i];
        char action[160];
        const char *act = action;
        switch (op->kind) {
        case MUX_OP_KEYS:
            if (!op->len) continue;
            hex_encode_action(action, "keys,", batch.buf + op->off, op->len);
            break;
        case MUX_OP_PASTE_INLINE:
            hex_encode_action(action, "paste,", batch.buf + op->off, op->len);
            break;
        case MUX_OP_PASTE_START: act = "paste,start"; break;
        case MUX_OP_PASTE_END: act = "paste,end"; break;
        case MUX_OP_MOUSE: act = (const char *)(batch.buf + op->off); break;
        case MUX_OP_VIEWPORT:
            snprintf(action, sizeof(action), "viewport,%s", (const char *)(batch.buf + op->off));
            break;
        }
        if (request_verb(store, act, "send --mux") != 0) goto out;
    }
    rc = 0;
out:
    batch_free(&batch);
    backmux_screen_free(probe);
    return rc;
}

int backmux_mux_snapshot(const struct backmux_store *store, struct backmux_snapshot *snap) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", store->base) != 0) return 1;
    int writer = backmux_open_unique_temp(dir, "view", 0600, path, sizeof(path));
    if (writer < 0) {
        fprintf(stderr, "backmux: cannot prepare a frame. Open a terminal with backmux shell.\n");
        return 1;
    }
    int fd = backmux_open_owned_file_no_symlink(path, NULL);
    close(writer);
    int rc = 1;
    if (fd >= 0 && !request_verb(store, strrchr(path, '/') + 1, "screenshot --mux")) {
        struct stat st;
        if (fstat(fd, &st) == 0 && st.st_size > 0 && st.st_size <= 128 * 1024 * 1024) {
            size_t len = (size_t)st.st_size;
            void *buf = mmap(NULL, len, PROT_READ, MAP_PRIVATE, fd, 0);
            if (buf != MAP_FAILED) {
                rc = backmux_snapshot_parse(buf, len, snap) != 0;
                munmap(buf, len);
            }
        }
        /* Overlay cells carry palette indexes. Resolve them with the same
         * palette as pane screenshots before rendering the PNG. */
        if (!rc) {
            struct backmux_screen *screen = backmux_screen_new(2, 2);
            if (screen) {
                uint8_t fg[3], bg[3], palette[256][3];
                backmux_screen_palette(screen, fg, bg, palette);
                backmux_screen_free(screen);
                for (size_t i = 0; i < (size_t)snap->cols * snap->rows; i++) {
                    struct backmux_cell *c = &snap->cells[i];
                    if (c->flags & BACKMUX_CELL_FG_INDEXED) memcpy(c->fg, palette[c->fg_idx], 3);
                    if (c->flags & BACKMUX_CELL_BG_INDEXED) memcpy(c->bg, palette[c->bg_idx], 3);
                }
            }
        }
        if (rc) fprintf(stderr, "backmux: could not read the terminal frame. Check the terminal version.\n");
    }
    if (fd >= 0) close(fd);
    unlink(path);
    return rc;
}
