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

#endif /* BACKMUX_ACCESS_H */
