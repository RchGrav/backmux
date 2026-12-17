#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/runtime.h"
#include "backmux_ffi.h"

/* runtime/secret_cmd.c - backmux secret set|ls|rm|get (docs/secrets.md).
 * Values are read from a masked terminal prompt or stdin, never from argv. */

#define SECRET_MAX_BYTES 65536

#define PROVIDER_KEY_HELP \
    "Type one of these commands exactly as shown.\n" \
    "  backmux secret set openrouter\n" \
    "  backmux secret set venice\n" \
    "Paste the API key only at the masked prompt.\n"

static const char secret_usage[] =
    "usage: backmux secret set <name>\n"
    "       backmux secret ls\n"
    "       backmux secret rm <name>\n"
    "       backmux secret get <name>\n\n"
    "The name is a label. Use backmux provider list to find each provider's credential.\n"
    PROVIDER_KEY_HELP;

static void zero_mem(void *p, size_t n) {
    volatile unsigned char *v = p;
    while (n--) *v++ = 0;
}

static int vault_path(const struct backmux_store *store, char *out, size_t cap) {
    if (!store || !store->base[0]) return -1;
    return backmux_checked_snprintf(out, cap, "%s/vault", store->base);
}

static volatile sig_atomic_t g_secret_intr;

static void on_secret_sig(int sig) {
    (void)sig;
    g_secret_intr = 1;
}

static int read_secret_tty(const char *name, char **out) {
    struct termios oldt, newt;
    if (tcgetattr(STDIN_FILENO, &oldt) != 0) return -1;
    newt = oldt;
    /* Read each key immediately. Keep signal handling and newline translation. */
    newt.c_lflag &= ~(tcflag_t)(ECHO | ECHONL | ICANON | IEXTEN);
    newt.c_cc[VMIN] = 1;
    newt.c_cc[VTIME] = 0;
    bool show_mask = isatty(STDERR_FILENO);

    g_secret_intr = 0;
    struct sigaction sa = {.sa_handler = on_secret_sig}, old_int, old_term;
    sigemptyset(&sa.sa_mask);
    (void)sigaction(SIGINT, &sa, &old_int);
    (void)sigaction(SIGTERM, &sa, &old_term);

    char *buf = malloc(SECRET_MAX_BYTES + 1);
    if (!buf || tcsetattr(STDIN_FILENO, TCSANOW, &newt) != 0) {
        free(buf);
        (void)sigaction(SIGINT, &old_int, NULL);
        (void)sigaction(SIGTERM, &old_term, NULL);
        return -1;
    }
    fprintf(stderr, "Enter value for %s: ", name);
    fflush(stderr);

    size_t len = 0;
    int rc = 0;
    const char *err_msg = NULL;
    while (!g_secret_intr) {
        unsigned char c;
        ssize_t n = read(STDIN_FILENO, &c, 1);
        if (g_secret_intr) {
            rc = -1;
            break;
        }
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0 || c == 3 || c == 4) {
            rc = -1;
            break;
        }
        if (c == '\n' || c == '\r') break;
        bool erase = c == 127 || c == 8 || (c != 0 && c == oldt.c_cc[VERASE]);
        bool clear = c == 21 || (c != 0 && c == oldt.c_cc[VKILL]);
        if (erase || clear || c == 23) {
            /* Ctrl-W removes trailing spaces and then the preceding word. */
            bool word = false;
            while (len) {
                if (c == 23) {
                    if (buf[len - 1] != ' ' && buf[len - 1] != '\t') word = true;
                    else if (word) break;
                }
                unsigned char byte;
                do {
                    byte = (unsigned char)buf[--len];
                    buf[len] = 0;
                } while (len && (byte & 0xc0) == 0x80);
                if (show_mask) fputs("\b \b", stderr);
                if (erase) break;
            }
            fflush(stderr);
            continue;
        }
        if (c == '\0') {
            err_msg = "backmux: secret value cannot contain NUL bytes\n";
            rc = -1;
            break;
        }
        if (len >= SECRET_MAX_BYTES) {
            err_msg = "backmux: secret value exceeds maximum size\n";
            rc = -1;
            break;
        }
        buf[len++] = (char)c;
        if (show_mask && (c & 0xc0) != 0x80) {
            fputc('*', stderr);
            fflush(stderr);
        }
    }
    if (g_secret_intr) rc = -1;
    if (tcsetattr(STDIN_FILENO, rc ? TCSAFLUSH : TCSANOW, &oldt) != 0) rc = -1;
    (void)sigaction(SIGINT, &old_int, NULL);
    (void)sigaction(SIGTERM, &old_term, NULL);
    fputc('\n', stderr);
    if (err_msg) fputs(err_msg, stderr);
    if (rc != 0) {
        zero_mem(buf, SECRET_MAX_BYTES + 1);
        free(buf);
        return -1;
    }
    if (len > 0 && buf[len - 1] == '\r') len--;
    buf[len] = '\0';
    *out = buf;
    return 0;
}

