/* Private interface shared between mux_chat.c and mux_chat_history.c. */
#pragma once
#ifndef BACKMUX_CONSOLE_MUX_CHAT_INT_H
#define BACKMUX_CONSOLE_MUX_CHAT_INT_H

#include "mux.h"

int mux_chat_path(const struct mux *m, const char *what, char *out, size_t n);
bool mux_chat_call_id_of(const struct mux *m, const char *name, char *id, size_t n);
void mux_chat_replay_log(struct mux *m);
void mux_chat_look_history(struct mux *m);

#endif
