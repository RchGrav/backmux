/* Native console controls and borrowed inputs for the Rust display session. */
#include "mux.h"
#include "compose_internal.h"
#include "backmux/app.h"
#include <math.h>

enum { MANUAL_OFF, MANUAL_LIGHT, MANUAL_SNOW, MANUAL_HEAVY, MANUAL_BLIZZARD,
       RAIN, STORM, THAW, LOCAL, MODE_COUNT };
enum { VISIBILITY, CONDITIONS, INTENSITY, FLOW, DRAINAGE, OUTLET, INHABITANTS,
       SPEED, SMOOTH, WEATHER, RESET, ROW_COUNT };

static const char *const labels[ROW_COUNT] = {
    "Effects", "Weather", "Intensity", "Water flow", "Drainage", "Drain water (d)",
    "Inhabitants", "Animation speed", "Smooth scrolling", "Local weather (w)", "Reset world (x)"
};
static const char *const modes[MODE_COUNT] = {
    "Clear", "Flurries", "Snow", "Heavy snow", "Blizzard", "Rain", "Thunderstorm", "Thaw", "Local weather"
};
static const char *const flows[BM_FLOW_COUNT] = {"Across panes", "Per pane", "Porous"};
static const char *const drains[BM_DRAIN_COUNT] = {"Auto-level", "Soil", "Manual", "Open"};

struct scene_box { int x, y, w, h, first, value, end, offset; };

static struct scene_box layout(const struct mux *m) {
    int w = m->tcols < 58 ? m->tcols : 58;
    int h = m->arows >= ROW_COUNT + 5 ? ROW_COUNT + 5 : ROW_COUNT + 2;
    /* Keep all rows reachable in the original 46 by 12 compact dialog. */
    int offset = 0;
    if (m->arows == ROW_COUNT + 1) {
        h = m->arows;
        offset = m->scene.row == RESET;
    }
    int x = (m->tcols - w) / 2, y = (m->arows - h) / 2;
    int label = w >= 50 ? 23 : 20;
    return (struct scene_box){x, y, w, h, y + (h > ROW_COUNT + 2 ? 2 : 1),
                              x + label, (w - label - 9) & ~1, offset};
}

static const char *hint(const struct mux *m) {
    const struct mux_scene *s = &m->scene;
    switch (s->row) {
    case VISIBILITY: return "Enter or v hides or shows the running scene.";
    case CONDITIONS:
        if (s->choice == LOCAL && !m->weather.monitoring)
            return "Set a location first. Enter or w opens Local weather.";
        if (s->choice >= MANUAL_LIGHT && s->choice <= MANUAL_BLIZZARD)
            return "Secondary drag rolls snowballs. Lift and stack them.";
        return "Enter applies. Clear stops new precipitation.";
    case INTENSITY: return "Use - or + to adjust precipitation from 20% to 500%.";
    case FLOW: return "Share water, separate panes or let glyphs seep.";
    case DRAINAGE: return "Limit depth, soak into soil, hold or drain water.";
    case OUTLET: return "Enter or d drains pooled water and keeps the weather.";
    case INHABITANTS: return "Toggle birds, aircraft and aquatic life.";
    case SPEED: return "Drag the slider or use Left and Right to set speed.";
    case SMOOTH: return "Animate pane scrolling. Off restores native text.";
    case WEATHER: return "Enter or w opens the report, location and alerts.";
    default: return "Enter or x clears weather, snow, ice and water.";
    }
}

static const char *weather_status(const struct mux_weather *f) {
    static const char *const status[] = {
        "Clock only", "Loading weather", "Weather unavailable",
        "NWS observation", "NWS forecast", "Expired NWS report"
    };
    if (f->details.count) return f->details.alert;
    return f->monitoring ? status[f->sky.source] : status[0];
}

static bool has_arrows(int row) {
    return row <= DRAINAGE || row == INHABITANTS || row == SMOOTH;
}

