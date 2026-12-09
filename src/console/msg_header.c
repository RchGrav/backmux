/* console/msg_header.c - the line before every message a broker types: who
 * sent it, who receives it, and the reply command. The reply names the
 * receiver with --as: a program that several panes share runs the reply for
 * all of them, and only the header says which pane it is (runtime/msg_sender.c). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/console_internal.h"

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
    if (me[0])
        snprintf(out, n, "[msg from %.130s to %s; reply: backmux msg --as %s %.130s \"...\"] ", from, me, me, from);
    else
        snprintf(out, n, "[msg from %.130s; reply: backmux msg %.130s \"...\"] ", from, from);
}
