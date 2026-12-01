#ifndef BACKMUX_MUX_SELF_H
#define BACKMUX_MUX_SELF_H

#include <stdbool.h>
#include <stdio.h>
#include <sys/types.h>

pid_t mux_spawn_self(const char *cwd, int input, char *const args[], FILE *errors, FILE *output, bool detached);
void mux_read_self_line(FILE *stream, char *line, size_t size);

#endif