void mux_scene_draw(struct mux *m) {
    struct scene_box b = layout(m);
    const struct mux_scene *s = &m->scene;
    if (b.w < 46 || b.h > m->arows) {
        m->fl = FL_NONE;
        mux_notice(m, "Opening Effects requires 46 columns and 12 rows.");
        return;
    }
    mux_draw_frame(m, b.y, b.x, b.h, b.w, "Effects", "Up/Down  Left/Right  Enter  Esc Close");
    char intensity[12];
    snprintf(intensity, sizeof(intensity), "%d%%", s->percent);
    const char *values[ROW_COUNT] = {
        s->hidden ? "Hidden" : "On", modes[s->row == CONDITIONS ? s->choice : s->mode],
        intensity, flows[s->water_flow], drains[s->drainage], "Drain now", s->inhabitants ? "On" : "Off",
        NULL, s->smooth_scroll ? "On" : "Off", weather_status(&m->weather), "Reset"
    };
    for (int i = b.offset; i < ROW_COUNT && b.first + i - b.offset < b.y + b.h - 1; ++i) {
        bool selected = i == s->row;
        int y = b.first + i - b.offset;
        if (selected) comp_fill(m->comp, y, b.x + 1, b.w - 2, &ST_SEL);
        mux_put(m, y, b.x + 2, b.value - b.x - 3, labels[i], selected ? &ST_SEL : &ST_BOX);
        if (i == SPEED) {
            mux_speed_track(m, b.value, y, b.end, selected);
            continue;
        }
        const struct comp_style *style = selected ? &ST_SEL : &ST_KEY;
        int right = b.x + b.w - 3;
        if (has_arrows(i)) {
            mux_put(m, y, b.value, 1, "<", style);
            mux_put(m, y, right, 1, ">", style);
        }
        mux_put(m, y, b.value + 2, right - b.value - 3, values[i], style);
    }
    if (b.h > ROW_COUNT + 2)
        mux_put(m, b.y + b.h - 2, b.x + 2, b.w - 4, hint(m), &ST_BOX_DIM);
}

/* Browse weather without starting an intermediate rain or snow front. */
static void select_row(struct mux_scene *s, int row) {
    if (s->row == row) return;
    s->row = row;
    s->choice = s->mode;
}

static void cycle(struct mux *m, int dir) {
    struct mux_scene *s = &m->scene;
    switch (s->row) {
    case VISIBILITY: s->hidden = !s->hidden; break;
    case CONDITIONS:
        s->choice = (s->choice + dir + MODE_COUNT) % MODE_COUNT;
        if (s->choice != LOCAL || m->weather.monitoring) s->mode = s->choice;
        break;
    case INTENSITY:
        if ((dir < 0 && s->percent > 20) || (dir > 0 && s->percent < 500))
            s->percent += dir * 20;
        break;
    case FLOW: s->water_flow = (s->water_flow + dir + BM_FLOW_COUNT) % BM_FLOW_COUNT; break;
    case DRAINAGE: s->drainage = (s->drainage + dir + BM_DRAIN_COUNT) % BM_DRAIN_COUNT; break;
    case INHABITANTS: s->inhabitants = !s->inhabitants; break;
    case SMOOTH: s->smooth_scroll = !s->smooth_scroll; break;
    case SPEED: mux_speed_step(m, dir); break;
    }
}

static void activate(struct mux *m) {
    struct mux_scene *s = &m->scene;
    switch (s->row) {
    case VISIBILITY: case FLOW: case DRAINAGE: case INHABITANTS: case SMOOTH: cycle(m, 1); return;
    case CONDITIONS:
        if (s->choice == LOCAL && !m->weather.monitoring) {
            mux_weather_open(m);
            return;
        }
        s->mode = s->choice;
        break;
    case OUTLET: s->drain_open = true; break;
    case WEATHER: mux_weather_open(m); return;
    case RESET:
        if (s->behavior_attached && m->presenter) bm_scene_behavior_detach(m->presenter);
        *s = (struct mux_scene){.percent = 100, .inhabitants = true, .session_speed = s->session_speed,
                                .smooth_scroll = s->smooth_scroll, .clear = true};
        break;
    }
    m->fl = FL_NONE;
}

