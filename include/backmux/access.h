#pragma once
#ifndef BACKMUX_ACCESS_H
#define BACKMUX_ACCESS_H

#include "backmux/config.h"
#include "backmux/types.h"

int backmux_detect_invocation(struct backmux_invocation *inv, bool requested_system);
int backmux_init_invoking_user_store(const struct backmux_invocation *inv, struct backmux_store *store);
/* The user store of the person running the command, resolved without creating
 * anything: as root, the invoking user's under sudo, else root's own home. */
int backmux_init_personal_store(const struct backmux_invocation *inv, struct backmux_store *store);
/* Resolves the user's absolute home directory using one shared rule matching
 * Rust resolve_home_dir: sudo invoking_home when euid==0 with SUDO_USER, else
 * absolute HOME (refusing empty or relative HOME), else getpwuid(geteuid())
 * when HOME is unset. Returns 0 on success, -1 otherwise. */
int backmux_resolve_home(const struct backmux_invocation *inv, char *out, size_t cap);
const char *backmux_inv_home(const struct backmux_invocation *inv, char *out, size_t cap);

#endif /* BACKMUX_ACCESS_H */
