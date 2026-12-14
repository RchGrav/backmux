#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "remote_internal.h"

/* runtime/connect.c - backmux connect ADDRESS: sign in to a machine with
 * ssh, save it as a remote machine under the host name it reports, and
 * open its login shell (backmux NAME opens it again).
 *
 * One ssh connection signs in, reads the host name, and adds this
 * machine's public key to the machine's ~/.ssh/authorized_keys (unless the
 * autokey setting is off; -k adds it even then). ssh asks for the password on the terminal, or
 * with -p asks this program (SSH_ASKPASS: backmux-app answers). That
 * connection stays open for a minute as a shared one (ControlPersist), so
 * nothing asks for the password again meanwhile. The password is in a file
 * only this user can read, removed once the sign-in ends: the shared
 * connection keeps the environment it started with. A second connection, with
 * BatchMode, tells whether a key signs in: then the shell is a terminal
 * process on the machine (--host NAME), as for any remote machine;
 * otherwise it is a plain ssh session here, over the shared connection. */

static const char usage[] = "usage: backmux connect [<user>@]<address> [-u <user>] [-k] [-p <password>]\n";

static char password[256];
static char askpass_file[64]; /* while the sign-in runs */

/* Not empty, no leading dash, and only letters, digits and extra. */
static bool plain_word(const char *w, const char *extra) {
    if (!w || !*w || *w == '-') return false;
    for (; *w; w++)
        if (!isalnum((unsigned char)*w) && !strchr(extra, *w)) return false;
    return true;
}

/* Runs words (a program on PATH) with this terminal; quiet: with no
 * input or output at all. Its standard output in out, read from a
 * temporary file: a shared ssh connection left running can hold a pipe
 * open. During the sign-in, ssh asks this program for the password. The
 * exit status, or 255 when it did not run. */
static int run(char **words, bool quiet, char *out, size_t on) {
    char self[BACKMUX_PATH_MAX];
    FILE *tmp = out ? tmpfile() : NULL;
    if (out) out[0] = '\0';
    if ((out && !tmp) || (askpass_file[0] && backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0)) {
        if (tmp) fclose(tmp);
        return 255;
    }
    pid_t pid = fork();
    if (pid == 0) {
        int null = quiet ? open("/dev/null", O_RDWR) : -1;
        if (null >= 0) dup2(null, STDIN_FILENO), dup2(null, STDOUT_FILENO), dup2(null, STDERR_FILENO);
        if (tmp) dup2(fileno(tmp), STDOUT_FILENO);
        if (askpass_file[0]) {
            setenv("SSH_ASKPASS", self, 1);
            setenv("SSH_ASKPASS_REQUIRE", "force", 1);
            setenv("BACKMUX_ASKPASS", askpass_file, 1);
        }
        execvp(words[0], words);
        fprintf(stderr, "backmux: error: cannot run %s: %s\n", words[0], strerror(errno));
        _exit(255);
    }
    int st = 0;
    while (pid > 0 && waitpid(pid, &st, 0) < 0 && errno == EINTR) continue;
    if (tmp) {
        rewind(tmp);
        size_t n = fread(out, 1, on - 1, tmp);
        out[n] = '\0';
        fclose(tmp);
    }
    return pid > 0 && WIFEXITED(st) ? WEXITSTATUS(st) : 255;
}

/* text with only letters, digits, '.', '_' and '-' kept, into out. */
static void keep_plain(const char *text, char *out, size_t n) {
    size_t k = 0;
    for (; text && *text && k + 1 < n; text++)
        if (isalnum((unsigned char)*text) || strchr("._-", *text)) out[k++] = *text;
    out[k] = '\0';
}

/* The first line of path, into line; 0, or -1 when it cannot be read. */
static int first_line(const char *path, char *line, size_t n) {
    FILE *f = fopen(path, "r");
    if (!f) return -1;
    bool got = fgets(line, (int)n, f) != NULL;
    fclose(f);
    return got ? 0 : -1;
}

/* This machine's public key as a line for authorized_keys: its type, the
 * key, and the comment backmux:USER@HOST, so it can be found and removed.
 * The first of ~/.ssh/id_ed25519.pub, id_ecdsa.pub and id_rsa.pub; with
 * none, ssh-keygen makes ~/.ssh/id_ed25519 first, without a passphrase so
 * a process can sign in with it unattended. key: the key alone. */
