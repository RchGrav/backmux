/* Per-pane scrollback archive cache: parks open reader, th_play, and
 * in-flight background loader across live/scrollback transitions, and
 * pre-warms local recorded panes on attach. */
#include "mux_scroll_internal.h"

struct mux_scroll_cache *mux_scroll_cache_new(void) {
    struct mux_scroll_cache *c = calloc(1, sizeof(*c));
    if (c) c->src.fd = -1;
    return c;
}

struct mux_scroll_cache *mux_scroll_cache_take(struct pane *p) {
    if (p && p->scroll_cache) {
        struct mux_scroll_cache *c = p->scroll_cache;
        p->scroll_cache = NULL;
        return c;
    }
    return mux_scroll_cache_new();
}

void mux_scroll_cache_free(struct mux_scroll_cache *c) {
    if (!c) return;
    if (c->loader) th_play_loader_free(c->loader);
    backmux_moves_close(&c->moves);
    if (c->r) th_reader_close(c->r);
    mux_th_close(&c->src);
    free(c);
}

void mux_scroll_cache_park(struct mux *m, struct mux_scroll *s) {
    struct mux_scroll_cache *c = s ? s->cache : NULL;
    if (!c) return;
    s->cache = NULL;
    struct pane *p = s->pane;
    bool in_base = false;
    for (int i = 0; p && i < MUX_SLOTS; i++)
        if (m->base[i] == p) {
            in_base = true;
            break;
        }
    if (in_base && (c->moves.play || c->loading || c->reloading)) {
        if (p->scroll_cache && p->scroll_cache != c) mux_scroll_cache_free(p->scroll_cache);
        p->scroll_cache = c;
    } else {
        mux_scroll_cache_free(c);
    }
}

bool mux_scroll_cache_start(const struct mux *m, const struct pane *p, struct mux_scroll_cache *c) {
    if (!c || !m || !m->store || !m->store->log_dir[0] || !p || !p->id[0]) return false;
    if (backmux_checked_snprintf(c->pinot_path, sizeof(c->pinot_path), "%s/%s.pinot",
                                 m->store->log_dir, p->id) != 0 ||
        !backmux_path_exists(c->pinot_path))
        return false;
    if (!c->loader && !(c->loader = th_play_loader_new())) return false;
    uint64_t gen = th_play_loader_open(c->loader, c->pinot_path, 0);
    if (gen == 0) return false;
    c->loading = true;
    c->load_gen = gen;
    return true;
}

void mux_scroll_cache_refresh(struct mux_scroll_cache *c) {
    if (!c || !c->moves.play) return;
    if (c->loader && !c->src.link) {
        bool needs_reload = false;
        if ((th_play_refresh_incremental(c->moves.play, &needs_reload) != TH_OK || needs_reload) &&
            !c->reloading) {
            uint64_t gen = th_play_loader_open(c->loader, c->pinot_path, 0);
            if (gen != 0) {
                c->reloading = true;
                c->load_gen = gen;
            }
        }
        if (c->r) (void)th_reader_refresh(c->r);
    } else {
        (void)mux_th_refresh(&c->src, c->r, &c->moves);
    }
}

void mux_scroll_cache_prewarm(const struct mux *m, struct pane *p) {
    if (!m || !m->store || !m->store->log_dir[0] || !p || !p->id[0] ||
        p->machine[0] || p->interface || p->ended || p->scroll_cache)
        return;
    char pinot_path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(pinot_path, sizeof(pinot_path), "%s/%s.pinot",
                                 m->store->log_dir, p->id) != 0 ||
        !backmux_path_exists(pinot_path))
        return;
    struct mux_scroll_cache *c = mux_scroll_cache_new();
    if (!c) return;
    struct mux_history_pending tmp = {0};
    c->r = mux_th_open(m, p, &c->src, &tmp);
    if (!c->r || c->src.link || !mux_scroll_cache_start(m, p, c)) {
        mux_scroll_cache_free(c);
        return;
    }
    p->scroll_cache = c;
}
