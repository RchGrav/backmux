#ifndef BACKMUX_MUX_EXPORT_H
#define BACKMUX_MUX_EXPORT_H

#include <stdbool.h>

struct mux;
struct pollfd;
struct backmux_export_prefs;
const char *mux_export_start(struct mux *m, char *const args[]);
/* Attaches preferences to the running export job so they are saved atomically
 * on success even if the Record Manager is closed or another row is opened. */
void mux_export_set_prefs(struct mux *m, const struct backmux_export_prefs *prefs, bool save_html_opts);
unsigned mux_export_percent(const struct mux *m);
/* The caller supplies two poll slots for progress and process exit. */
void mux_export_fds(const struct mux *m, struct pollfd *pair);
bool mux_export_needs_probe(const struct mux *m);
void mux_export_ready(struct mux *m, const struct pollfd *pair);
void mux_export_forget(struct mux *m);
void mux_manager_export_result(struct mux *m, bool ok, const char *error);

#endif
