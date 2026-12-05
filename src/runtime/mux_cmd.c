/* runtime/mux_cmd.c - what the compositor needs from the runtime: the
 * person's chat name, their agent list and slide setting (read when a
 * terminal is prepared for panes), --agent remembering a harness, and
 * backmux swap, which finds the terminal showing the panes and asks it. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/console.h"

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
    const char *home = getenv("HOME");
    char list[1024] = "";
    if (!home || !*home) return;
    if (backmux_settings_get(home, "agents", list, sizeof(list)) != 0) list[0] = '\0';
    backmux_agents_set_extra(list);
    if (backmux_agent_name(word, NULL, 0)) return; /* an agent already: known by name, or listed */
    char next[1100];
    snprintf(next, sizeof(next), "%s%s%s", list, list[0] ? " " : "", word);
    if (backmux_settings_put(home, "agents", next) != 0) {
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
    const char *home = inv && inv->euid_root && inv->have_sudo_user && inv->invoking_home[0] ? inv->invoking_home
                                                                                           : getenv("HOME");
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

/* The pane list of the terminal showing panes (the one this runs inside, or
 * the only one), read into buf. The terminal's pid, or -1 (nothing read). */
static pid_t read_pane_list(const struct backmux_store *user_store, char *buf, size_t n) {
    char dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", user_store->base) != 0) return -1;
    const char *here = getenv("BACKMUX_ID");
    DIR *d = opendir(dir);
    struct dirent *e;
    pid_t found = -1;
    int count = 0;
    while (d && (e = readdir(d))) {
        int pid = 0;
        char tail[8] = "", path[BACKMUX_PATH_MAX], text[16384];
        if (sscanf(e->d_name, "mux.%d%7s", &pid, tail) != 1 || pid <= 1) continue;
        if ((kill(pid, 0) != 0 && errno == ESRCH) || backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0) continue;
        int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) continue;
        ssize_t got = read(fd, text, sizeof(text) - 1);
        close(fd);
        if (got < 0) continue;
        text[got] = '\0';
        count++;
        if ((here && *here && strstr(text, here)) || found < 0) {
            snprintf(buf, n, "%s", text);
            found = pid;
            if (here && *here && strstr(text, here)) count = 1; /* the one we are in decides */
        }
    }
    if (d) closedir(d);
    return count == 1 ? found : -1;
}

/* A place as the process at it, on the terminal showing panes: "32C" (zone,
 * window, letter; either case), or "2C" for that window of the zone the
 * view is in. 0 and id/name set; 1 the word is not a place, no terminal
 * says, or nothing is there. */
int backmux_place_to_id(const struct backmux_store *user_store, const char *word, char *id, size_t idn, char *name, size_t nn) {
    size_t n = word ? strlen(word) : 0;
    if (n != 2 && n != 3) return 1;
    char win = word[n - 2], let = (char)toupper((unsigned char)word[n - 1]);
    if (win < '1' || win > '9' || let < 'A' || let > 'D' || (n == 3 && (word[0] < '1' || word[0] > '9'))) return 1;
    char list[16384], want[4];
    if (read_pane_list(user_store, list, sizeof(list)) < 0) return 1;
    /* the zone: said, or the one the view's top-left place is in (the list's
     * "viewport X Y"; a zone is 6 places across, three zones to a row) */
    int zone = n == 3 ? word[0] - '0' : 1, vx = 0, vy = 0;
    const char *view = strstr(list, "viewport ");
    if (n == 2 && view && sscanf(view, "viewport %d %d", &vx, &vy) == 2 && vx >= 0 && vy >= 0) zone = (vy / 6) * 3 + vx / 6 + 1;
    if (zone < 1 || zone > 9) return 1;
    want[0] = (char)('0' + zone), want[1] = win, want[2] = let, want[3] = '\0';
    for (char *line = strtok(list, "\n"); line; line = strtok(NULL, "\n")) {
        char place[8], pid[ID_STR_LEN + 2], pname[ALIAS_MAX_LEN + 2];
        if (sscanf(line, "%7s %65s %64s", place, pid, pname) == 3 && !strcmp(place, want)) {
            snprintf(id, idn, "%s", pid);
            snprintf(name, nn, "%s", pname);
            return 0;
        }
    }
    return 1;
}

/* Ask the terminal showing panes: from inside a pane, that pane's terminal;
 * otherwise the one terminal with panes (several: the caller must say from
 * inside one). The request goes in chat/mux.<pid>.ask; the answer comes in
 * chat/mux.<pid>.result within wait_ms. 0 and *answer "ok..." or "error
 * WHY"; -1 when there was nobody to ask (said on stderr). */
