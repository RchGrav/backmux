#pragma once
/* console/mux_agent_color.h - a pane's colors, by the agent harness it runs
 * (docs/backmux.md, "Name bars and prompts"): what it runs on its name bar,
 * its name in the windows panel, and its block there during a drag. */
#include "overlay.h"
#include <stdbool.h>

/* A 256-color index: the agent's text color, or white (255) for a program
 * that is not an agent; agent is "" for none. */
int mux_agent_color(const char *agent);

/* The text color on black, or the selected style: bold black or white text
 * on the agent's background. */
struct comp_style mux_agent_style(const char *agent, bool selected);
