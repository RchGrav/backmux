#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* Leave space for "end\n" and the trailing NUL, even on a full list. */
#define LINKED_LIST_BODY (LINKED_LIST_MAX - 5)

#define COMMAND_BYTES 255

struct row {
    char *line;
    unsigned prefix, command;
    bool priority;
};

struct listing {
    struct linked_terminals *terms;
    struct row *rows;
    size_t n, cap, first, available;
};

/* Reserve every ID before assigning space to command previews. Only if
 * the headers alone exceed the store limit can history displace a running
 * or saved record, so release unsaved entries first in that case. */
static int retain(struct listing *l, const char *line, unsigned prefix, unsigned command, bool priority) {
    while (priority && prefix + 1 > l->available && l->first < l->n) {
        struct row *old = &l->rows[l->first++];
        if (old->priority) continue;
        l->available += old->prefix + 1;
        free(old->line);
        old->line = NULL;
    }
    if (prefix + 1 > l->available) return 0;
    if (l->n == l->cap) {
        size_t cap = l->cap ? l->cap * 2 : 32;
        struct row *rows = realloc(l->rows, cap * sizeof(*rows));
        if (!rows) return -1;
        l->rows = rows;
        l->cap = cap;
    }
    char *copy = strdup(line);
    if (!copy) return -1;
    l->rows[l->n++] = (struct row){copy, prefix, command, priority};
    l->available -= prefix + 1;
    return 0;
}

/* "p ID KIND SAVED NAME AGENT COMMAND": KIND is tty (a running terminal,
 * which can be attached), run (running, with no terminal), or ended; SAVED
 * is 1 for a saved process; AGENT is the agent harness that runs in it
 * (console/agents.c), or "-". */
static int add_record(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct listing *l = ctx;
    if (!r) return 0;
    bool running = !r->has_exit_code && !r->has_ended_at && (!r->has_state || !strcmp(r->state, "running")) &&
                   backmux_console_record_alive(r);
    const char *kind = !running ? "ended" : r->recipe.mode_tty && r->has_console ? "tty" : "run";
    struct linked_terminals *terms = l->terms;
    if (running && r->has_console && terms->count < sizeof(terms->items) / sizeof(terms->items[0])) {
        size_t i = terms->count++;
        snprintf(terms->items[i].id, ID_STR_LEN, "%s", id);
        terms->items[i].root = r->pid;
        terms->items[i].group = 0;
        (void)backmux_proc_foreground_group(r->pid, &terms->items[i].group);
    }
    char agent[AGENT_NAME_MAX] = "";
    bool has_agent = running && (backmux_agent_of_record(r, agent, sizeof(agent)) ||
                                 (r->pid > 0 && backmux_agent_in_foreground(-1, r->pid, agent, sizeof(agent))));
    if (!has_agent || !backmux_valid_alias(agent)) snprintf(agent, sizeof(agent), "-");
    char line[512];
    int n = snprintf(line, sizeof(line), "p %s %s %d %s %s ", id, kind, r->saved ? 1 : 0,
                     r->has_name && r->name[0] ? r->name : "-", agent);
    if (n <= 0 || (size_t)n + COMMAND_BYTES >= sizeof(line)) return -1;
    size_t len = strnlen(r->cmdline, COMMAND_BYTES);
    while (len && ((unsigned char)r->cmdline[len] & 0xc0) == 0x80) len--;
    for (size_t i = 0; i < len; i++) {
        char c = r->cmdline[i];
        line[n + i] = c == '\n' || c == '\r' || c == '\t' ? ' ' : c;
    }
    line[n + len] = '\0';
    return retain(l, line, (unsigned)n, (unsigned)len, running || r->saved);
}

/* Each byte of width costs one byte for each preview still longer than
 * that width. Short commands leave their unused space to longer ones. */
static unsigned preview_width(const struct listing *l) {
    size_t counts[COMMAND_BYTES + 1] = {0}, remaining = l->available, longer = 0;
    for (size_t i = 0; i < l->n; i++) {
        const struct row *r = &l->rows[i];
        if (!r->line) continue;
        counts[r->command]++;
        longer++;
    }
    for (unsigned width = 0; width < COMMAND_BYTES; width++) {
        longer -= counts[width];
        if (remaining < longer) return width;
        remaining -= longer;
    }
    return COMMAND_BYTES;
}

