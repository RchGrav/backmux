#include "mux_agent_color.h"
#include <string.h>

/* console/mux_agent_color.c - each agent harness's colors (mux_agent_color.h),
 * as the person chose them on 2026-12-08, in the 256-color palette: the text
 * color, and the text and background of the selected style. Bold white text
 * goes on the dark backgrounds, black on the light ones. */

struct agent_colors {
    const char *agent;
    int fg, sel_fg, sel_bg;
};

static const struct agent_colors colors[] = {
    {"claude", 208, 16, 208},      {"gemini", 39, 231, 27},       {"agy", 39, 231, 27},
    {"antigravity", 39, 231, 27},  {"codex", 42, 16, 35},         {"copilot", 141, 231, 92},
    {"cursor", 45, 231, 24},       {"cursor-agent", 45, 231, 24}, {"aider", 178, 16, 178},
    {"opencode", 203, 231, 160},   {"goose", 51, 16, 51},         {"cline", 51, 16, 51},
};
static const struct agent_colors other_agent = {"", 226, 16, 220}; /* no colors of its own */
static const struct agent_colors plain = {"", 255, 16, 255};       /* not an agent */

static const struct agent_colors *find(const char *agent) {
    if (!agent || !agent[0]) return &plain;
    for (size_t i = 0; i < sizeof(colors) / sizeof(colors[0]); i++)
        if (!strcmp(agent, colors[i].agent)) return &colors[i];
    return &other_agent;
}

int mux_agent_color(const char *agent) { return find(agent)->fg; }

struct comp_style mux_agent_style(const char *agent, bool selected) {
    const struct agent_colors *c = find(agent);
    if (!selected) return (struct comp_style){0, c->fg, 16};
    return (struct comp_style){BACKMUX_ATTR_BOLD, c->sel_fg, c->sel_bg};
}
