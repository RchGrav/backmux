# Command dispatch

Each spelling links to its C specification. Arity counts residual arguments at the table boundary. Dedicated parsers can consume more options. Launch rows also reserve names. The handler link identifies the local entry after parsing. Remote forwarding can intercept a target before this branch. See [C](C-Internal-API.md) for results, effects and lifetime.

| Command | Min…max | Local entry | Shared parser flags |
| --- | --- | --- | --- |
| [call](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L55) | 1…∞ | [cli_dispatch_launch](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/launch_dispatch.c#L201) | 0 |
| [server](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L56) | 1…∞ | [cli_dispatch_launch](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/launch_dispatch.c#L201) | 0 |
| [detach](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L57) | 1…∞ | [cli_dispatch_launch](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/launch_dispatch.c#L201) | 0 |
| [create](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L58) | 1…∞ | [cli_dispatch_launch](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/launch_dispatch.c#L201) | 0 |
| [run](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L59) | 1…∞ | [cli_dispatch_launch](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/launch_dispatch.c#L201) | 0 |
| [list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L60) | 0…2 | [backmux_cmd_list](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/list.c#L397) | ALL, LIVE, SCOPE, STRICT, JSON |
| [info](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L62) | 1…1 | [backmux_cmd_info_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/settings.c#L337) | STRICT, JSON |
| [recall](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L63) | 1…1 | [backmux_cmd_recall_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/settings.c#L443) | STRICT |
| [start](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L64) | 1…∞ | [backmux_cmd_docker_lifecycle](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/docker_lifecycle.c#L128) | KEYS, OWN\_HELP |
| [restart](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L65) | 1…∞ | [backmux_cmd_docker_lifecycle](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/docker_lifecycle.c#L128) | OWN\_HELP |
| [delete](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L66) | 1…1 | [backmux_cmd_delete_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/settings.c#L473) | STRICT |
| [set](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L67) | 2…∞ | [backmux_cmd_set_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/settings.c#L50) | OWN\_HELP |
| [unset](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L68) | 2…2 | [backmux_cmd_set_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/settings.c#L50) | OWN\_HELP |
| [swap](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L69) | 1…2 | [backmux_cmd_swap_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/mux_cmd.c#L348) | STRICT |
| [open](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L70) | 1…∞ | [backmux_cmd_open_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/pane_open.c#L281) | OWN\_HELP |
| [layout](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L71) | 1…3 | [backmux_cmd_layout_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/layout_cmd.c#L193) | STRICT |
| [manager](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L73) | 0…∞ | [backmux_cmd_manager_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/manager.c#L164) | JSON |
| [connect](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L74) | 1…∞ | [backmux_cmd_connect_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/connect.c#L200) | OWN\_HELP |
| [remote](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L75) | 1…∞ | [backmux_cmd_remote_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/remote_cmd.c#L267) | 0 |
| [mcp](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L76) | 0…∞ | [backmux_cli_mcp](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/mcp.c#L380) | OWN\_HELP |
| [acp](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L78) | 1…∞ | [backmux_cmd_acp_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/remote_acp.c#L204) | OWN\_HELP |
| [interface](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L80) | 0…∞ | [backmux_cli_interface](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/interface.c#L69) | OWN\_HELP |
| [ps](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L82) | 0…∞ | [backmux_cmd_ps](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/list.c#L426) | OWN\_HELP, PS\_DOCKER |
| [end](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L84) | 1…∞ | [backmux_cmd_signal_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/signal.c#L260) | PRINT, STRICT |
| [stop](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L85) | 1…∞ | [backmux_cmd_docker_lifecycle](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/docker_lifecycle.c#L128) | PRINT, OWN\_HELP |
| [kill](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L87) | 1…∞ | [backmux_cmd_docker_lifecycle](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/docker_lifecycle.c#L128) | PRINT, OWN\_HELP |
| [tail](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L89) | 1…1 | [backmux_cmd_tail_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/signal.c#L715) | STRICT |
| [logs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L90) | 1…∞ | [backmux_cmd_view_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/logs.c#L139) | OWN\_HELP |
| [inspect](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L92) | 1…∞ | [backmux_cmd_inspect_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/inspect.c#L227) | OWN\_HELP |
| [top](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L93) | 1…∞ | [backmux_cmd_top](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/top.c#L72) | 0 |
| [exec](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L94) | 0…∞ | [backmux_cli_exec_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/exec.c#L115) | OWN\_HELP |
| [ports](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L95) | 1…1 | [backmux_cmd_ports_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/ports.c#L14) | STRICT |
| [stats](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L96) | 0…∞ | [backmux_cmd_stats_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/stats.c#L201) | OWN\_HELP |
| [peek](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L97) | 1…∞ | [peek_action_impl](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/screen_cmds.c#L374) | OWN\_HELP |
| [send](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L102) | 1…∞ | [send_action_impl](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/screen_cmds.c#L553) | OWN\_HELP |
| [wait](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L108) | 1…∞ | [wait_action_impl](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/screen_cmds.c#L792) | OWN\_HELP |
| [msg](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L111) | 1…∞ | [msg_action_impl](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/screen_cmds.c#L1080) | OWN\_HELP |
| [inbox](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L115) | 0…∞ | [backmux_cmd_inbox_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/inbox.c#L334) | OWN\_HELP |
| [monitor](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L116) | 0…∞ | [backmux_cmd_monitor_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/inbox.c#L340) | OWN\_HELP |
| [resize](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L117) | 1…3 | [backmux_cmd_resize_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/screen_cmds.c#L921) | OWN\_HELP |
| [config](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L118) | 0…4 | [backmux_cmd_config_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/config_cmd.c#L407) | OWN\_HELP |
| [secret](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L128) | 1…∞ | [backmux_cmd_secret_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/secret_cmd.c#L276) | OWN\_HELP |
| [network](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L130) | 1…∞ | [backmux_cmd_network_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/network_cmd.c#L390) | OWN\_HELP |
| [sandbox](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L132) | 1…∞ | [backmux_cmd_sandbox_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/sandbox_setup.c#L126) | OWN\_HELP |
| [shell](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L135) | 0…∞ | [cli_dispatch_launch](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/launch_dispatch.c#L201) | 0 |
| [attach](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L138) | 1…1 | [backmux_cmd_console_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/commands.c#L234) | STRICT, KEYS, NOSTDIN |
| [console](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L139) | 1…1 | [backmux_cmd_console_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/commands.c#L234) | STRICT, KEYS |
| [purge](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L140) | 0…1 | [backmux_cmd_purge_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/list.c#L803) | PURGE\_FLAGS |
| [prune](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L141) | 0…1 | [backmux_cmd_purge_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/list.c#L803) | PURGE\_FLAGS |
| [drop](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L142) | 0…1 | [backmux_cmd_purge_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/list.c#L803) | PURGE\_FLAGS |
| [rm](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L145) | 0…∞ | [backmux_cmd_rm_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/remove.c#L230) | FORCE, STRICT, PS\_DOCKER |
| [save](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L146) | 1…1 | [backmux_cmd_save_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/call.c#L423) | STRICT |
| [rename](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L147) | 2…2 | [backmux_cmd_rename_action](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/call.c#L411) | STRICT |
| [help](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L148) | 0…2 | [backmux_help_command](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L309) | 0 |

## Earlier and internal routes

Rust dispatches `provider`, `models`, `acp test`, `bmux` and `_bmux_relay` in [main](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-app/src/lib.rs#L48). The [host catalog](Host-methods.md) follows this branch. A bare invocation can select a startup experience. A bare operand can resolve to a pane request, retained process, machine, layout or program. See [launch_dispatch.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/launch_dispatch.c#L202).

C also handles `_run`, `_sandbox-proxy`, `_open-url` and the private `mcp` forms `_peer`, `_filter`, `_workspace` and `_recording`. The public table does not describe these transports. `purge all` selects [a separate sweep](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/purge_all.c#L122). `peek`, `send`, `wait` and `msg` enter through [macro-generated option splitters](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/screen_cmds.c#L1272).

The flags come from [the option definitions](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c#L16). `0` means no shared flag bits. `OWN_HELP` preserves command-specific interpretation. `PURGE_FLAGS` combines ALL, SCOPE and STRICT. `PS_DOCKER` preserves command-specific option behavior.

## Argument forms and transport reach

The rows below join three independent observations. Usage comes from the compiled full help for each command in the test build. Direct means the argument-free MCP server advertised that name. Forward means the name occurs in the CLI's remote target dispatch table. Neither column certifies every flag combination. Separate peer calls and linked layout operations can reach other machines outside that table. Consult the linked handler above for behavior when usage is incomplete.

| Command | Direct | Forward | Compiled usage after Backmux |
| --- | --- | --- | --- |
| call | yes | — | `call [--name <name>] [options] <program> [<args>...]` |
| server | yes | — | `server [--name <name>] [-w] [options] <program> [<args>...]` |
| detach | yes | — | `detach [--name <name>] [options] <program> [<args>...]` |
| create | yes | — | `create [OPTIONS] <program> [<args>...]` |
| run | yes | — | `run [OPTIONS] <program> [<args>...]` |
| list | yes | — | `list [all] [-s\|--system] [-u\|--user] [-a\|--all] [--json] [<name>]` |
| info | yes | yes | `info [--json] <target>` |
| recall | yes | yes | `recall <target>` |
| start | yes | yes | `start [OPTIONS] <target>...` |
| restart | yes | yes | `restart [--signal SIGNAL] [--timeout SECONDS] <target>...` |
| delete | yes | yes | `delete <target>` |
| set | yes | yes | `set <target> <setting>[=<value>] / unset <target> <setting>` |
| unset | yes | yes | `unset <target> <setting>` |
| swap | yes | — | `swap <target>,<target> / swap <target> <target>` |
| open | yes | — | `open [--name <name>] [--cwd <dir>] [--] <cmd...> / open <target>` |
| layout | yes | — | `layout list \| save <name> \| load <name>[@<machine>] / layout default <name> <1-9\|off> / layout rm <name> \| rename <name> <new-name>` |
| manager | — | — | `manager [list \| show <target> \| <operation> <target> ...]` |
| connect | — | — | `connect [<user>@]<address> [-u <user>] [-k] [-p <password>]` |
| remote | yes | — | `remote add <name> -- <command>... / remote ls / remote rm <name> / remote check <name> / remote link <name> / remote unlink <name> / remote color <name> [<color>] / remote rename <name> <new-name> / remote agent-install <name> <harness> / remote agent-auth <name> <harness> [-- <command>...]` |
| mcp | — | — | `mcp [--session <id>] [--expose <csv>] [--broker] / mcp [--session <id>] --control [--policy system] / mcp --bridge <socket> / mcp add <name> [--tag <tag>]... [--secret ENV=SECRET]... [--desc <text>] -- <cmd> [<args>...] / mcp ls / mcp rm <name>` |
| acp | — | — | `acp --attach <id> / acp --serve [--name <name>] [--agent <harness>] [--policy <name>] [--sandbox\|--no-sandbox] [--host <name>] [--cwd <dir>] [--role <role>] [--vault] [--system-prompt <text>] [--secret ENV=NAME]... [--] [<command> [<args>...]] / acp --host <name> [--cwd <dir>] [--] <command> [<args>...] / acp [--agent <harness>] [--session <id>] [--role <role>] [--vault] [--host <name>] [--cwd <dir>] [--] [<command> [<args>...]]` |
| interface | — | — | `interface [-c \| -r [<target>]] [-n <name>] [--model <model>] [--permission-mode <mode>] [--add-dir <dir>]... [--dangerously-skip-permissions] [-p [--output-format text\|json]] [<query>]` |
| ps | yes | — | `ps [OPTIONS]` |
| end | yes | yes | `end [--print] <target>...` |
| stop | yes | yes | `stop [--signal SIGNAL] [--timeout SECONDS] <target>...` |
| kill | yes | yes | `kill [--signal SIGNAL] [--print] <target>...` |
| tail | yes | yes | `tail <target>` |
| logs | yes | yes | `logs [OPTIONS] <target>` |
| inspect | yes | yes | `inspect [--format FORMAT] <target>...` |
| top | — | yes | `top <target> [ps options]` |
| exec | yes | yes | `exec [OPTIONS] <target> PROGRAM [ARG...]` |
| ports | yes | yes | `ports <target>` |
| stats | yes | yes | `stats [OPTIONS] [<target>...]` |
| peek | yes | yes | `peek <target> [--json] [--ruler] [--last-alt] [--image <file> [--no-ruler] [--cursor-ring] [--scale <n>] [--no-footer] [--no-mouse-marker] [--text]] / peek --mux [--image <file>] [--ruler]` |
| send | yes | yes | `send <target> [<text>]... [--text <text>] [-k <key>]... [--keys "K1 K2"] [--enter] [--paste <text>\|-] [--stdin] [--seq] [--mouse <action>,<col>,<row>[,<button>]] [--wait <ms> [--timeout <ms>]] / send --mux --mouse <action>,<col>,<row>[,<end-col>,<end-row>] / send --mux --share <broker-id>\|off` |
| wait | yes | yes | `wait <target> [<target>...] / wait <target> [--idle [<ms>]] [--match <text> \| --regex <re>] [--since <seq>] [--exit] [--timeout <ms>]` |
| msg | yes | yes | `msg <target> <text>... [--stdin] [--no-enter] [--as <pane>] [--wait-reply [--timeout <ms>]] [-- <text>...] / msg [<target>] --received [<id>] [--as <pane>]` |
| inbox | yes | — | `inbox [<name>] [--wait \| --monitor] [--timeout <ms>]` |
| monitor | yes | — | `monitor [<name>] [--timeout <ms>]` |
| resize | yes | yes | `resize <target> <cols> <rows>   (or <cols>x<rows>)` |
| config | yes | — | `config get <setting> / config set <setting> <value> / config unset <setting>` |
| vault | — | — | `vault create <name> / vault update <name> / vault list / vault delete <name>` |
| network | — | — | `network ls / network create <name> --allow <host>... [--from <network>] / network inspect <name> / network rm <name> / network connect <network> <target> / network disconnect <target>` |
| sandbox | — | — | `sandbox setup [--print] [--bin <path>]` |
| shell | — | — | `shell [--name <name>] [--size <cols> <rows>] [-e <key>=<value>]... [--rm] [<shell> [<args>...]]` |
| attach | — | yes | `attach <target> [--detach-keys <keys>] [--no-stdin]` |
| console | — | — | `attach <target> [--detach-keys <keys>] [--no-stdin]` |
| purge | yes | — | `purge [all\|lost] [-a\|--all] [-s\|--system] [-u\|--user]` |
| prune | — | — | `purge [all\|lost] [-a\|--all] [-s\|--system] [-u\|--user]` |
| drop | — | — | `purge [all\|lost] [-a\|--all] [-s\|--system] [-u\|--user]` |
| rm | yes | — | `rm [OPTIONS] TARGET [TARGET...]` |
| save | yes | yes | `save <target>` |
| rename | yes | yes | `rename <target> <name>` |
| help | yes | — | `help [--full] [<task>\|<command>]` |
