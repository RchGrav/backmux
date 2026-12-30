#pragma once
/* Application entry points for the scoped Todo MCP service and tunnel.
 * All input strings and argv elements are borrowed for the duration of the
 * call. The caller owns the writable error buffer (err_cap bytes). */
#include <stddef.h>

typedef struct {
    const char *session_id;
    const char *vault_path;
    const char *backmux_bin;
    const char *store_dir;
    const char *project;
    const char *role;
    const char *client_name;
} bm_mcp_todo_cfg_t;

/* Runs the dedicated Backmux Todo MCP stdio server (`backmux mcp --todo`). */
int bm_mcp_run_todo_server(const bm_mcp_todo_cfg_t *cfg,
                           char *err,
                           size_t err_cap);

/* Runs `backmux mcp tunnel <subcommand>` (`status|configure|start|stop|restart|--managed`). */
int bm_mcp_tunnel_command(const char *store_dir,
                          const char *const *args,
                          size_t argc,
                          char *err,
                          size_t err_cap);
