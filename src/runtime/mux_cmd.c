/* runtime/mux_cmd.c - what the compositor needs from the runtime: the
 * person's chat name, their agent list and slide setting (read when a
 * terminal is prepared for panes), --agent remembering a harness, and
 * backmux swap, which finds the terminal showing the panes and asks it
 * (backmux_ask_terminal, which backmux layout uses as well). */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/access.h"
#include "backmux/console.h"
#include "backmux/remote.h"
#include "remote_internal.h"
#include <sys/file.h>

/* --agent: the program's name joins the person's list of agent harnesses
 * (the config's "agents"), so chat lists it - this time and every time it
 * runs from now on, however it is started. Why a list kept, not a mark on
 * one process: what the person said is that this program is an agent, and
 * a harness started again tomorrow is the same agent. */
void backmux_remember_agent(const struct backmux_invocation *inv, int argc, char **argv) {
    char word[AGENT_NAME_MAX];
    if (!backmux_agent_word(argv, argc, word, sizeof(word))) return;
    if (inv && inv->euid_root && inv->have_sudo_user) {
        backmux_sig_note(inv, "backmux: --agent is remembered in your own config: run it without sudo\n");
        return;
    }
    char home[BACKMUX_PATH_MAX] = "";
    char list[BACKMUX_CONFIG_VALUE_MAX] = "";
    if (backmux_resolve_home(inv, home, sizeof(home)) != 0) return;
    if (backmux_settings_get(home, "agents", list, sizeof(list)) < 0) {
        backmux_sig_note(inv, "backmux: cannot read saved agents: %s\n", strerror(errno));
        return;
    }
    backmux_agents_set_extra(list);
    if (backmux_agent_input_name(word)) return; /* an agent already: known by name, or listed */
    char next[BACKMUX_CONFIG_VALUE_MAX];
    if (backmux_checked_snprintf(next, sizeof(next), "%s%s%s", list, list[0] ? " " : "", word) ||
        backmux_settings_put(home, "agents", next) != 0) {
        backmux_sig_note(inv, "backmux: could not remember %s as an agent: %s\n", word, strerror(errno));
        return;
    }
    backmux_agents_set_extra(next);
    backmux_sig_note(inv, "backmux: %s is an agent from now on (backmux config get agents)\n", word);
}

/* ---- the compositor's needs, and backmux swap -------------------------- */

void backmux_prepare_mux(const struct backmux_invocation *inv, const struct backmux_store *store) {
    static struct backmux_store kept;
    if (!store || !isatty(STDIN_FILENO) || !isatty(STDOUT_FILENO)) return;
    kept = *store;
    char own[ALIAS_MAX_LEN + 1] = "", name[ALIAS_MAX_LEN + 1] = "";
    char home_buf[BACKMUX_PATH_MAX] = "";
    const char *home = backmux_resolve_home(inv, home_buf, sizeof(home_buf)) == 0 ? home_buf : NULL;
    if (home && backmux_settings_get(home, "chat-name", own, sizeof(own)) != 0) own[0] = '\0';
    if (backmux_person_chat_name(&kept, own, name, sizeof(name)) != 0) name[0] = '\0';
    backmux_console_set_mux(&kept, name);
    /* the harnesses the person added with --agent: chat lists them too */
    backmux_agents_set_home(home);
    char slide[8];
    backmux_console_set_slide(!(home && backmux_settings_get(home, "slide", slide, sizeof(slide)) == 0 && !strcmp(slide, "off")));
}

struct mux_seen {
    pid_t pid;
    bool has_here;
};

/* A pane list file whole, allocated and NUL-terminated (free it), or NULL.
 * Why not a fixed buffer: a full map lists 324 panes, each twice. A file
 * past 1 MiB is not a pane list. */
static char *read_list_file(const char *path) {
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return NULL;
    size_t cap = 16384, len = 0;
    char *text = malloc(cap);
    while (text) {
        if (len + 1 >= cap) {
            char *grown = cap < ((size_t)1 << 20) ? realloc(text, cap * 2) : NULL;
            if (!grown) {
                free(text);
                text = NULL;
                break;
            }
            text = grown;
            cap *= 2;
        }
        ssize_t got = read(fd, text + len, cap - 1 - len);
        if (got < 0 && errno == EINTR) continue;
        if (got < 0) {
            free(text);
            text = NULL;
        }
        if (got <= 0) break;
        len += (size_t)got;
    }
    close(fd);
    if (text) text[len] = '\0';
    return text;
}