static int read_secret_stdin(char **out) {
    char *buf = malloc(SECRET_MAX_BYTES + 1);
    if (!buf) return -1;
    size_t len = 0;
    for (;;) {
        if (len >= SECRET_MAX_BYTES) {
            zero_mem(buf, SECRET_MAX_BYTES + 1);
            free(buf);
            fprintf(stderr, "backmux: secret value exceeds %d bytes\n", SECRET_MAX_BYTES);
            return -1;
        }
        ssize_t n = read(STDIN_FILENO, buf + len, SECRET_MAX_BYTES - len);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            zero_mem(buf, SECRET_MAX_BYTES + 1);
            free(buf);
            return -1;
        }
        if (n == 0) break;
        if (memchr(buf + len, '\0', (size_t)n)) {
            zero_mem(buf, SECRET_MAX_BYTES + 1);
            free(buf);
            fprintf(stderr, "backmux: secret value cannot contain NUL bytes\n");
            return -1;
        }
        len += (size_t)n;
    }
    if (len > 0 && buf[len - 1] == '\n') len--;
    if (len > 0 && buf[len - 1] == '\r') len--;
    buf[len] = '\0';
    *out = buf;
    return 0;
}

static int cmd_set(const char *path, int argc, char **argv) {
    if (argc > 2) {
        fprintf(stderr, "backmux: error: secret value cannot be passed on the command line; pipe via stdin or enter at the prompt\n%s",
                secret_usage);
        return BACKMUX_EXIT_USAGE;
    }
    if (argc != 2 || !argv[1][0]) {
        fprintf(stderr, "%s", secret_usage);
        return BACKMUX_EXIT_USAGE;
    }
    char err[256] = {0};
    if (bm_vault_validate_name(argv[1], err, sizeof(err)) != BM_OK) {
        fprintf(stderr, "backmux: %s\n" PROVIDER_KEY_HELP, err);
        return BACKMUX_EXIT_USAGE;
    }
    char *val = NULL;
    bool interactive = isatty(STDIN_FILENO);
    if (interactive && !strcmp(argv[1], "key"))
        fputs("This saves a secret named 'key'. For OpenRouter or Venice, press Ctrl-C first.\n"
              PROVIDER_KEY_HELP, stderr);
    int rrc = interactive ? read_secret_tty(argv[1], &val) : read_secret_stdin(&val);
    if (rrc != 0 || !val) return 1;
    if (interactive && !val[0]) {
        free(val);
        fputs("backmux: No value entered. Nothing was saved.\n", stderr);
        return 1;
    }

    bm_vault_t *v = bm_vault_open(path, err, sizeof(err));
    if (!v) {
        zero_mem(val, strlen(val));
        free(val);
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to open vault");
        return 1;
    }
    int rc = bm_vault_set(v, argv[1], val, err, sizeof(err));
    size_t vlen = strlen(val);
    zero_mem(val, vlen);
    free(val);
    if (rc == BM_OK && interactive && isatty(STDERR_FILENO)) {
        char *confirmation = bm_vault_confirmation(v, argv[1]);
        if (confirmation) {
            fprintf(stderr, "%s\n", confirmation);
            bm_secret_free(confirmation);
        }
    }
    bm_vault_close(v);
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to save secret");
        return 1;
    }
    if (vlen < 8)
        fprintf(stderr, "backmux: warning: secrets shorter than 8 bytes are stored but not masked in output\n");
    return 0;
}