static int public_key(const char *home, char *line, size_t n, char *key, size_t kn) {
    static const char *const names[] = {"id_ed25519", "id_ecdsa", "id_rsa"};
    char path[BACKMUX_PATH_MAX], text[16384] = "", host[256] = "", who[160], comment[200];
    struct passwd *pw = getpwuid(getuid());
    (void)gethostname(host, sizeof(host) - 1);
    keep_plain(pw ? pw->pw_name : getenv("USER"), who, sizeof(who) / 2);
    size_t at = strlen(who);
    who[at++] = '@';
    keep_plain(host, who + at, sizeof(who) - at);
    snprintf(comment, sizeof(comment), "backmux:%s", who);
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]) && !text[0]; i++)
        if (backmux_checked_snprintf(path, sizeof(path), "%s/.ssh/%s.pub", home, names[i]) != 0 ||
            first_line(path, text, sizeof(text)) != 0)
            text[0] = '\0';
    if (!text[0]) {
        if (backmux_checked_snprintf(path, sizeof(path), "%s/.ssh", home) != 0 || (mkdir(path, 0700) != 0 && errno != EEXIST))
            return -1;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/.ssh/id_ed25519", home) != 0) return -1;
        char *words[] = {"ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", comment, "-f", path, NULL};
        if (run(words, false, NULL, 0) != 0) return -1;
        printf("Made a key without a passphrase: %s\n", path);
        strcat(path, ".pub");
        if (first_line(path, text, sizeof(text)) != 0) return -1;
    }
    char *save = NULL, *type = strtok_r(text, " \t\r\n", &save), *body = strtok_r(NULL, " \t\r\n", &save);
    if (!plain_word(type, "-@.") || !plain_word(body, "+/=")) return -1;
    snprintf(key, kn, "%s", body);
    return backmux_checked_snprintf(line, n, "%s %s %s", type, body, comment);
}

/* Whether machine m's command is ssh target. */
static bool same_command(const struct backmux_remote *m, const char *target) {
    char **words = NULL;
    int count = 0;
    if (backmux_split_words(m->command, &words, &count) != 0) return false;
    bool same = count == 2 && !strcmp(words[0], "ssh") && !strcmp(words[1], target);
    backmux_free_argv_alloc(words, count);
    return same;
}

/* The machine's name here: the host name it reports, up to the first dot,
 * in lower case (the address, with '-' for its dots and colons, when it
 * reports none). A name a machine with another command has takes -2, -3,
 * ...; same: a machine of that name already has this command. */
static int pick_name(const char *home, const char *reported, const char *host, const char *target, char *name,
                     size_t n, bool *same) {
    char base[ALIAS_MAX_LEN - 2];
    size_t k = 0;
    const char *from = *reported ? reported : host;
    for (const char *c = from; *c && k + 1 < sizeof(base); c++) {
        if (*c == '.' && *reported) break;
        base[k++] = isalnum((unsigned char)*c) || *c == '_' ? (char)tolower((unsigned char)*c) : '-';
    }
    base[k] = '\0';
    if (!backmux_valid_alias(base)) {
        fprintf(stderr, "backmux: error: %s cannot be a machine name here: save it with backmux remote add NAME -- ssh %s\n",
                from, target);
        return -1;
    }
    for (unsigned i = 1; i <= BACKMUX_REMOTE_MAX; i++) {
        struct backmux_remote m;
        if (i == 1) snprintf(name, n, "%s", base);
        else snprintf(name, n, "%s-%u", base, i);
        int found = backmux_remote_find(home, name, &m);
        if (found < 0) {
            fprintf(stderr, "backmux: error: cannot read the remote machines (%s)\n", strerror(errno));
            return -1;
        }
        *same = found == 0 && same_command(&m, target);
        if (found == 1 || *same) return 0;
    }
    fprintf(stderr, "backmux: error: %d remote machines are configured, the most there can be\n", BACKMUX_REMOTE_MAX);
    return -1;
}

