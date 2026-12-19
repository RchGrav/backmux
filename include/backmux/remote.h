#pragma once
#ifndef BACKMUX_REMOTE_H
#define BACKMUX_REMOTE_H
/* backmux/remote.h - processes on remote machines (src/runtime/remote_*.c,
 * shim_*.c, start_remote.c).
 *
 * backmux remote add/ls/rm keep the machines, each a name and the command
 * that reaches it (ssh host, ...). A --host launch first asks the machine
 * what it is (remote_probe.c). On a system this build carries a shim for,
 * the process runs under the shim (src/shim), and a relay here is the
 * program of its broker (shim_relay.c): the record, log and recording are
 * this machine's. Any other machine gets a plain ssh session in a terminal
 * here. */

#include "backmux/types.h"
#include "backmux/link.h"

/* The protocol of an installed backmux that a machine can be reached
 * through (backmux remote serve --protocol). */
/* 2: serve --link and --console, for linked machines; 3: --console takes a
 * generation and resumes; 4: a list names each process's agent, and a
 * message carries BACKMUX_LINK_SENDER; 5: a list carries the machine's
 * layouts; 6: the link carries the person's chat name, chat moving, and its
 * draft (linked_person.c) */
#define REMOTE_PROTOCOL 6
/* What the shim script prints when the machine has no copy of the shim:
 * then OS and processor, as uname -s and uname -m say them. */
#define REMOTE_NEED_PREFIX "BACKMUX-NEED "

struct backmux_store;
/* backmux remote add/ls/rm/relay/serve --protocol (remote_cmd.c). */
/* A command whose target is NAME@MACHINE, MACHINE one of the remote
 * machines (docs/linked-workspaces.md, section 11, rule 2): it runs there,
 * as backmux VERB with NAME, and true with its exit status in *rc. False
 * when the target names no machine, and nothing ran. */
int backmux_mcp_peer(const char *machine);
/* Linked chat uses the compositor's inbox. Arguments are borrowed for this call. */
int backmux_remote_chat(const struct backmux_store *store, const char *person, const char *target, char *body);
bool backmux_remote_forward(const struct backmux_store *store, const char *verb, int argc, char **argv, int *rc);
/* A message's sender from another machine (runtime/linked_msgs.c): when
 * BACKMUX_LINK_SENDER gives one, LABEL@NAME in out, NAME being that
 * machine's name here, and true. */
bool backmux_linked_sender(const struct backmux_store *store, char *out, size_t n);
int backmux_cmd_remote_action(const struct backmux_invocation *inv, const struct backmux_store *store, int argc,
                              char **argv);
/* backmux connect [USER@]ADDRESS [-u USER] [-k] [-p PASSWORD]: sign in with
 * ssh, save the machine under the host name it reports, and open its shell
 * (connect.c). */
int backmux_cmd_connect_action(const struct backmux_invocation *inv, const struct backmux_store *store, int argc, char **argv);
/* backmux acp --host NAME [--cwd DIR] [--] COMMAND...: an editor's ACP
 * session with the agent harness COMMAND on machine NAME (remote_acp.c). */
struct bm_broker_request;
typedef int (*backmux_broker_start)(const struct backmux_invocation *, const struct bm_broker_request *,
                                    int, char **, void *);
/* The callback borrows the validated broker arguments until it returns. */
int backmux_prepare_broker(const struct backmux_invocation *inv, const struct backmux_store *store,
                           const struct bm_broker_request *request, backmux_broker_start start, void *context);
int backmux_cmd_acp_action(const struct backmux_invocation *inv, const struct backmux_store *store, int argc,
                           char **argv, backmux_broker_start start);

#endif
