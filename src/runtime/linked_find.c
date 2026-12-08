/* runtime/linked_find.c - a process of a linked machine by its name, as
 * that machine's list here says (<store>/links/MACHINE.list, kept by the
 * link: runtime/linked_machines.c). Its name is typed alone, with no
 * machine after it: backmux NAME, and the start of a name (shorten.c). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/store.h"

#include <dirent.h>

int backmux_linked_find(const struct backmux_store *store, const char *word, bool prefix, struct backmux_linked_hit *hit) {
    char dir[BACKMUX_PATH_MAX];
    int hits = 0;
    if (!store || !store->base[0] || !backmux_valid_alias(word) ||
        backmux_checked_snprintf(dir, sizeof(dir), "%s/links", store->base) != 0)
        return 0;
    DIR *d = opendir(dir);
    size_t wl = strlen(word);
    for (struct dirent *e; d && (e = readdir(d));) {
        char machine[ALIAS_MAX_LEN + 1], path[BACKMUX_PATH_MAX], *text = NULL;
        size_t nl = strlen(e->d_name);
        int keeper = 0;
        if (nl <= 5 || nl - 5 > ALIAS_MAX_LEN || strcmp(e->d_name + nl - 5, ".list") != 0) continue;
        snprintf(machine, sizeof(machine), "%.*s", (int)(nl - 5), e->d_name);
        if (!backmux_valid_alias(machine) || backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0 ||
            backmux_read_owned_file_no_symlink(path, &text) != 0)
            continue;
        /* a list whose link has stopped is old: its processes may be gone */
        if (sscanf(text, "pid %d", &keeper) == 1 && keeper > 1 && (kill(keeper, 0) == 0 || errno != ESRCH)) {
            for (char *line = strtok(text, "\n"); line; line = strtok(NULL, "\n")) {
                char id[ID_STR_LEN + 2], kind[8], name[ALIAS_MAX_LEN + 2];
                int saved = 0;
                if (sscanf(line, "p %13s %7s %d %65s", id, kind, &saved, name) != 4 || !backmux_valid_id(id)) continue;
                if (prefix ? strncmp(name, word, wl) != 0 : strcmp(name, word) != 0) continue;
                if (hits++ == 0 && hit) {
                    snprintf(hit->machine, sizeof(hit->machine), "%s", machine);
                    snprintf(hit->id, sizeof(hit->id), "%.*s", ID_STR_LEN - 1, id);
                    snprintf(hit->name, sizeof(hit->name), "%.*s", ALIAS_MAX_LEN, name);
                    hit->running = strcmp(kind, "ended") != 0, hit->tty = !strcmp(kind, "tty");
                }
            }
        }
        free(text);
    }
    if (d) closedir(d);
    return hits;
}
