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
        else m->scene.mode = MANUAL_OFF, m->scene.clear = true, m->scene.grabbed = false, m->scene.hidden = false, m->scene.behavior_attached = false;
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
    if (!bm_scene_prepare(m->presenter, &input, c->rows, c->cols, c->frame, c->chrome, backmux_marks)) {
        m->scene.mode = MANUAL_OFF;
        m->scene.behavior_attached = false;
        mux_notice(m, "FluiTTY could not prepare this scene.");
        return;
    }
    if (!m->scene.behavior_attached) {
        const char *sidecar = getenv("BACKMUX_BEHAVIOR_SIDECAR");
        if (sidecar && sidecar[0] != '\0') {
            const char *path = strcmp(sidecar, "1") == 0 ? NULL : sidecar;
            if (bm_scene_behavior_attach(m->presenter, path, (uint64_t)(m->now > 0 ? m->now : 1), 1, 1))
                m->scene.behavior_attached = true;
        }
    }
}
