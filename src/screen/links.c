/* screen/links.c - OSC 8 hyperlinks: ESC ] 8 ; params ; URI ST starts a link
 * and ESC ] 8 ; ; ST ends it. The characters written between carry the
 * link's id in their cells (a libvterm pen attribute, the backmux patch in
 * third_party/libvterm), so a link moves with its text; this file keeps the
 * address each id names. The table holds LINKS_MAX addresses; past that a
 * new address is not kept and its text is plain. */
#include "screen_impl.h"

#define LINKS_MAX 4096
#define LINK_URI_MAX 8192

struct backmux_links {
    char *uri[LINKS_MAX + 1]; /* by id; 0 unused */
    int count;
    char buf[LINK_URI_MAX + 64]; /* the OSC as it arrives, in fragments */
    size_t len;
    bool too_long;
};

static int intern(struct backmux_links *l, const char *uri) {
    for (int id = 1; id <= l->count; id++)
        if (!strcmp(l->uri[id], uri)) return id;
    if (l->count == LINKS_MAX) return 0;
    char *copy = strdup(uri);
    if (!copy) return 0;
    l->uri[++l->count] = copy;
    return l->count;
}

static int osc_cb(int command, VTermStringFragment frag, void *user) {
    struct backmux_screen *s = user;
    struct backmux_links *l = s->links;
    if (command != 8 || !l) return 0;
    if (frag.initial) l->len = 0, l->too_long = false;
    if (l->len + frag.len >= sizeof(l->buf)) l->too_long = true;
    else memcpy(l->buf + l->len, frag.str, frag.len), l->len += frag.len;
    if (!frag.final) return 1;
    l->buf[l->len] = '\0';
    const char *semi = strchr(l->buf, ';'); /* params ; URI */
    const char *uri = semi ? semi + 1 : "";
    vterm_state_set_link(s->state, l->too_long || !*uri ? 0 : intern(l, uri));
    return 1;
}

static const VTermStateFallbacks fallbacks = {.osc = osc_cb};

void backmux_screen_init_links(struct backmux_screen *s) {
    s->links = calloc(1, sizeof(*s->links));
    vterm_screen_set_unrecognised_fallbacks(s->vs, &fallbacks, s);
}

void backmux_screen_free_links(struct backmux_screen *s) {
    if (!s->links) return;
    for (int id = 1; id <= s->links->count; id++) free(s->links->uri[id]);
    free(s->links);
    s->links = NULL;
}

const char *backmux_screen_link(const struct backmux_screen *s, unsigned id) {
    return s && s->links && id >= 1 && id <= (unsigned)s->links->count ? s->links->uri[id] : NULL;
}
