#pragma once
#ifndef BACKMUX_SANDBOX_INTERNAL_H
#define BACKMUX_SANDBOX_INTERNAL_H

#include "backmux/sandbox.h"

void backmux_sandbox_set_err(char *err, size_t err_cap, const char *fmt, ...);

/* Close every inherited fd > 2 except keep_fd (when >= 0). */
void backmux_sandbox_close_extra_fds(int keep_fd);

#ifdef __linux__
/* Apply Landlock read-only filesystem policy (graceful no-op if unsupported). */
int backmux_sandbox_linux_landlock(const struct backmux_sandbox_cfg *cfg,
                                   char *err, size_t err_cap);

/* Apply seccomp-BPF syscall filter (graceful no-op if arch/kernel unsupported). */
int backmux_sandbox_linux_seccomp(char *err, size_t err_cap);
#endif

#endif /* BACKMUX_SANDBOX_INTERNAL_H */