/* The terminal that holds the machine's bus (docs/linked-workspaces.md):
 * its pid, from the bus lock file, or 0. Every terminal's list holds the
 * machine's whole map, so the primary can answer for any of them. */
/* Whether a pane list shows pane id in its own terminal: its line ends in
 * "here". */
static bool list_has_here(const char *text, const char *id) {
    if (!id || !*id) return false;
    for (const char *p = strstr(text, id); p; p = strstr(p + 1, id)) {
        const char *end = strchr(p, '\n');
        size_t len = end ? (size_t)(end - p) : strlen(p);
        if (len >= 5 && !memcmp(p + len - 5, " here", 5)) return true;
    }
    return false;
}

static int bus_primary_pid(const struct backmux_store *user_store) {
    char path[BACKMUX_PATH_MAX];
    int pid = 0;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/bus/lock", user_store->base) != 0) return 0;
    FILE *f = fopen(path, "re");
    if (f && fscanf(f, "%d", &pid) != 1) pid = 0;
    if (f) fclose(f);
    return pid > 1 ? pid : 0;
}

/* The pane list of the terminal showing panes (the one this runs inside, or
 * the only one), into *out (free it). With several and none of them this
 * one's, the primary's when any_zone (the caller names the zone). The
 * terminal's pid, or -1 with *out NULL. */
static pid_t read_pane_list(const struct backmux_store *user_store, char **out, bool any_zone) {
    char dir[BACKMUX_PATH_MAX];
    *out = NULL;
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", user_store->base) != 0) return -1;
    const char *here = getenv("BACKMUX_ID");
    DIR *d = opendir(dir);
    struct dirent *e;
    pid_t found = -1;
    int count = 0, primary = any_zone ? bus_primary_pid(user_store) : 0;
    bool mine = false, at_primary = false; /* the one we are in decides, whatever else runs */
    while (d && (e = readdir(d)) && !mine) {
        int pid = 0;
        char tail[8] = "", path[BACKMUX_PATH_MAX];
        if (sscanf(e->d_name, "mux.%d%7s", &pid, tail) != 1 || pid <= 1) continue;
        if ((kill(pid, 0) != 0 && errno == ESRCH) || backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0) continue;
        char *text = read_list_file(path);
        if (!text) continue;
        count++;
        mine = list_has_here(text, here);
        if (mine || found < 0 || (pid == primary && !at_primary)) {
            at_primary = pid == primary;
            free(*out);
            *out = text;
            text = NULL;
            found = pid;
        }
        free(text);
    }
    if (d) closedir(d);
    if (mine || count == 1 || at_primary) return found;
    free(*out);
    *out = NULL;
    return -1;
}

/* A label (backmux_parse_label) as the process at it, on the terminal
 * showing panes: "2C" or "w2C" (window 2, quad C), or "w2" (the only pane of window
 * 2), in the zone on screen or, with "z3" after it, in zone 3. 0 and
 * id/name set; 2 "w2" names a window with more than one pane; 1 the word is
 * not a label, no terminal says, or no pane is there. The list's lines are
 * "32C ID NAME" (zone, window, quad) and "viewport X Y", the view's
 * top-left quad (a zone is 6 quads across, three zones to a row). */
int backmux_place_to_id(const struct backmux_store *user_store, const char *word, char *id, size_t idn, char *name, size_t nn) {
    int given, w;
    char let;
    if (!backmux_parse_label(word, &given, &w, &let)) return 1;
    char win = (char)('0' + w);
    char *list = NULL;
    if (read_pane_list(user_store, &list, given != 0) < 0) return 1;
    int zone = 1, vx = 0, vy = 0, found = 0;
    const char *view = strstr(list, "viewport ");
    if (view && sscanf(view, "viewport %d %d", &vx, &vy) == 2 && vx >= 0 && vy >= 0) zone = (vy / 6) * 3 + vx / 6 + 1;
    if (given) zone = given;
    char *save = NULL;
    for (char *line = zone >= 1 && zone <= 9 ? strtok_r(list, "\n", &save) : NULL; line; line = strtok_r(NULL, "\n", &save)) {
        char place[8], pid[ID_STR_LEN + 2], pname[ALIAS_MAX_LEN + 2];
        if (sscanf(line, "%7s " ID_SCAN " %64s", place, pid, pname) != 3 || strlen(place) != 3) continue;
        if (place[0] != '0' + zone || place[1] != win || (let && place[2] != let)) continue;
        snprintf(id, idn, "%s", pid);
        snprintf(name, nn, "%s", pname);
        found++;
    }
    free(list);
    return found == 1 ? 0 : found > 1 && !let ? 2 : 1;
}

