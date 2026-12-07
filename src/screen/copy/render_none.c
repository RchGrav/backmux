#include "backmux/config.h"
#include "backmux/screen.h"

/* screen/copy/render_none.c - render.c's place in a copy of backmux built
 * for a remote machine (make REMOTE_COPY=1, scripts/build_remote_builds.sh).
 * The copy draws no images: peek --image draws on the machine that asks,
 * from the screen the remote broker sends. render.c's font is half the size
 * of a copy, and is the part left out. */

void backmux_render_options_init(struct backmux_render_options *o) {
    memset(o, 0, sizeof(*o));
}

int backmux_snapshot_write_png(const struct backmux_snapshot *snap, const struct backmux_render_options *o, FILE *f) {
    (void)snap, (void)o, (void)f;
    errno = ENOTSUP;
    return -1;
}
