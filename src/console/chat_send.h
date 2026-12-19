#pragma once
/* console/chat_send.h - the helper process of one chat send (chat_send.c).
 * Each runs in a child of the broker or compositor, writes one line on wfd
 * ("ok ..." or "error WHY"), and exits. */
#include <stdbool.h>
#include <stddef.h>

struct backmux_store;
#define CHAT_SEND_RESULT_MAX 256

/* To a process here, through its console at sock, from self_id (op: a
 * person's chat name, not a process). */
_Noreturn void chat_send_helper(const char *sock, const char *self_id, bool op, const char *body, size_t body_len, int wfd);
/* To NAME@MACHINE, a process on a linked machine: backmux msg runs it
 * (runtime/linked_msgs.c), from self, a process ID or (person) a chat
 * name. */
_Noreturn void chat_send_linked(const struct backmux_store *store, const char *target, const char *self, bool person, const char *body, size_t body_len,
                                int wfd);

struct backmux_run_record;
bool chat_record_live(const struct backmux_run_record *r);
_Noreturn void chat_send_acp(const char *store, const char *target, const char *person, const char *run_id,
                             const char *body, size_t len, int wfd);
