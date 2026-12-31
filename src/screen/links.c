/* screen/links.c - OSC 8 hyperlinks and OSC 52 clipboard selection. */
#include "screen_impl.h"

#define LINKS_MAX 4096
#define LINK_URI_MAX 8192
#define SCREEN_CLIP_LIMIT (1024u * 1024u)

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
    if (s && s->blood_vt) {
        const struct backmux_vt_ops *ops = backmux_vt_ops_get();
        return ops ? ops->link(s, id) : NULL;
    }
    return s && s->links && id >= 1 && id <= (unsigned)s->links->count ? s->links->uri[id] : NULL;
}

static int selection_set_cb(VTermSelectionMask mask, VTermStringFragment frag, void *user) {
    struct backmux_screen *s = user;
    if (!s->live || !(mask & (VTERM_SELECTION_CLIPBOARD | VTERM_SELECTION_SELECT | VTERM_SELECTION_PRIMARY))) return 1;
    if (frag.initial) {
        s->clip_len = 0;
        s->clip_bad = false;
    } else if (!frag.str && !frag.final) {
        s->clip_len = 0;
        s->clip_bad = true;
        return 1;
    }
    if (!s->clip_bad && frag.str && frag.len > 0) {
        if (frag.len > SCREEN_CLIP_LIMIT - s->clip_len) {
            s->clip_len = 0;
            s->clip_bad = true;
            return 1;
        }
        if (s->clip_len + frag.len > s->clip_cap) {
            size_t cap = s->clip_cap ? s->clip_cap : 1024;
            while (cap < s->clip_len + frag.len) cap *= 2;
            char *p = realloc(s->clip, cap);
            if (!p) {
                s->clip_bad = true;
                return 1;
            }
            s->clip = p;
            s->clip_cap = cap;
        }
        memcpy(s->clip + s->clip_len, frag.str, frag.len);
        s->clip_len += frag.len;
    }
    if (frag.final && !s->clip_bad && s->clip_len > 0) {
        char *copy = malloc(s->clip_len);
        if (copy) {
            memcpy(copy, s->clip, s->clip_len);
            free(s->clip_ready);
            s->clip_ready = copy;
            s->clip_ready_len = s->clip_len;
        }
        s->clip_len = 0;
    }
    return 1;
}

static const VTermSelectionCallbacks selection_callbacks = {
    .set = selection_set_cb,
};

void backmux_screen_init_selection(struct backmux_screen *s) {
    vterm_state_set_selection_callbacks(s->state, &selection_callbacks, s, s->sel_scratch, sizeof(s->sel_scratch));
}

bool backmux_screen_take_clipboard(struct backmux_screen *s, char **out, size_t *len) {
    if (s && s->blood_vt) {
        const struct backmux_vt_ops *ops = backmux_vt_ops_get();
        return ops ? ops->take_clipboard(s, out, len) : false;
    }
    if (!s || !s->clip_ready) return false;
    *out = s->clip_ready;
    *len = s->clip_ready_len;
    s->clip_ready = NULL;
    s->clip_ready_len = 0;
    return true;
}
