/* Native console controls and borrowed inputs for the Rust display session. */
#include "mux.h"
#include "compose_internal.h"
#include "backmux/app.h"
#include <math.h>

enum { MANUAL_OFF, MANUAL_LIGHT, MANUAL_SNOW, MANUAL_HEAVY, MANUAL_BLIZZARD, RAIN, THAW, LOCAL, STORM };
static const char *const choices[] = {
    "End precipitation", "Flurries", "Snow", "Heavy snow", "Blizzard", "Rain", "Thaw", "Local weather", "Thunderstorm", "Snowman",
    "Living Type", "Hide effects", "Clear scene"
};
static const char keys[] = "ofshbrtwdmlvx";
enum { HEIGHT = 16, WIDTH = 33 };

static int left(const struct mux *m) { return (m->tcols - WIDTH) / 2; }
static int top(const struct mux *m) { return (m->arows - HEIGHT) / 2; }

void mux_scene_draw(struct mux *m) {
    int x = left(m), y = top(m);
    if (m->tcols < WIDTH || m->arows < HEIGHT) {
        m->fl = FL_NONE;
        mux_notice(m, "Effects need 33 columns and 16 rows.");
        return;
    }
    mux_draw_frame(m, y, x, HEIGHT, WIDTH, "Effects", "Esc Close");
    for (int i = 0; i < 13; i++) {
        char label[48];
        const char *text = (keys[i] == 'v' && m->scene.hidden) ? "Show effects" : choices[i];
        snprintf(label, sizeof(label), "%c   %s", keys[i], text);
        if (i == m->scene.mode) mux_put(m, y + i + 1, x + 2, 1, "●", &ST_KEY);
        mux_put(m, y + i + 1, x + 4, WIDTH - 6, label, &ST_HEAD);
    }
    char value[40];
    snprintf(value, sizeof(value), "−    Snowfall %3d%%    +", m->scene.percent);
    mux_put(m, y + 14, x + 4, WIDTH - 6, value, &ST_KEY);
}

void mux_scene_key(struct mux *m, const unsigned char *seq, size_t n) {
    int key = n == 1 ? seq[0] : 0;
    if (n == 3 && seq[0] == 27 && seq[1] == '[')
        key = seq[2] == 'D' ? '-' : seq[2] == 'C' ? '+' : 0;
    m->dirty = true;
    if (key == '-' || key == '+' || key == '=') {
        int v = m->scene.percent + (key == '-' ? -20 : 20);
        m->scene.percent = v < 20 ? 20 : v > 500 ? 500 : v;
        return;
    }
    const char *choice = key ? strchr(keys, key) : NULL;
    if (choice) {
        int i = (int)(choice - keys);
        if (i == LOCAL && !m->weather.monitoring) {
            mux_notice(m, "Set a weather location first.");
        } else if (i <= STORM) m->scene.mode = i;
        else if (key == 'm') m->scene.snowman = true;
        else if (key == 'l') m->scene.living = true;
        else if (key == 'v') m->scene.hidden = !m->scene.hidden;
        else {
            if (m->scene.behavior_attached && m->presenter) bm_scene_behavior_detach(m->presenter);
            m->scene.mode = MANUAL_OFF, m->scene.clear = true, m->scene.grabbed = false, m->scene.hidden = false, m->scene.behavior_attached = false;
        }
    } else if (key != 27 && key != 'q' && key != '\r') return;
    m->fl = FL_NONE;
}

void mux_scene_mouse(struct mux *m, int col, int row) {
    int x = col - left(m), y = row - top(m);
    unsigned char key = 27;
    if (x >= 0 && x < WIDTH && y >= 0 && y < HEIGHT) {
        if (y >= 1 && y <= 13) key = keys[y - 1];
        else if (y == 14) key = x < WIDTH / 2 ? '-' : '+';
        else return;
    }
    mux_scene_key(m, &key, 1);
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
        .borders = c->roles,
        .snowman = m->scene.snowman, .living = m->scene.living, .clear = m->scene.clear,
        .hidden = m->scene.hidden,
    };
    m->scene.living = m->scene.clear = m->scene.snowman = false;
    if (c->rows <= 0 || c->cols <= 0 || c->rows > UINT16_MAX || c->cols > UINT16_MAX) return;
    struct bm_protection_delta delta;
    if (input.clear) comp_protection_reset(c);
    else if (input.view_count && (c->protection_slots || input.local || input.snow ||
             input.rain > 0 || input.living || input.snowman) && comp_protection_publish(c, &delta))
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
