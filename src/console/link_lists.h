#pragma once
/* console/link_lists.h - the process lists of linked machines, as the link
 * (runtime/linked_machines.c) keeps them in <store>/links/NAME.list. The
 * Record Manager (mux_links.c) and chat (chat.c) read them. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/console.h"

#define LINK_COMMAND_MAX 256

enum link_kind { LINK_TERMINAL, LINK_ACP, LINK_RUNNING, LINK_ENDED };

/* One process of a linked machine: "p ID KIND SAVED NAME AGENT COMMAND". */
struct link_row {
    char id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1], machine[ALIAS_MAX_LEN + 1];
    uint64_t recording_bytes; /* UINT64_MAX for older peers */
    char agent[AGENT_NAME_MAX]; /* "" when no agent harness runs in it */
    char command[LINK_COMMAND_MAX];
    enum link_kind kind;
    bool saved;
};

/* Calls fn with each process of each linked machine, until it returns
 * true. A list with this store's own ID is skipped, and of two lists with
 * one ID (two machines that link each other), the one under a remote
 * machine's name here is read. home: where the remote machines are kept
 * (NULL: none is a remote machine). */
void link_lists_each(const struct backmux_store *store, const char *home, bool (*fn)(const struct link_row *, void *),
                     void *ctx);
/* Whether target, NAME@MACHINE (NAME a name or ID), is listed by MACHINE
 * and has not ended. *listed: whether MACHINE's list is there (it is not
 * while the link is down). */
bool link_lists_running(const struct backmux_store *store, const char *home, const char *target, bool *listed);
/* The layouts the linked machines listed (runtime/linked_layouts.c):
 * fn(machine, name, ctx) for each, true to stop. layout: one of them as
 * the text of a layout file, which the caller frees; 0, or -1 when that
 * machine lists no such layout. */
void link_lists_layouts(const struct backmux_store *store, const char *home,
                        bool (*fn)(const char *machine, const char *name, void *), void *ctx);
int link_lists_layout(const struct backmux_store *store, const char *home, const char *machine, const char *name,
                      char **text);
/* The name here of the machine whose store ID is id: a remote machine's
 * name before a name its link gave. False when no list has that ID. */
bool link_lists_machine_name(const struct backmux_store *store, const char *home, const char *id, char *out, size_t n);
/* This machine's name on machine, as that machine's link told it
 * (<store>/links/MACHINE.as). False when it has not. */
bool link_lists_known_as(const struct backmux_store *store, const char *machine, char *out, size_t n);