static int ask_terminal(const struct backmux_store *user_store, const char *body, int wait_ms, const char *verb,
                        char *answer, size_t an) {
    answer[0] = '\0';
    char dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", user_store->base) != 0) return -1;
    DIR *d = opendir(dir);
    const char *here = getenv("BACKMUX_ID");
    struct mux_seen seen[16];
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
        seen[nseen].has_here = here && *here && strstr(text, here) != NULL;
        nseen++;
    }
    if (d) closedir(d);
    int pick = -1;
    for (int i = 0; i < nseen; i++)
        if (seen[i].has_here) pick = i;
    if (pick < 0 && nseen == 1) pick = 0;
    if (pick < 0) {
        if (nseen == 0) fprintf(stderr, "backmux: no terminal is showing panes (backmux shell, or Ctrl-Space Enter while attached)\n");
        else fprintf(stderr, "backmux: several terminals have panes; run backmux %s inside the one you mean\n", verb);
        return -1;
    }
    char req[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX + 8], res[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(req, sizeof(req), "%s/mux.%d.ask", dir, (int)seen[pick].pid) != 0 ||
        backmux_checked_snprintf(tmp, sizeof(tmp), "%s.tmp", req) != 0 ||
        backmux_checked_snprintf(res, sizeof(res), "%s/mux.%d.result", dir, (int)seen[pick].pid) != 0)
        return -1;
    unlink(res); /* an answer left from before is not this one's */
    int fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0 || backmux_write_all(fd, body, strlen(body)) != 0 || close(fd) != 0 || rename(tmp, req) != 0) {
        if (fd >= 0) unlink(tmp);
        fprintf(stderr, "backmux: error: cannot reach the terminal: %s\n", strerror(errno));
        return -1;
    }
    /* the compositor answers from its event loop */
    for (int waited = 0; waited < wait_ms; waited += 50) {
        int rfd = open(res, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (rfd >= 0) {
            ssize_t n = read(rfd, answer, an - 1);
            close(rfd);
            unlink(res);
            answer[n > 0 ? n : 0] = '\0';
            answer[strcspn(answer, "\n")] = '\0';
            return 0;
        }
        struct timespec sl = {0, 50 * 1000000L};
        nanosleep(&sl, NULL);
    }
    snprintf(answer, an, "error the terminal did not answer");
    return 0;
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
            fprintf(stderr, "usage: backmux swap TARGET,TARGET | TARGET TARGET   (places like 2C, process names or IDs)\n");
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
    if (ask_terminal(user_store, body, 2000, "swap", answer, sizeof(answer)) != 0) return 1;
    if (!strncmp(answer, "ok", 2)) {
        backmux_sig_note(inv, "backmux: swapped %s and %s\n", a, b);
        return 0;
    }
    fprintf(stderr, "backmux: %s\n", !strncmp(answer, "error ", 6) ? answer + 6 : answer);
    return 1;
}

/* backmux layout: the saved layouts (~/.config/backmux/layouts/NAME). list
 * and rm and default work on the files and the config; save and load ask
 * the terminal showing panes, which holds the base. */
static void list_layouts(const char *dir, const char *default_name) {
    DIR *d = opendir(dir);
    struct dirent *e;
    printf("%7s %5s %-20s %-7s %s\n", "WINDOWS", "PANES", "SAVED (UTC)", "DEFAULT", "NAME");
    while (d && (e = readdir(d))) {
        if (!backmux_valid_alias(e->d_name)) continue;
        char path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0) continue;
        struct stat st;
        int fd = backmux_open_owned_file_no_symlink(path, &st);
        if (fd < 0) continue;
        FILE *f = st.st_size <= MAX_LAYOUT_BYTES ? fdopen(fd, "r") : NULL;
        if (!f) { close(fd); continue; }
        bool seen[9][9] = {{0}};
        unsigned windows = 0, panes = 0;
        char *line = NULL, when[32] = "Unavailable";
        size_t capacity = 0;
        while (getline(&line, &capacity, f) >= 0) {
            char place[4], id[ID_STR_LEN];
            int offset = 0;
            bool recipe = sscanf(line, "recipe %3s %n", place, &offset) == 1 && offset > 0 && line[offset] == '{';
            bool reference = !recipe && (sscanf(line, "session %3s %64s", place, id) == 2 ||
                             sscanf(line, "pane %3s %64s", place, id) == 2) && backmux_valid_id(id);
            if ((!recipe && !reference) || strlen(place) != 3 ||
                place[0] < '1' || place[0] > '9' || place[1] < '1' || place[1] > '9' ||
                !strchr("ABCDabcd", place[2])) continue;
            bool *window = &seen[place[0] - '1'][place[1] - '1'];
            if (!*window) { *window = true; windows++; }
            panes++;
        }
        bool readable = feof(f) && !ferror(f);
        free(line);
        fclose(f);
        struct tm saved;
        if (gmtime_r(&st.st_mtime, &saved)) strftime(when, sizeof(when), "%Y-%m-%d %H:%M:%S", &saved);
        if (readable) printf("%7u %5u %-20s %-7s %s\n", windows, panes, when,
                             !strcmp(e->d_name, default_name) ? "Yes" : "No", e->d_name);
    }
    if (d) closedir(d);
}