/* The live terminals with panes (chat/mux.<pid>), up to 16, each with
 * whether it shows the pane here (BACKMUX_ID). */
static int scan_terminals(const char *dir, struct mux_seen seen[16]) {
    DIR *d = opendir(dir);
    const char *here = getenv("BACKMUX_ID");
    int nseen = 0;
    struct dirent *e;
    while (d && (e = readdir(d)) && nseen < 16) {
        int pid = 0;
        char tail[8] = "";
        if (sscanf(e->d_name, "mux.%d%7s", &pid, tail) != 1 || pid <= 1) continue;
        if (kill(pid, 0) != 0 && errno == ESRCH) continue;
        char path[BACKMUX_PATH_MAX], text[16384] = ""; /* 36 panes, base places and the view */
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0) continue;
        int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) continue;
        ssize_t n = read(fd, text, sizeof(text) - 1);
        close(fd);
        if (n < 0) continue;
        text[n] = '\0';
        seen[nseen].pid = pid;
        seen[nseen].has_here = list_has_here(text, here);
        nseen++;
    }
    if (d) closedir(d);
    return nseen;
}

bool backmux_shown_in_terminal(const struct backmux_store *user_store) {
    char dir[BACKMUX_PATH_MAX];
    struct mux_seen seen[16];
    if (!getenv("BACKMUX_ID") || backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", user_store->base) != 0) return false;
    if (linked_held_by(user_store, getenv("BACKMUX_ID"), NULL, 0)) return true;
    int nseen = scan_terminals(dir, seen);
    for (int i = 0; i < nseen; i++)
        if (seen[i].has_here) return true;
    return false;
}

static pid_t select_terminal(const struct backmux_store *user_store, const struct mux_seen *seen, int nseen, const char *verb) {
    int pick = -1;
    for (int i = 0; i < nseen; i++)
        if (seen[i].has_here) pick = i;
    if (pick < 0 && nseen == 1) pick = 0;
    int primary = pick < 0 ? bus_primary_pid(user_store) : 0; /* several: the machine's map is the primary's */
    for (int i = 0; i < nseen && pick < 0 && primary; i++)
        if (seen[i].pid == primary) pick = i;
    if (pick < 0) {
        if (!verb) return -1;
        if (nseen == 0) fprintf(stderr, "backmux: no terminal is showing panes (backmux shell, or Ctrl-Space Enter while attached)\n");
        else fprintf(stderr, "backmux: several terminals have panes; run backmux %s inside the one you mean\n", verb);
        return -1;
    }
    return seen[pick].pid;
}

pid_t backmux_pick_target_terminal(const struct backmux_store *user_store, const char *verb) {
    char dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", user_store->base) != 0) return -1;
    struct mux_seen seen[16];
    int n = scan_terminals(dir, seen);
    return select_terminal(user_store, seen, n, verb);
}

static uint64_t ask_now_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0;
    return (uint64_t)ts.tv_sec * 1000u + (uint64_t)(ts.tv_nsec / 1000000L);
}