static size_t emit_rows(const struct listing *l, char *out, int dir) {
    unsigned width = preview_width(l);
    /* A separate optional line leaves the process row readable by old peers.
     * Never displace a process or shorten a command to send a size. */
    size_t spare = l->available;
    for (size_t i = 0; i < l->n; i++) {
        const struct row *r = &l->rows[i];
        if (r->line) spare -= r->command < width ? r->command : width;
    }
    size_t pos = 0;
    for (size_t i = 0; i < l->n; i++) {
        const struct row *r = &l->rows[i];
        if (!r->line) continue;
        if (spare >= 40 && dir >= 0) {
            char id[ID_STR_LEN];
            memcpy(id, r->line + 2, ID_HEX_LEN);
            id[ID_HEX_LEN] = 0;
            uint64_t bytes = backmux_recording_allocated_at(dir, id);
            if (bytes != UINT64_MAX) {
                int n = snprintf(out + pos, 40, "b %s %llu\n", id, (unsigned long long)bytes);
                pos += (size_t)n;
                spare -= (size_t)n;
            }
        }
        bool clip = r->command > width;
        unsigned dots = clip && width >= 3 ? 3 : 0;
        unsigned len = r->prefix + (clip ? width - dots : r->command);
        while (len > r->prefix && ((unsigned char)r->line[len] & 0xc0) == 0x80) len--;
        memcpy(out + pos, r->line, len);
        pos += len;
        if (dots) memcpy(out + pos, "...", dots);
        pos += dots;
        out[pos++] = '\n';
    }
    return pos;
}

static bool read_self(const char *path, char out[LINKED_TOKEN_LEN + 1]) {
    char *text = NULL;
    if (backmux_read_owned_file_capped(path, LINKED_TOKEN_LEN + 1, &text, NULL) != 0) return false;
    size_t n = strcspn(text, "\n");
    bool ok = n == LINKED_TOKEN_LEN && strspn(text, "0123456789abcdef") >= n;
    if (ok) snprintf(out, LINKED_TOKEN_LEN + 1, "%.*s", LINKED_TOKEN_LEN, text);
    free(text);
    return ok;
}

int linked_self_id(const struct backmux_store *store, char out[LINKED_TOKEN_LEN + 1]) {
    char path[BACKMUX_PATH_MAX], dir[BACKMUX_PATH_MAX];
    if (linked_path(store, "self", "", path, sizeof(path)) != 0) return -1;
    if (read_self(path, out)) return 0;
    /* Several links can start together on an empty store. Only publish
     * an ID that later connections and messages can also read. */
    if (linked_path(store, "", "", dir, sizeof(dir)) != 0) return -1;
    int lock = backmux_store_lock(dir);
    if (lock < 0) return -1;
    bool ok = read_self(path, out);
    if (!ok && linked_random_hex(out, LINKED_TOKEN_LEN) == 0) {
        char line[LINKED_TOKEN_LEN + 2];
        snprintf(line, sizeof(line), "%s\n", out);
        ok = remote_write_whole(path, line, LINKED_TOKEN_LEN + 1);
    }
    backmux_store_unlock(lock);
    return ok ? 0 : -1;
}

size_t linked_list_build(const struct backmux_store *store, const char *home, char *text, struct linked_terminals *terms) {
    char self[LINKED_TOKEN_LEN + 1];
    if (linked_self_id(store, self) != 0) return 0;
    size_t len = (size_t)snprintf(text, LINKED_LIST_BODY, "list\nmachine %s\n", self);
    terms->count = 0;
    struct listing l = {.terms = terms, .available = LINKED_LIST_BODY - len};
    int rc = backmux_for_each_record(store->record_dir, add_record, &l);
    if (rc == 0) {
        size_t layouts = linked_layouts_list(home, text + len, l.available);
        len += layouts;
        l.available -= layouts;
        int dir = open(store->log_dir, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
        len += emit_rows(&l, text + len, dir);
        if (dir >= 0) close(dir);
        memcpy(text + len, "end\n", 5);
    }
    for (size_t i = 0; i < l.n; i++) free(l.rows[i].line);
    free(l.rows);
    return rc == 0 ? len + 4 : 0;
}