void mux_scene_key(struct mux *m, const unsigned char *seq, size_t n) {
    int key = n == 1 ? seq[0] : 0;
    if (n == 3 && seq[0] == 27 && (seq[1] == '[' || seq[1] == 'O') && seq[2] >= 'A' && seq[2] <= 'D')
        key = "kjlh"[seq[2] - 'A'];
    struct mux_scene *s = &m->scene;
    m->dirty = true;
    switch (key) {
    case 27: case 'q': m->fl = FL_NONE; m->speed_drag = false; break;
    case 'j': case 'k': select_row(s, (s->row + (key == 'j' ? 1 : -1) + ROW_COUNT) % ROW_COUNT); break;
    case 'h': case 'l': cycle(m, key == 'h' ? -1 : 1); break;
    case '-': case '+': case '=': select_row(s, INTENSITY); cycle(m, key == '-' ? -1 : 1); break;
    case '\n': case '\r': activate(m); break;
    case 'w': mux_weather_open(m); break;
    case 'v': s->hidden = !s->hidden; break;
    case 'd': select_row(s, OUTLET); activate(m); break;
    case 'x': select_row(s, RESET); activate(m); break;
#ifdef BACKMUX_TESTING
    /* The SnowRef art regression uses this fixture. Users build snowballs by dragging. */
    case 'm': s->snowman = true; m->fl = FL_NONE; break;
#endif
    default: {
        static const char quick[MODE_COUNT] = {
            [MANUAL_OFF] = 'o', [MANUAL_LIGHT] = 'f', [MANUAL_SNOW] = 's',
            [MANUAL_BLIZZARD] = 'b', [RAIN] = 'r', [THAW] = 't'
        };
        for (int i = 0; key && i < MODE_COUNT; ++i) {
            if (key == quick[i]) {
                s->mode = i;
                m->fl = FL_NONE;
                break;
            }
        }
    }
    }
}

void mux_scene_mouse(struct mux *m, int b, int col, int row, bool release) {
    struct scene_box box = layout(m);
    if (box.w < 46 || box.h > m->arows) return;
    if (m->speed_drag) {
        mux_speed_drag(m, col - box.value, box.end, release);
        return;
    }
    if (release || (b & 99)) return;
    m->dirty = true;
    if (col < box.x || col >= box.x + box.w || row < box.y || row >= box.y + box.h) {
        m->fl = FL_NONE;
        return;
    }
    if (row < box.first || row >= box.y + box.h - 1) return;
    int i = row - box.first + box.offset;
    if (i < 0 || i >= ROW_COUNT) return;
    select_row(&m->scene, i);
    if (i == SPEED) {
        if (col >= box.value && col <= box.value + box.end)
            mux_speed_drag(m, col - box.value, box.end, false);
    } else if (has_arrows(i) && col >= box.value - 1 && col <= box.value + 1) cycle(m, -1);
    else if (has_arrows(i) && col >= box.x + box.w - 4) cycle(m, 1);
    else if (i == INTENSITY) cycle(m, col < box.value ? -1 : 1);
    else if (i == CONDITIONS && col < box.value) cycle(m, 1);
    else activate(m);
}

void mux_scene_prepare(struct mux *m) {
    if (!m->presenter || m->assumed || !m->scene.percent) return;
    const struct bm_sky *sky = &m->weather.sky;
    int mode = m->scene.mode;
    bool local = mode == LOCAL;
    bool valid = m->weather.monitoring && (sky->source == 3 || sky->source == 4);
    bool storm = mode == STORM;
    struct compositor *c = m->comp;
    bool bar = mux_bar_on(m);
    struct bm_display display = {c->sources, c->view_count, c->edges, c->edge_count, &c->paint, c->transient, NULL};
    struct bm_scene_input input = {
        .display = &display,
        .now = m->now, .percent = m->scene.percent,
        .wind = local ? (valid ? sky->wind : 0) : mode == MANUAL_BLIZZARD ? 0.85f : 0,
        .celsius = local && valid ? sky->celsius : mode == THAW ? 8.f : storm ? 16.f : mode == RAIN ? 3.f : NAN,
        .rain = local && valid ? sky->rain : storm ? 0.8f : mode == RAIN ? 0.55f : 0.f,
        .severity = local ? sky->snow_severity : mode == MANUAL_LIGHT ? 1 :
                    mode == MANUAL_HEAVY ? 2 : mode == MANUAL_BLIZZARD ? 3 : 0,
        .snow = local ? valid && sky->snow : mode >= MANUAL_LIGHT && mode <= MANUAL_BLIZZARD,
        .bar = bar, .names = mux_info_on(m), .local = storm || (local && valid),
        .thunder = storm || sky->thunder, .air = storm ? BM_NORMAL : sky->air,
        .sky = {sky->arc, sky->daylight, storm ? 1.f : sky->cloud, sky->latitude, sky->sidereal, sky->moon},
        .views = c->views, .view_count = c->transient ? 0 : c->view_count,
        .scroll = m->scene.smooth_scroll && !c->transient && c->scroll.id ? c->scroll : (struct bm_scroll_motion){0},
        .borders = c->roles,
        .snowman = m->scene.snowman, .clear = m->scene.clear,
        .water_flow = m->scene.water_flow, .drainage = m->scene.drainage,
        .inhabitants = m->scene.inhabitants, .drain_open = m->scene.drain_open || m->scene.drainage == BM_DRAIN_OPEN,
        .hidden = m->scene.hidden, .smooth_scroll = m->scene.smooth_scroll && !c->scroll_conflict,
    };
    m->scene.drain_open = m->scene.clear = m->scene.snowman = false;
    if (c->rows <= 0 || c->cols <= 0 || c->rows > UINT16_MAX || c->cols > UINT16_MAX) return;
    struct bm_protection_delta delta;
    if (input.clear) comp_protection_reset(c);
    else if (input.view_count && (c->protection_slots || input.local || input.snow ||
             input.rain > 0 || input.snowman || input.smooth_scroll) && comp_protection_publish(c, &delta))
        input.protection = &delta;
    if (!bm_scene_prepare(m->presenter, &input, c->rows, c->cols, c->frame, c->chrome, backmux_marks)) {
        m->scene.mode = MANUAL_OFF;
        m->scene.behavior_attached = false;
        mux_notice(m, "FluiTTY could not prepare this scene.");
        return;
    }
}