static int cmd_ls(const char *path, int argc) {
    if (argc != 1) {
        fprintf(stderr, "%s", secret_usage);
        return BACKMUX_EXIT_USAGE;
    }
    char err[256] = {0};
    bm_vault_t *v = bm_vault_open(path, err, sizeof(err));
    if (!v) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to open vault");
        return 1;
    }
    char **names = NULL;
    size_t count = 0;
    int rc = bm_vault_list(v, &names, &count, err, sizeof(err));
    bm_vault_close(v);
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to list secrets");
        return 1;
    }
    bool hidden = false;
    for (size_t i = 0; i < count; i++) {
        if (bm_vault_validate_name(names[i], NULL, 0) == BM_OK)
            puts(names[i]);
        else
            hidden = true;
    }
    if (hidden)
        fputs("backmux: A secret name was hidden. Revoke any API key used as a name.\n", stderr);
    bm_vault_list_free(names, count);
    return 0;
}

static int cmd_rm(const char *path, int argc, char **argv) {
    if (argc != 2 || !argv[1][0]) {
        fprintf(stderr, "%s", secret_usage);
        return BACKMUX_EXIT_USAGE;
    }
    char err[256] = {0};
    bm_vault_t *v = bm_vault_open(path, err, sizeof(err));
    if (!v) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to open vault");
        return 1;
    }
    int rc = bm_vault_remove(v, argv[1], err, sizeof(err));
    bm_vault_close(v);
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to remove secret");
        return 1;
    }
    return 0;
}

static int cmd_get(const char *path, int argc, char **argv) {
    if (argc != 2 || !argv[1][0]) {
        fprintf(stderr, "%s", secret_usage);
        return BACKMUX_EXIT_USAGE;
    }
    char err[256] = {0};
    bm_vault_t *v = bm_vault_open(path, err, sizeof(err));
    if (!v) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to open vault");
        return 1;
    }
    char *val = NULL;
    int rc = bm_vault_get(v, argv[1], &val, err, sizeof(err));
    bm_vault_close(v);
    if (rc != BM_OK || !val) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "secret not found");
        return 1;
    }
    int wrc = backmux_write_all(STDOUT_FILENO, val, strlen(val));
    bm_secret_free(val);
    return wrc == 0 ? 0 : 1;
}

int backmux_cmd_secret_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc,
                              char **argv) {
    (void)inv;
    for (int i = 0; i < argc; i++) {
        if (!strcmp(argv[i], "-h") || !strcmp(argv[i], "--help")) return BACKMUX_RC_SHOW_HELP;
    }
    if (argc < 1) {
        fprintf(stderr, "%s", secret_usage);
        return BACKMUX_EXIT_USAGE;
    }
    char path[BACKMUX_PATH_MAX];
    if (vault_path(user_store, path, sizeof(path)) != 0) {
        fprintf(stderr, "backmux: cannot resolve vault path\n");
        return 1;
    }
    if (!strcmp(argv[0], "set")) return cmd_set(path, argc, argv);
    if (!strcmp(argv[0], "ls")) return cmd_ls(path, argc);
    if (!strcmp(argv[0], "rm")) return cmd_rm(path, argc, argv);
    if (!strcmp(argv[0], "get")) return cmd_get(path, argc, argv);
    fprintf(stderr, "backmux: error: unknown secret command '%s'\n%s", argv[0], secret_usage);
    return BACKMUX_EXIT_USAGE;
}
