/* console/msg_header.c - the line before every message a broker types: who
 * sent it, who receives it, and the reply command. The reply names the
 * receiver with --as: a program that several panes share runs the reply for
 * all of them, and only the header says which pane it is (runtime/msg_sender.c). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/console_internal.h"

static bool mcp_attached(const struct backmux_store *store, const char *run_id) {
    if (!store || !store->console_dir[0] || !run_id || !*run_id) return false;
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.mcp", store->console_dir, run_id) != 0)
        return false;
    int fd = open(path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0) return false;
    char buf[32];
    ssize_t got = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (got <= 0) return false;
    buf[got] = '\0';
    char *end = NULL;
    long pid = strtol(buf, &end, 10);
    if (pid <= 0 || (end && *end != '\0' && *end != '\n' && *end != '\r')) return false;
    return kill((pid_t)pid, 0) == 0 || errno == EPERM;
}

void backmux_msg_header(const struct backmux_store *store, const char *run_id, const char *from, char *out, size_t n) {
    if (!from) {
        snprintf(out, n, "[msg from outside backmux] ");
        return;
    }
    /* the receiver's name as its record has it now: a rename changes it */
    char me[ALIAS_MAX_LEN + 1] = "", path[BACKMUX_PATH_MAX];
    struct backmux_run_record r;
    if (store && run_id && *run_id && backmux_load_record_by_id(store->record_dir, run_id, &r, path, sizeof(path)) == 0) {
        char display[ID_DISPLAY_HEX_LEN + 1];
        snprintf(me, sizeof(me), "%s", r.has_name && r.name[0] ? r.name : backmux_run_id_display(r.id, display));
        backmux_free_run_record(&r);
    }
    bool mcp = mcp_attached(store, run_id);
    if (mcp && me[0])
        snprintf(out, n, "[msg from %.130s to %s; reply with the backmux_msg tool to %.130s] ", from, me, from);
    else if (mcp)
        snprintf(out, n, "[msg from %.130s; reply with the backmux_msg tool to %.130s] ", from, from);
    else if (me[0])
        snprintf(out, n, "[msg from %.130s to %s; reply: backmux msg --as %s %.130s \"...\"] ", from, me, me, from);
    else
        snprintf(out, n, "[msg from %.130s; reply: backmux msg %.130s \"...\"] ", from, from);
}
