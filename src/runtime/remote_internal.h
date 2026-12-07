#pragma once
/* runtime/remote_internal.h - what the remote_*.c and shim_*.c files
 * share: the transport (remote_connect.c) and what a machine is
 * (remote_probe.c). */
#include "backmux/remote.h"

struct backmux_remote;

/* The transport (remote_connect.c): the machine's command line with one more
 * word, a shell command to run there; its stdin and stdout are the link,
 * its stderr says why it failed. own_session: in a session of its own, so
 * the signals that end a relay's process group do not cut its connection
 * before the relay passes them on; ssh then cannot ask for a password. */
struct transport {
    pid_t pid;
    int in, out, err; /* our ends: write to in, read out and err */
};
int transport_start(struct transport *t, char **command, const char *script, bool own_session);
void transport_stop(struct transport *t);
/* The shell command that runs the shim there if a copy of this build's
 * is there, and otherwise asks for one (REMOTE_NEED_PREFIX OS ARCH). */
int transport_shim_script(char *out, size_t n);
/* Copies the shim for that OS and machine there, from the relay (in a
 * session of its own); 0, or -1 with why. */
int transport_upload(char **command, const char *os, const char *arch, char *why, size_t wn);
/* Reads what the machine prints before the shim's first frame, a byte at a
 * time so no frame byte is taken: 1 at the shim's banner, 0 when it asks
 * for a copy (os, arch: 16 bytes each), -1 with why. */
int transport_preamble(struct transport *t, char *why, size_t wn, char *os, char *arch);

/* What a remote machine is (remote_probe.c). */
enum remote_kind { REMOTE_KIND_SSH, REMOTE_KIND_SHIM, REMOTE_KIND_INSTALLED };
struct remote_system {
    enum remote_kind kind;
    char os[16], arch[16]; /* as uname -s and uname -m said; empty when it did not */
    unsigned protocol;     /* of a backmux installed there; 0: none */
};
/* From the kept answer, else by asking the machine over transport. -1 with
 * why when the machine cannot be reached. */
int remote_identify(const char *home, const struct backmux_remote *m, char **transport, struct remote_system *out,
                    char *why, size_t wn);
/* The kept answer only: 0, or -1 when there is none for the command as it is. */
int remote_remembered(const char *home, const struct backmux_remote *m, struct remote_system *out);
/* Drops the kept answer (the machine's command changed or it was removed). */
void remote_forget(const char *home, const char *name);
