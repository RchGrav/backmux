/* runtime/start_size.c - Default canonical launch geometry (160x48) for detected LLM harnesses. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/term.h"
#include "backmux/console.h"
#include "backmux/runtime.h"

bool backmux_default_llm_launch_size(const char *home, char *const *argv, int argc, int *cols, int *rows) {
    char agent[AGENT_NAME_MAX] = "";
    if (!argv || argc <= 0 || !backmux_agent_of_argv(argv, argc, agent, sizeof(agent)))
        return false;
    char mode[32] = "";
    const char *env_m = getenv("BACKMUX_DISPLAY_MODE");
    if (env_m && *env_m) snprintf(mode, sizeof(mode), "%s", env_m);
    else if (home) (void)backmux_settings_get(home, "display-mode", mode, sizeof(mode));
    if (!strcmp(mode, "1") || !strcmp(mode, "viewport")) return false;
    int c = 160, r = 48;
    char sz[64] = "";
    if (home && backmux_settings_get(home, "llm-size", sz, sizeof(sz)) == 0) {
        int pc = 0, pr = 0;
        if ((sscanf(sz, "%d %d", &pc, &pr) == 2 || sscanf(sz, "%dx%d", &pc, &pr) == 2) &&
            backmux_term_size_valid(pc, pr)) {
            c = pc;
            r = pr;
        }
    }
    *cols = c;
    *rows = r;
    return true;
}
