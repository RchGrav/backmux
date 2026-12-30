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

char *backmux_msg_format_pty(const struct backmux_store *store, const char *run_id, const char *from,
                             const char *text, size_t len, bool bracketed_paste,
                             char *header_out, size_t header_cap, size_t *out_len) {
    if (!header_out || !header_cap || (len > 0 && !text)) return NULL;
    backmux_msg_header(store, run_id, from, header_out, header_cap);
    size_t hl = strlen(header_out);
    const char *sender = (from && *from) ? from : "outside backmux";
    char footer[256];
    int fn = snprintf(footer, sizeof(footer), "\xe2\x94\x80\xe2\x94\x80\xe2\x94\x80 [end msg from %.130s] \xe2\x94\x80\xe2\x94\x80\xe2\x94\x80", sender);
    if (fn < 0) return NULL;
    size_t fl = (size_t)fn >= sizeof(footer) ? sizeof(footer) - 1 : (size_t)fn;
    size_t extra = bracketed_paste ? ((len > 0 && text[len - 1] == '\n') ? 1 : 2) : 1;
    if (len > SIZE_MAX - hl - fl - extra - 1) return NULL;
    size_t total = hl + len + fl + extra;
    char *full = malloc(total + 1);
    if (!full) return NULL;
    memcpy(full, header_out, hl);
    if (len > 0) memcpy(full + hl, text, len);
    size_t pos = hl + len;
    if (bracketed_paste) {
        if (!(len > 0 && text[len - 1] == '\n')) full[pos++] = '\n';
        memcpy(full + pos, footer, fl);
        pos += fl;
        full[pos++] = '\n';
    } else {
        for (size_t i = 0; i < pos; i++)
            if (full[i] == '\n' || full[i] == '\r') full[i] = ' ';
        full[pos++] = ' ';
        memcpy(full + pos, footer, fl);
        pos += fl;
    }
    full[pos] = '\0';
    if (out_len) *out_len = pos;
    return full;
}