/* The line after "BACKMUX-WORD " in the sign-in's output, into value. */
static bool said(const char *out, const char *word, char *value, size_t n) {
    char mark[32];
    snprintf(mark, sizeof(mark), "BACKMUX-%s ", word);
    for (const char *line = out; line && *line; line = strchr(line, '\n') ? strchr(line, '\n') + 1 : NULL)
        if (!strncmp(line, mark, strlen(mark))) {
            line += strlen(mark);
            size_t len = strcspn(line, "\r\n");
            snprintf(value, n, "%.*s", (int)(len < n ? len : n - 1), line);
            return true;
        }
    return false;
}

/* Where the shared connection's socket goes: a short path, as a socket's
 * must be. %C is ssh's hash of the user, host and port. */
static int control_path(char *out, size_t n) {
    const char *run_dir = getenv("XDG_RUNTIME_DIR");
    struct stat st;
    if (run_dir && *run_dir && stat(run_dir, &st) == 0 && S_ISDIR(st.st_mode) && strlen(run_dir) < 60)
        return backmux_checked_snprintf(out, n, "%s/bm-%%C", run_dir);
    char dir[] = "/tmp/bm.XXXXXX";
    if (!mkdtemp(dir)) return -1;
    return backmux_checked_snprintf(out, n, "%s/s", dir);
}

