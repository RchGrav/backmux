#include "backmux/config.h"
#include "sandbox_internal.h"

#if !defined(__linux__) && !defined(__APPLE__)

int backmux_sandbox_apply(const struct backmux_sandbox_cfg *cfg,
                          char *err, size_t err_cap) {
    if (!cfg || !cfg->enabled) return 0;
    errno = ENOTSUP;
    backmux_sandbox_set_err(err, err_cap, "sandboxing is not supported on this platform");
    return -1;
}

int backmux_sandbox_exec(const struct backmux_sandbox_cfg *cfg, int keep_fd,
                         const char *exec_path, char *const *argv,
                         char *err, size_t err_cap) {
    (void)keep_fd;
    (void)exec_path;
    (void)argv;
    return backmux_sandbox_apply(cfg, err, err_cap);
}

#else
typedef int backmux_sandbox_stub_unused_t;
#endif
