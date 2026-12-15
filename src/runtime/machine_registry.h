#pragma once

#include "backmux/app.h"

struct registry_call {
    FILE *out, *err;
    const char *error, *color;
    bm_record_admit admit;
    bm_machine_emit emit;
    void *context;
    int wake_fd;
    struct bm_machine_rename rename;
};

int remote_rename(struct registry_call *call, const struct backmux_store *store, const char *home,
                  const struct backmux_remote *source, const char *old, const char *name);
int linked_rename(struct registry_call *call, const struct backmux_store *store, const char *home,
                  const char *old, const char *name);