/* A retained scene commits inside mux_present. Attach and drain only
 * after that commit so the initial checkpoint includes the real source. */
void mux_scene_presented(struct mux *m) {
    if (!m->presenter || m->assumed || !m->scene.percent) return;
    if (!m->scene.behavior_attached) {
        const char *sidecar = getenv("BACKMUX_BEHAVIOR_SIDECAR");
        if (sidecar && sidecar[0] != '\0') {
            const char *path = strcmp(sidecar, "1") == 0 ? NULL : sidecar;
            /* Anchor to the run's Unix clock once. Simulation deltas stay monotonic. */
            struct timespec wall;
            if (clock_gettime(CLOCK_REALTIME, &wall) != 0) return;
            uint64_t origin = (uint64_t)wall.tv_sec * TH_SECOND_NS + (uint64_t)wall.tv_nsec;
            m->scene.behavior_attached =
                bm_scene_behavior_attach(m->presenter, path, origin, 1, 1);
        }
    }
    if (m->scene.behavior_attached) mux_scene_drain_behavior(m);
}

void mux_scene_drain_behavior(struct mux *m) {
    if (!m || !m->presenter || !m->scene.behavior_attached) return;
    void *follower = bm_scene_behavior_follower(m->presenter);
    if (!follower) return;
    uint8_t stack_buf[4096];
    bool received = false;
    for (int i = 0; i < 64; i++) {
        size_t need = bm_scene_behavior_drain_packet(m->presenter, stack_buf, sizeof(stack_buf));
        if (need == 0) break;
        uint8_t *packet = stack_buf;
        if (need > sizeof(stack_buf)) {
            packet = malloc(need);
            if (!packet) return; /* The producer still owns this packet. */
            if (bm_scene_behavior_drain_packet(m->presenter, packet, need) != need) {
                free(packet);
                return;
            }
        }
        received = bm_scene_behavior_ingest_live(follower, packet, need, UINT64_MAX);
        if (packet != stack_buf) free(packet);
        if (!received) {
            mux_notice(m, "The effects follower could not replay a packet.");
            return;
        }
    }
    if (received && !bm_scene_behavior_drain_packet(m->presenter, NULL, 0) &&
        !bm_scene_behavior_matches(m->presenter, follower))
        mux_notice(m, "The effects follower is out of sync.");
}

struct mux_behavior_player *mux_play_open_behavior(const char *log_dir, const char *pane_id) {
    const char *opt = getenv("BACKMUX_BEHAVIOR_SIDECAR");
    if (!opt || opt[0] == '\0' || !log_dir || !pane_id || !pane_id[0]) return NULL;
    char pinot[BACKMUX_PATH_MAX];
    if (strcmp(opt, "1") == 0) {
        int n = snprintf(pinot, sizeof(pinot), "%s/%s.pinot", log_dir, pane_id);
        if (n <= 0 || (size_t)n >= sizeof(pinot)) return NULL;
        opt = pinot;
    }
    void *engine = bm_behavior_player_open(opt, true);
    if (!engine) return NULL;
    struct mux_behavior_player *player = calloc(1, sizeof(*player));
    if (player) {
        player->engine = engine;
        player->origin_ns = bm_behavior_player_origin_ns(engine);
    } else bm_behavior_player_drop(engine);
    return player;
}

void mux_play_close_behavior(struct mux_behavior_player *player) {
    bm_behavior_player_drop(player->engine);
    free(player);
}
