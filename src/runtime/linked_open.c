#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "backmux/runtime_internal.h"
#include "remote_internal.h"

/* runtime/linked_open.c - backmux NAME typed in a pane that a terminal on
 * another machine shows: the pane's process runs here, and a linked
 * machine's terminal holds it over the link (<store>/links/ID.held,
 * linked_held.c). NAME starts here as it does in a pane shown here
 * (pane_open.c), and the terminal that holds the pane opens it as a new
 * pane, through its link: "open ID FROM MACHINE NAME" (console/mux_open.c),
 * or "layout load NAME@MACHINE" for a layout of this machine.
 *
 * The request reaches the holder over the link when the holder links this
 * machine (linked_words_back; its backmux remote _run puts in the name it
 * has for this machine), and over the holder's command when it is a
 * machine added here (this machine's host name, as a link names it,
 * linked_host). There, backmux remote _open MACHINE ... asks the terminal
 * that shows the pane FROM (backmux_ask_terminal). */

bool linked_held_by(const struct backmux_store *store, const char *id, char *by, size_t n) {
    char path[BACKMUX_PATH_MAX], *text = NULL, who[ALIAS_MAX_LEN + 1], addr[64], gen[LINKED_TOKEN_LEN + 1], more[16] = "";
    int pid = 0;
    if (!id || !backmux_valid_id(id) || linked_path(store, id, ".held", path, sizeof(path)) != 0 ||
        backmux_read_owned_file_no_symlink(path, &text) != 0)
        return false;
    /* "BY ADDR PID GEN", and "waiting" after them while the stream is down */
    bool held = sscanf(text, "%64s %63s %d %16s %15s", who, addr, &pid, gen, more) == 4 && backmux_valid_alias(who) &&
                pid > 1 && (kill(pid, 0) == 0 || errno == EPERM);
    free(text);
    if (held && by) snprintf(by, n, "%s", who);
    return held;
}

int linked_open_there(const struct backmux_store *store, const char *by, const char *what, const char *from, const char *name) {
    struct backmux_remote m;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    char *words[] = {"remote", "_open", (char *)what, (char *)from, (char *)(name ? name : ""), NULL};
    if (!home || backmux_remote_find(home, by, &m) != 0) { /* the holder links this machine */
        int rc = linked_words_back(store, by, words, 5, NULL, false);
        return rc < 0 ? 1 : rc;
    }
    char host[ALIAS_MAX_LEN + 1], script[2048], **cmd = NULL;
    int nc = 0;
    size_t used;
    linked_host(host, sizeof(host));
    int k = snprintf(script, sizeof(script), REMOTE_FIND_BACKMUX "exec \"$b\" remote _open %s", host);
    used = k > 0 ? (size_t)k : sizeof(script);
    for (int i = 2; words[i] && used + 2 < sizeof(script); i++) {
        script[used++] = ' ';
        if (remote_put_quoted(script, sizeof(script), &used, words[i]) != 0) used = sizeof(script);
    }
    if (used + 2 >= sizeof(script) || backmux_split_words(m.command, &cmd, &nc) != 0 || !nc) {
        fprintf(stderr, "backmux: error: cannot reach %s, where the terminal showing this pane is\n", by);
        return 1;
    }
    char **argv = calloc((size_t)nc + 2, sizeof(*argv));
    if (!argv) return 1;
    for (int i = 0; i < nc; i++) argv[i] = cmd[i];
    argv[nc] = script;
    fflush(NULL);
    execvp(argv[0], argv);
    fprintf(stderr, "backmux: error: cannot run %s: %s\n", argv[0], strerror(errno));
    return 127;
}

int linked_open_pane(const struct backmux_store *store, int argc, char **argv) {
    if (argc != 4) return BACKMUX_EXIT_USAGE;
    const char *machine = argv[0], *what = argv[1], *from = argv[2], *name = argv[3];
    bool layout = what[0] == '@'; /* @NAME: a layout of that machine */
    char now[ALIAS_MAX_LEN + 1], body[3 * ALIAS_MAX_LEN + 2 * ID_STR_LEN + 32], answer[4120];
    if (backmux_link_renamed(store, machine, now, sizeof(now))) machine = now; /* backmux remote rename */
    if (!backmux_valid_alias(machine) || !backmux_valid_id(from) || (layout ? !backmux_valid_alias(what + 1) : !backmux_valid_id(what)) ||
        (name[0] && !backmux_valid_alias(name)))
        return BACKMUX_EXIT_USAGE;
    (void)setenv("BACKMUX_ID", from, 1); /* the terminal that shows that pane */
    if (layout) snprintf(body, sizeof(body), "layout load %s@%s\n", what + 1, machine);
    else snprintf(body, sizeof(body), "open %s %s %s %s\n", what, from, machine, name[0] ? name : "-");
    if (backmux_ask_terminal(store, body, 5000, "it", answer, sizeof(answer)) != 0) return 1;
    answer[strcspn(answer, "\n")] = '\0';
    if (!strncmp(answer, "ok", 2)) {
        if (layout && answer[2] == ' ' && answer[3]) printf("%s\n", answer + 3);
        return 0;
    }
    fprintf(stderr, "backmux: it runs, but the terminal did not show it: %s\n", !strncmp(answer, "error ", 6) ? answer + 6 : answer);
    return 1;
}
