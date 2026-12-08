#include "mux_agent_color.h"
#include <string.h>

/* console/mux_agent_color.c - each agent harness's color (mux_agent_color.h),
 * as the person chose them on 2026-12-08: 256-color indexes, with the text
 * color that reads on each when the pane is selected. */

static const struct {
    const char *agent;
    int color, on;
} colors[] = {
    {"claude", 166, 231}, {"gemini", 33, 231},   {"agy", 33, 231},     {"antigravity", 33, 231},
    {"codex", 35, 231},   {"copilot", 99, 231},  {"cursor", 31, 231},  {"cursor-agent", 31, 231},
    {"aider", 172, 16},   {"opencode", 196, 231}, {"goose", 38, 16},   {"cline", 38, 16},
};

#define PLAIN 255       /* a program that is not an agent */
#define OTHER_AGENT 220 /* an agent with no color of its own */
#define BLACK 16

/* Black on white and on the other agents' yellow. */
static int text_on(const char *agent) {
    for (size_t i = 0; agent && i < sizeof(colors) / sizeof(colors[0]); i++)
        if (!strcmp(agent, colors[i].agent)) return colors[i].on;
    return BLACK;
}

int mux_agent_color(const char *agent) {
    if (!agent || !agent[0]) return PLAIN;
    for (size_t i = 0; i < sizeof(colors) / sizeof(colors[0]); i++)
        if (!strcmp(agent, colors[i].agent)) return colors[i].color;
    return OTHER_AGENT;
}

struct comp_style mux_agent_style(const char *agent, bool selected) {
    int color = mux_agent_color(agent);
    if (!selected) return (struct comp_style){0, color, BLACK};
    return (struct comp_style){0, text_on(agent), color};
}