static int ask_locked(const struct backmux_store *user_store, pid_t target, const char *body, int wait_ms,
                      char *answer, size_t an, int wake) {
    answer[0] = '\0';
    char dir[BACKMUX_PATH_MAX], req[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX + 8], res[BACKMUX_PATH_MAX];
    if (target <= 0 || backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", user_store->base) != 0 ||
        backmux_checked_snprintf(req, sizeof(req), "%s/mux.%d.ask", dir, (int)target) != 0 ||
        backmux_checked_snprintf(tmp, sizeof(tmp), "%s.tmp", req) != 0 ||
        backmux_checked_snprintf(res, sizeof(res), "%s/mux.%d.result", dir, (int)target) != 0)
        return -1;
    unlink(res); /* an answer left from before is not this one's */
    struct backmux_event_watch w;
    backmux_event_watch_init(&w);
    (void)backmux_event_watch_add_dir(&w, dir);
    (void)backmux_event_watch_add_pid(&w, target);
    int slot = wake < 0 ? -1 : backmux_event_watch_add_fd(&w, wake);
    if (wake >= 0 && (slot < 0 || (backmux_event_watch_wait(&w, 0) & BACKMUX_EVENT_FD))) {
        backmux_event_watch_close(&w);
        errno = slot < 0 ? EIO : ECANCELED;
        return -1;
    }
    int fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
    int err = fd < 0 || backmux_write_all(fd, body, strlen(body)) != 0 ? errno : 0;
    if (fd >= 0 && close(fd) != 0 && !err) err = errno;
    if (!err && rename(tmp, req) != 0) err = errno;
    if (err) {
        if (fd >= 0) unlink(tmp);
        backmux_event_watch_close(&w);
        if (wake < 0) fprintf(stderr, "backmux: error: cannot reach the terminal: %s\n", strerror(err));
        errno = err;
        return -1;
    }
    /* Wait on directory/exit kernel events until the compositor writes res or the deadline expires. */
    uint64_t deadline = ask_now_ms() + (uint64_t)(wait_ms > 0 ? wait_ms : 0);
    bool exited = false;
    for (;;) {
        int rfd = open(res, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (rfd >= 0) {
            size_t used = 0;
            while (used + 1 < an) {
                ssize_t n = read(rfd, answer + used, an - 1 - used);
                if (n < 0 && errno == EINTR) continue;
                if (n <= 0) break;
                used += (size_t)n;
            }
            close(rfd);
            unlink(res);
            answer[used] = '\0';
            answer[strcspn(answer, "\n")] = '\0';
            backmux_event_watch_close(&w);
            return 0;
        }
        if (exited || (kill(target, 0) != 0 && errno == ESRCH)) {
            (void)unlink(req);
            snprintf(answer, an, "error the terminal exited");
            backmux_event_watch_close(&w);
            return 0;
        }
        uint64_t now = ask_now_ms();
        if (now >= deadline) break;
        int rem = (int)(deadline - now);
        /* A PID watch alone cannot report replies on a filesystem
         * without directory events. */
        if (!w.watching_path && rem > 50) rem = 50;
        unsigned events = backmux_event_watch_wait(&w, rem);
        /* Exit and the final reply may arrive together. Read the reply first. */
        exited = (events & BACKMUX_EVENT_PID) != 0;
        if (events & BACKMUX_EVENT_FD) {
            /* Withdraw an unclaimed request. Once claimed, keep the
             * slot until the compositor returns its result. */
            if (!unlink(req)) {
                backmux_event_watch_close(&w);
                errno = ECANCELED;
                return -1;
            }
            backmux_event_watch_remove_fd(&w, slot);
        }
    }
    (void)unlink(req);
    backmux_event_watch_close(&w);
    if (wake >= 0) { errno = ETIMEDOUT; return -1; }
    snprintf(answer, an, "error the terminal did not answer");
    return 0;
}

/* Each terminal has one request and reply slot shared by all callers. */
static int ask_terminal(const struct backmux_store *store, pid_t target, const char *body, int wait_ms,
                        char *answer, size_t an, int wake) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/chat/mux.%d.lock", store->base, (int)target) != 0) return -1;
    int fd = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return -1;
    int rc = flock(fd, wake < 0 ? LOCK_EX : LOCK_EX | LOCK_NB);
    if (!rc) rc = ask_locked(store, target, body, wait_ms, answer, an, wake);
    else if (errno == EWOULDBLOCK) errno = EBUSY;
    int saved = errno;
    close(fd);
    errno = saved;
    return rc;
}

int backmux_ask_terminal_pid(const struct backmux_store *store, pid_t target, const char *body, int wait_ms,
                             char *answer, size_t an) {
    return ask_terminal(store, target, body, wait_ms, answer, an, -1);
}

int backmux_ask_terminal(const struct backmux_store *user_store, const char *body, int wait_ms, const char *verb,
                         char *answer, size_t an) {
    pid_t target = backmux_pick_target_terminal(user_store, verb);
    if (target <= 0) return -1;
    return backmux_ask_terminal_pid(user_store, target, body, wait_ms, answer, an);
}

/* backmux swap: two places, names or ids, by the terminal showing them (it
 * resolves them: a place is that screen's, and only it knows which). */