int backmux_cmd_layout_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc, char **argv) {
    static const char usage[] = "usage: backmux layout list | save NAME | load NAME | rm NAME | default [NAME]\n";
    const char *home = inv && inv->euid_root && inv->have_sudo_user && inv->invoking_home[0] ? inv->invoking_home : getenv("HOME");
    char cfg[BACKMUX_PATH_MAX], dir[BACKMUX_PATH_MAX];
    if (argc < 1 || !home || backmux_settings_path(home, cfg, sizeof(cfg)) != 0) {
        fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    *strrchr(cfg, '/') = '\0';
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/layouts", cfg) != 0) return 1;
    const char *verb = argv[0], *name = argc > 1 ? argv[1] : NULL;
    if (argc == 1 && !strcmp(verb, "_launch-recipe")) return backmux_launch_layout_recipe(inv, user_store);
    /* The default: the layout the config names, while the slot (what
     * backmux shell opens with) still holds it or there is no slot. The
     * prefix then s writes the slot and leaves the name. */
    char deflt[ALIAS_MAX_LEN + 1] = "", slot_file[BACKMUX_PATH_MAX], named[BACKMUX_PATH_MAX];
    if (backmux_settings_get(home, "layout", deflt, sizeof(deflt)) != 0) deflt[0] = '\0';
    if (deflt[0] && backmux_checked_snprintf(slot_file, sizeof(slot_file), "%s/slot", cfg) == 0 && backmux_path_exists(slot_file) &&
        (backmux_checked_snprintf(named, sizeof(named), "%s/%s", dir, deflt) != 0 ||
         !backmux_same_owned_files(slot_file, named, MAX_LAYOUT_BYTES)))
        deflt[0] = '\0';
    if (!strcmp(verb, "list") && !name) {
        list_layouts(dir, deflt);
        return ferror(stdout) ? 1 : 0;
    }
    if (!strcmp(verb, "default") && !name) {
        if (!deflt[0]) return 1;
        printf("%s\n", deflt);
        return 0;
    }
    if (!name || !backmux_valid_alias(name) || argc > 2) {
        fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, name) != 0) return 1;
    if (!strcmp(verb, "rm")) {
        if (unlink(path) != 0) {
            fprintf(stderr, "backmux: no layout %s\n", name);
            return 1;
        }
        backmux_sig_note(inv, "Removed layout %s.\n", name);
        return 0;
    }
    if (!strcmp(verb, "default")) {
        if (access(path, R_OK) != 0) {
            fprintf(stderr, "backmux: no layout %s\n", name);
            return 1;
        }
        /* The slot (~/.config/backmux/slot) is what backmux opens with, so
         * making NAME the default puts a copy of it there; the config keeps
         * the name, for backmux layout default to print. */
        char slot[BACKMUX_PATH_MAX], tmp[BACKMUX_PATH_MAX + 16], *text = NULL;
        size_t tlen = 0;
        int fd = -1;
        bool copied = backmux_checked_snprintf(slot, sizeof(slot), "%s/slot", cfg) == 0 &&
                      backmux_checked_snprintf(tmp, sizeof(tmp), "%s.%d", slot, (int)getpid()) == 0 &&
                      backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &text, &tlen) == 0 &&
                      (fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600)) >= 0 &&
                      backmux_write_all(fd, text, tlen) == 0;
        if (fd >= 0 && close(fd) != 0) copied = false;
        free(text);
        if (!copied || rename(tmp, slot) != 0) {
            unlink(tmp);
            fprintf(stderr, "backmux: error: cannot write the layout backmux opens with: %s\n", strerror(errno));
            return 1;
        }
        if (backmux_settings_put(home, "layout", name) != 0) {
            fprintf(stderr, "backmux: error: cannot write the config: %s\n", strerror(errno));
            return 1;
        }
        backmux_sig_note(inv, "backmux: backmux shell opens with layout %s\n", name);
        return 0;
    }
    if (strcmp(verb, "save") && strcmp(verb, "load")) {
        fputs(usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    char body[160], answer[4120];
    snprintf(body, sizeof(body), "layout %s %s\n", verb, name);
    /* a load may start ended processes again: give it time */
    if (ask_terminal(user_store, body, 15000, "layout", answer, sizeof(answer)) != 0) return 1;
    if (!strncmp(answer, "ok", 2)) {
        if (!inv->quiet && answer[2] == ' ') puts(answer + 3);
        return 0;
    }
    fprintf(stderr, "backmux: %s\n", !strncmp(answer, "error ", 6) ? answer + 6 : answer);
    return 1;
}
