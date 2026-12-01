#ifndef BACKMUX_MUX_EXPORT_H
#define BACKMUX_MUX_EXPORT_H

#include <stdbool.h>

struct mux;
const char *mux_export_start(struct mux *m, char *const args[]);
unsigned mux_export_percent(const struct mux *m);
void mux_export_tick(struct mux *m);
void mux_export_forget(struct mux *m);
void mux_manager_export_result(struct mux *m, bool ok, const char *error);

#endif
