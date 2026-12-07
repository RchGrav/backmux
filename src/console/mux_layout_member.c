#include "mux.h"

struct pane *mux_layout_launch(struct mux *m, const char *recipe, const char **why) {
    FILE *input = mux_tmpfile();
    if (!input) {
        *why = "could not open the launch recipe";
        return NULL;
    }
    char *args[] = {"layout", "_launch-recipe", NULL};
    char id[ID_STR_LEN + 8] = "";
    bool ready = fputs(recipe, input) >= 0 && fflush(input) == 0 && fseek(input, 0, SEEK_SET) == 0 &&
                 fcntl(fileno(input), F_SETFD, FD_CLOEXEC) == 0;
    int rc = ready ? mux_run_self_input(NULL, fileno(input), args, NULL, 0, id, sizeof(id)) : -1;
    fclose(input);
    if (rc != 0 || !backmux_valid_id(id)) {
        *why = "fresh launch failed";
        return NULL;
    }
    struct pane *p = mux_open_id(m, id, "");
    if (!p) *why = "attachment failed";
    else mux_pane_identify(m, p);
    return p;
}

struct pane *mux_layout_open_session(struct mux *m, const struct backmux_run_record *r, const char *name,
                                     int slot, int *relocated, int *relaunched, int *attached,
                                     const char **why) {
    for (int i = 0; i < MUX_SLOTS; i++) {
        if (m->base[i] && !strcmp(m->base[i]->id, r->id)) {
            *relocated += i != slot;
            return m->base[i];
        }
    }
    bool ended = r->has_exit_code || r->has_ended_at || (r->has_state && strcmp(r->state, "running") != 0) ||
                 !r->has_console || !backmux_console_record_alive(r);
    const char *rname = r->has_name ? r->name : name;
    if (!r->recipe.mode_tty) {
        *why = "no terminal";
        return NULL;
    }
    if (ended && !mux_start_again(m, r->id, rname, true, false)) {
        *why = "relaunch failed";
        return NULL;
    }
    *relaunched += ended;
    struct pane *p = mux_open_id(m, r->id, rname);
    if (p) {
        *attached += !ended;
        mux_pane_identify(m, p);
    } else {
        *why = "attachment failed";
    }
    return p;
}
