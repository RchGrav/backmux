#pragma once
/* runtime/remote_internal.h - what the remote_*.c files share: the file
 * copy (remote_mirror.c) and the transport's start (remote_connect.c). */
#include "backmux/remote.h"

struct mirror_file {
    uint64_t sent; /* bytes the relay has */
    uint64_t hash; /* remote_tail_hash of the file up to sent */
    dev_t dev;
    ino_t ino;
    bool exists, checked, reset;
};
struct mirror_out {
    char dir[BACKMUX_PATH_MAX], id[ID_STR_LEN];
    struct mirror_file f[REMOTE_MIRROR_FILES];
};
void mirror_out_init(struct mirror_out *m, const char *dir, const char *id);
void mirror_out_resume(struct mirror_out *m, const unsigned char *p, size_t len);
/* Queues what the files gained, up to budget bytes; true when all is sent. */
bool mirror_out_scan(struct mirror_out *m, struct remote_link *l, size_t budget);

struct mirror_in {
    char dir[BACKMUX_PATH_MAX], id[ID_STR_LEN];
    int fd[REMOTE_MIRROR_FILES];
};
void mirror_in_init(struct mirror_in *m, const char *dir, const char *id);
int mirror_in_apply(struct mirror_in *m, const struct remote_frame *f);
int mirror_in_resume(struct mirror_in *m, const char *remote_id, unsigned char **out, size_t *n);
int mirror_in_sync(struct mirror_in *m);
void mirror_in_close(struct mirror_in *m);

/* The transport (remote_connect.c): the machine's command line with one more
 * word, a shell command to run there; its stdin and stdout are the link,
 * its stderr says why it failed. */
struct transport {
    pid_t pid;
    int in, out, err; /* our ends: write to in, read out and err */
};
int transport_start(struct transport *t, char **command, const char *script);
void transport_stop(struct transport *t);
/* The shell command that runs serve there if a copy of this build is
 * there, and otherwise asks for one (REMOTE_NEED_PREFIX OS ARCH). */
int transport_serve_script(char *out, size_t n);
/* Copies the build for that OS and machine there; 0, or -1 with why. */
int transport_upload(char **command, const char *os, const char *arch, char *why, size_t wn);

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