int backmux_cmd_swap_action(const struct backmux_invocation *inv,
                         const struct backmux_store *user_store,
                         const struct backmux_store *system_store,
                         int argc,
                         char **argv) {
    (void)system_store;
    char a[96] = "", b[96] = "";
    if (argc == 1) {
        const char *comma = strchr(argv[0], ',');
        if (!comma || comma == argv[0] || !comma[1] || (size_t)(comma - argv[0]) >= sizeof(a)) {
            fprintf(stderr, "usage: backmux swap TARGET,TARGET | TARGET TARGET   (labels like 2C, process names or IDs)\n");
            return BACKMUX_EXIT_USAGE;
        }
        snprintf(a, sizeof(a), "%.*s", (int)(comma - argv[0]), argv[0]);
        snprintf(b, sizeof(b), "%s", comma + 1);
    } else {
        snprintf(a, sizeof(a), "%s", argv[0]);
        snprintf(b, sizeof(b), "%s", argv[1]);
    }
    char body[220], answer[240];
    snprintf(body, sizeof(body), "swap %s %s\n", a, b);
    if (backmux_ask_terminal(user_store, body, 2000, "swap", answer, sizeof(answer)) != 0) return 1;
    if (!strncmp(answer, "ok", 2)) {
        backmux_sig_note(inv, "backmux: swapped %s and %s\n", a, b);
        return 0;
    }
    fprintf(stderr, "backmux: %s\n", !strncmp(answer, "error ", 6) ? answer + 6 : answer);
    return 1;
}

/* Private MCP transport. The compositor verifies the terminal handle
 * before applying a request. Only inventory can address several terminals. */
static int workspace_exchange(const struct backmux_store *store, int selector, const char *request, int timeout_ms,
                             int wake, void *context, bm_workspace_receive receive) {
    char dir[BACKMUX_PATH_MAX], body[4096];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", store->base) != 0) return ENAMETOOLONG;
    struct mux_seen seen[16];
    int n = scan_terminals(dir, seen);
    bool list = selector == 0;
    if (list) request = "{\"action\":\"terminal.list\",\"arguments\":{}}";
    if (selector == -1) selector = select_terminal(store, seen, n, wake < 0 ? "mcp" : NULL);
    if (backmux_checked_snprintf(body, sizeof(body), "workspace %s", request) != 0) return EMSGSIZE;
    char *answer = malloc(131072);
    if (!answer) return ENOMEM;
    int err = list ? 0 : ENOENT;
    uint64_t deadline = ask_now_ms() + (unsigned)timeout_ms;
    for (int i = 0; i < n; i++) {
        if (!list && seen[i].pid != selector) continue;
        uint64_t now = ask_now_ms();
        if (wake >= 0 && now >= deadline) { err = ETIMEDOUT; break; }
        int remaining = wake >= 0 && deadline - now < 15000 ? (int)(deadline - now) : 15000;
        if (ask_terminal(store, seen[i].pid, body, remaining, answer, 131072, wake)) {
            err = errno ? errno : EIO;
            break;
        }
        bool ok = !strncmp(answer, "ok ", 3);
        receive(context, ok, ok ? answer + 3 : answer);
        err = ok ? 0 : EPROTO;
        if (!list || err) break;
    }
    free(answer);
    return err;
}

bool bm_workspace_linked(const char *directory, const char *id) {
    struct backmux_store store;
    return backmux_init_user_store_dir(directory, &store) == 0 && linked_held_by(&store, id, NULL, 0);
}

int bm_workspace_exchange(const char *directory, int selector, const char *request, int timeout_ms,
                          int wake, void *context, bm_workspace_receive receive) {
    struct backmux_store store;
    if (backmux_init_user_store_dir(directory, &store)) return EINVAL;
    return workspace_exchange(&store, selector, request, timeout_ms, wake, context, receive);
}

static void print_answer(void *context, bool ok, const char *text) {
    (void)context;
    fprintf(ok ? stdout : stderr, "%s\n", text);
}

int backmux_workspace_request(const struct backmux_store *store, const char *selector, const char *request) {
    int target = 0;
    if (!strcmp(selector, "current")) target = -1;
    else if (strcmp(selector, "all")) {
        long pid = strtol(selector, NULL, 10);
        if (pid <= 1 || pid > INT_MAX) return 1;
        target = (int)pid;
    }
    int err = workspace_exchange(store, target, request, 0, -1, NULL, print_answer);
    if (!err) return 0;
    if (err == EPROTO || err == EMSGSIZE || err == ENOMEM) return 1;
    fputs("backmux: the selected terminal is unavailable\n", stderr);
    return 10;
}