int backmux_cmd_connect_action(const struct backmux_invocation *inv, const struct backmux_store *store, int argc, char **argv) {
    char home_buf[BACKMUX_PATH_MAX];
    const char *address = NULL, *user = NULL, *home = backmux_inv_home(inv, home_buf, sizeof(home_buf));
    bool key = false;
    for (int i = 0; i < argc; i++) {
        const char *a = argv[i];
        if ((!strcmp(a, "-u") || !strcmp(a, "--user")) && i + 1 < argc) {
            user = argv[++i];
        } else if ((!strcmp(a, "-p") || !strcmp(a, "--password")) && i + 1 < argc) {
            snprintf(password, sizeof(password), "%s", argv[++i]);
            memset(argv[i], 'x', strlen(argv[i])); /* out of the process list */
        } else if (!strcmp(a, "-k") || !strcmp(a, "--key")) {
            key = true;
        } else if (a[0] == '-' || address) {
            fprintf(stderr, a[0] == '-' ? "backmux: error: unknown flag '%s'\n%s" : "backmux: error: one address only: '%s'\n%s", a, usage);
            return BACKMUX_EXIT_USAGE;
        } else {
            address = a;
        }
    }
    if (!address) return fputs(usage, stderr), BACKMUX_EXIT_USAGE;
    if (inv && inv->euid_root) {
        fprintf(stderr, "backmux: error: connect saves the machine for the person who runs it: run it without sudo\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (!home || !*home) return fprintf(stderr, "backmux: error: HOME is not set\n"), 1;
    char given[128] = "", target[384], host[256];
    const char *at = strrchr(address, '@');
    if (at && user) {
        fprintf(stderr, "backmux: error: the user is given twice, in %s and by -u: give one\n", address);
        return BACKMUX_EXIT_USAGE;
    }
    if (at) snprintf(given, sizeof(given), "%.*s", (int)(at - address < 127 ? at - address : 127), address), user = given;
    snprintf(host, sizeof(host), "%s", at ? at + 1 : address);
    if ((user && !plain_word(user, "._-")) || !plain_word(host, ".-:_%[]")) {
        fprintf(stderr, "backmux: error: %s is not a user and an address: [<user>@]<host name or IP address>\n", address);
        return BACKMUX_EXIT_USAGE;
    }
    snprintf(target, sizeof(target), "%s%s%s", user ? user : "", user ? "@" : "", host);
    char setting[16];
    if (!key && !(backmux_settings_get(home, "autokey", setting, sizeof(setting)) == 0 && !strcmp(setting, "off"))) key = true;

    char line[17000] = "", pub[16384] = "", script[34000], control[BACKMUX_PATH_MAX], option[BACKMUX_PATH_MAX + 16];
    if (key && public_key(home, line, sizeof(line), pub, sizeof(pub)) != 0) {
        fprintf(stderr, "backmux: error: cannot read or make a public key in %s/.ssh\n", home);
        return 1;
    }
    if (backmux_checked_snprintf(script, sizeof(script),
            "echo \"BACKMUX-HOST $(uname -n)\"%s%s%s%s%s", key ? "; umask 077; mkdir -p \"$HOME/.ssh\" && "
            "touch \"$HOME/.ssh/authorized_keys\" && if grep -qF '" : "", key ? pub : "",
            key ? "' \"$HOME/.ssh/authorized_keys\"; then echo BACKMUX-KEY present; else printf '%s\\n' '" : "",
            key ? line : "", key ? "' >> \"$HOME/.ssh/authorized_keys\" && echo BACKMUX-KEY added; fi" : "") != 0 ||
        control_path(control, sizeof(control)) != 0 ||
        backmux_checked_snprintf(option, sizeof(option), "ControlPath=%s", control) != 0) {
        fprintf(stderr, "backmux: error: cannot prepare the sign-in: %s\n", strerror(errno));
        return 1;
    }
    char *sign_in[20] = {"ssh", "-n", "-o", "ControlMaster=yes", "-o", option, "-o", "ControlPersist=60"};
    int w = 8;
    if (password[0]) /* nobody is asked: a new host key is accepted (a changed one is still refused) */
        sign_in[w++] = "-o", sign_in[w++] = "StrictHostKeyChecking=accept-new", sign_in[w++] = "-o",
        sign_in[w++] = "NumberOfPasswordPrompts=1";
    sign_in[w++] = target, sign_in[w++] = script, sign_in[w] = NULL;
    char out[8192], reported[256] = "", added[32] = "";
    if (password[0]) {
        int fd = (snprintf(askpass_file, sizeof(askpass_file), "/tmp/bm-pw.XXXXXX"), mkstemp(askpass_file));
        bool written = fd >= 0 && write(fd, password, strlen(password)) == (ssize_t)strlen(password);
        if (fd >= 0) close(fd);
        if (!written) {
            if (fd >= 0) unlink(askpass_file);
            fprintf(stderr, "backmux: error: cannot hand the password to ssh: %s\n", strerror(errno));
            return 1;
        }
    }
    int rc = run(sign_in, false, out, sizeof(out));
    if (askpass_file[0]) unlink(askpass_file), askpass_file[0] = '\0';
    memset(password, 0, sizeof(password));
    if (rc == 255 || !said(out, "HOST", reported, sizeof(reported))) {
        fprintf(stderr, "backmux: error: cannot sign in to %s%s\n", target, rc == 255 ? " (ssh said why above)" : "");
        return 1;
    }
    if (key && !said(out, "KEY", added, sizeof(added)))
        fprintf(stderr, "backmux: %s did not take the key: its ~/.ssh/authorized_keys cannot be written\n", target);

    char name[ALIAS_MAX_LEN + 1];
    bool same = false;
    if (pick_name(home, reported, host, target, name, sizeof(name), &same) != 0) return 1;
    char *command[] = {"ssh", target, NULL};
    if (!same && backmux_remote_put(home, name, 2, command) != 0) {
        fprintf(stderr, "backmux: error: cannot save the settings: %s\n", strerror(errno));
        return 1;
    }
    if (!same) remote_forget(home, name), remote_claim_name(store, name);
    printf(same ? "%s is saved already as remote machine %s.\n" : "Saved %s as remote machine %s.\n", target, name);
    if (!strcmp(added, "added")) printf("Added this machine's key to %s's ~/.ssh/authorized_keys.\n", name);

    char *check[] = {"ssh", "-o", "BatchMode=yes", "-o", "ControlPath=none", "-o", "ConnectTimeout=15", target, "true", NULL};
    bool keyed = run(check, true, NULL, 0) == 0;
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) {
        fprintf(stderr, "backmux: error: cannot find this program to open the shell: backmux %s opens it\n", name);
        return 1;
    }
    fflush(stdout);
    if (keyed) {
        char *close_shared[] = {"ssh", "-o", option, "-O", "exit", target, NULL};
        (void)run(close_shared, true, NULL, 0);
        char *shell[] = {self, "--host", name, "$SHELL", NULL};
        execv(self, shell);
    } else {
        printf("%s accepts no key from here, so this shell is a plain ssh session, and backmux cannot start "
               "processes there.\nbackmux connect %s -k adds this machine's key.\n", name, target);
        fflush(stdout);
        char *shell[] = {self, "ssh", "-o", option, target, NULL};
        execv(self, shell);
    }
    fprintf(stderr, "backmux: error: cannot run %s: %s\n", self, strerror(errno));
    return 1;
}
